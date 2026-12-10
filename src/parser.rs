use crate::{
    ast::*,
    lexer::{Token, TokenKind},
    source::{Diagnostic, Limits, Span},
};

#[cfg(test)]
mod module_data_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn actual_module_record_visibility_spans_and_forward_spellings() {
        let source = "# λ\npub record Outer { pub child g.Inner, hidden Later } record Later { value i64 } fn main() effects [] {}";
        let tokens = crate::lexer::lex(source, &Limits::default()).unwrap();
        let records = collect_module_type_declarations(&tokens, &Limits::default()).unwrap();
        assert_eq!(records.len(), 2);
        assert!(records[0].public);
        assert!(!records[1].public);
        assert_eq!(
            &source[records[0].span.start..records[0].span.end],
            "pub record Outer { pub child g.Inner, hidden Later }"
        );
        assert_eq!(
            &source[records[0].name_span.start..records[0].name_span.end],
            "Outer"
        );
        assert!(records[0].fields[0].public);
        assert!(!records[0].fields[1].public);
        assert_eq!(
            &source[records[0].fields[0].span.start..records[0].fields[0].span.end],
            "pub child g.Inner"
        );
        assert_eq!(
            &source[records[0].fields[0].type_span.start..records[0].fields[0].type_span.end],
            "g.Inner"
        );
        assert_eq!(records[0].fields[1].type_name, "Later");
    }

    #[test]
    fn seeded_parser_keeps_imported_nominal_ids_and_one_actual_unit() {
        let source = "pub record Local { pub x i64 } pub fn get(p g.Point)->i64 effects [] { p field.get g.Point x } fn main() effects [] {}";
        let tokens = crate::lexer::lex(source, &Limits::default()).unwrap();
        let records = collect_module_type_declarations(&tokens, &Limits::default()).unwrap();
        let mut table = crate::type_context::RawTypeTable::legacy();
        for name in ["Point", "Local"] {
            table
                .types
                .push(crate::type_context::TypeDefinition::Record {
                    identity: crate::type_context::NominalIdentity {
                        source_digest: [1; 32],
                        declaration: name.into(),
                        arguments: vec![],
                    },
                    fields: vec![crate::type_context::Field {
                        name: "x".into(),
                        ty: 0,
                    }],
                });
        }
        let names = BTreeMap::from([
            ("g.Point".into(), Type::Defined(6)),
            ("Local".into(), Type::Defined(7)),
        ]);
        let declarations = parse_module_declarations_with_types(
            &tokens,
            &Limits::default(),
            &names,
            &table,
            &records,
        )
        .unwrap();
        assert_eq!(declarations.len(), 2);
        assert!(declarations[0].public);
        let Declaration::Function(function) = &declarations[0].declaration else {
            panic!("expected function")
        };
        assert_eq!(function.params[0].ty, InterfaceSort::Data(Type::Defined(6)));
        assert!(matches!(
            function.body[1].kind,
            NodeKind::RecordGet {
                record_type: Type::Defined(6),
                field: 0
            }
        ));
        assert_eq!(
            &source[declarations[0].span.start..declarations[0].span.start + 3],
            "pub"
        );
        let mut unauthorized = names;
        unauthorized.remove("g.Point");
        assert_eq!(
            parse_module_declarations_with_types(
                &tokens,
                &Limits::default(),
                &unauthorized,
                &table,
                &records
            )
            .unwrap_err()
            .code,
            "E0103"
        );
    }

    #[test]
    fn module_record_malformed_modifiers_duplicates_and_limits_reject() {
        for source in [
            "pub pub record A {}",
            "record A { pub pub x i64 }",
            "record A { x i64, x i32 }",
            "record A { x }",
            "record A {} record A {}",
            "pub extern c fn f();",
            "record A.B {}",
        ] {
            let tokens = crate::lexer::lex(source, &Limits::default()).unwrap();
            assert!(
                collect_module_type_declarations(&tokens, &Limits::default()).is_err(),
                "{source}"
            );
        }
        let tokens = crate::lexer::lex("record A { x i64 }", &Limits::default()).unwrap();
        for limits in [
            Limits {
                max_steps: 3,
                ..Default::default()
            },
            Limits {
                max_stack_items: 0,
                ..Default::default()
            },
            Limits {
                max_functions: 0,
                ..Default::default()
            },
        ] {
            assert_eq!(
                collect_module_type_declarations(&tokens, &limits)
                    .unwrap_err()
                    .code,
                "DT900"
            );
        }
    }

    #[test]
    fn module_generic_binder_cannot_shadow_authorized_local_nominal() {
        let text = "record A {} word identity generic [A] where [A Copy] [A -- A] effects [] {}";
        let tokens = crate::lexer::lex(text, &Limits::default()).unwrap();
        let records = collect_module_type_declarations(&tokens, &Limits::default()).unwrap();
        let names = BTreeMap::from([("A".into(), Type::Defined(6))]);
        let table = crate::type_context::RawTypeTable::legacy();
        assert_eq!(
            parse_module_declarations_with_types(
                &tokens,
                &Limits::default(),
                &names,
                &table,
                &records
            )
            .unwrap_err()
            .code,
            "G001"
        );
    }
}

pub fn parse(tokens: &[Token], limits: &Limits) -> Result<Program, Diagnostic> {
    parse_with_profile(tokens, limits, crate::check::LanguageProfile::Legacy)
}

pub fn parse_with_profile(
    tokens: &[Token],
    limits: &Limits,
    profile: crate::check::LanguageProfile,
) -> Result<Program, Diagnostic> {
    let source = parse_source(tokens, limits, profile)?;
    let mut functions = Vec::new();
    for declaration in source.declarations {
        match declaration {
            Declaration::Function(f) => functions.push(f),
            Declaration::GenericWord(word) => {
                return Err(Diagnostic::new(
                    "G001",
                    "generic declarations require the source elaboration API",
                    word.span,
                ));
            }
        }
    }
    Ok(Program {
        controls: source.controls,
        functions,
        types: source.types,
        type_origins: source.type_origins,
    })
}

pub fn parse_source(
    tokens: &[Token],
    limits: &Limits,
    profile: crate::check::LanguageProfile,
) -> Result<SourceProgram, Diagnostic> {
    parse_source_with_identity(tokens, limits, profile, [0; 32])
}

/// Source identity is supplied by the compiler from the actual original bytes.
/// Calling this raw parser grants no source authority.
pub fn parse_source_with_identity(
    tokens: &[Token],
    limits: &Limits,
    profile: crate::check::LanguageProfile,
    source_digest: [u8; 32],
) -> Result<SourceProgram, Diagnostic> {
    if (profile.is_shared() || profile.is_cpu())
        || (profile.is_data() || profile.is_cpu())
            && (((profile.is_active_variants() || profile.is_cpu())
                && tokens
                    .iter()
                    .any(|t| matches!(&t.kind, TokenKind::Atom(n) if n == "enum")))
                || tokens.windows(3).any(|w| {
                    matches!(&w[0].kind, TokenKind::Atom(n) if n == "record" || n == "enum")
                        && matches!(&w[2].kind, TokenKind::Atom(n) if n == "generic")
                }))
    {
        return parse_constructor_source(tokens, limits, profile, source_digest);
    }
    let mut names = std::collections::BTreeMap::new();
    let mut starts = Vec::new();
    let mut type_work = 0usize;
    let mut total_fields = 0usize;
    // Conservative live source-name/table/origin storage, charged before copying.
    let mut type_metadata = 4096usize;
    if profile.is_data() || profile.is_cpu() {
        let mut depth = 0usize;
        for (cursor, token) in tokens.iter().enumerate() {
            let cost = match &token.kind {
                TokenKind::Atom(atom) => atom.len().saturating_add(1),
                _ => 1,
            };
            type_work = type_work
                .checked_add(cost)
                .filter(|work| *work <= limits.max_steps.min(16_000_000))
                .ok_or_else(|| {
                    Diagnostic::new(
                        "DT900",
                        "source type resolution work limit exceeded",
                        token.span,
                    )
                })?;
            match &token.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth = depth.saturating_sub(1),
                TokenKind::Atom(word) if word == "record" && depth == 0 => {
                    let name = atom_at(tokens, cursor + 1)
                        .filter(|name| valid_identifier(name) && !name.contains('.'))
                        .ok_or_else(|| {
                            Diagnostic::new("DT001", "expected record name", token.span)
                        })?;
                    if name.len() > 256
                        || starts.len() >= limits.max_functions.min(4090)
                        || names.contains_key(name)
                        || matches!(
                            name,
                            "i64"
                                | "i32"
                                | "bool"
                                | "f32"
                                | "f64"
                                | "Buffer"
                                | "Copy"
                                | "Numeric"
                                | "Integer"
                        )
                    {
                        return Err(Diagnostic::new(
                            "DT001",
                            "duplicate, reserved or over-budget record declaration",
                            tokens[cursor + 1].span,
                        ));
                    }
                    if crate::check::reserved_in_profile(name, profile) {
                        return Err(Diagnostic::new(
                            "DT001",
                            "reserved record name",
                            tokens[cursor + 1].span,
                        ));
                    }
                    type_metadata = type_metadata
                        .checked_add(512 + 4 * name.len())
                        .filter(|bytes| *bytes <= 1_048_576)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "DT900",
                                "source type metadata limit exceeded",
                                tokens[cursor + 1].span,
                            )
                        })?;
                    let ty = Type::Defined(6 + starts.len());
                    names.insert(name.to_owned(), ty);
                    starts.push(cursor);
                }
                _ => {}
            }
        }
    }
    let mut table = crate::type_context::RawTypeTable::legacy();
    let has_octets = (profile.is_text_bytes() || profile.is_cpu()) && uses_octets(tokens, profile);
    if has_octets {
        names.insert("Text".into(), Type::Defined(6 + starts.len()));
        names.insert("Bytes".into(), Type::Defined(7 + starts.len()));
    }
    let mut ends = std::collections::BTreeMap::new();
    let mut type_origins = Vec::new();
    for start in starts {
        let mut declaration = Parser {
            controls: Vec::new(),
            control_expressions: Vec::new(),
            tokens,
            cursor: start,
            limits,
            profile,
            binders: Vec::new(),
            recovery: None,
            module_work: None,
            loan_work: 0,
            type_names: &names,
            type_table: std::borrow::Cow::Borrowed(&table),
            constructor_names: &std::collections::BTreeMap::new(),
            constructors: None,
        };
        declaration.take()?;
        let (name, span) = declaration.ident()?;
        declaration.expect(TokenKind::LBrace)?;
        let mut fields = Vec::new();
        let mut field_names = std::collections::BTreeSet::new();
        while !declaration.at(&TokenKind::RBrace) {
            if fields.len() >= limits.max_stack_items.min(4096) {
                return Err(declaration.error("DT900", "record field limit exceeded"));
            }
            total_fields += 1;
            if total_fields > limits.max_tokens.min(65_536) {
                return Err(declaration.error("DT900", "total record field limit exceeded"));
            }
            let name_bytes = atom_at(tokens, declaration.cursor).map_or(0, str::len);
            if name_bytes > 256 {
                return Err(declaration.error("DT900", "record field name byte limit exceeded"));
            }
            type_metadata = type_metadata
                .checked_add(128 + 2 * name_bytes)
                .filter(|bytes| *bytes <= 1_048_576)
                .ok_or_else(|| declaration.error("DT900", "source type metadata limit exceeded"))?;
            let (field, field_span) = declaration.ident()?;
            if field.len() > 256 || !field_names.insert(field.clone()) {
                return Err(Diagnostic::new(
                    "DT001",
                    "duplicate or over-budget field name",
                    field_span,
                ));
            }
            let ty = declaration.ty()?;
            let index = match ty {
                Type::Defined(index) => index,
                primitive => crate::type_context::primitive_tag(primitive)
                    .ok_or_else(|| declaration.error("DT001", "invalid field type"))?
                    as usize,
            };
            fields.push(crate::type_context::Field {
                name: field,
                ty: index,
            });
            if !declaration.at(&TokenKind::RBrace) {
                declaration.expect(TokenKind::Comma)?;
            }
        }
        declaration.expect(TokenKind::RBrace)?;
        ends.insert(start, declaration.cursor);
        type_origins.push(TypeDeclarationOrigin {
            name: name.clone(),
            ty: names[&name],
            span: Span::new(
                tokens[start].span.start,
                tokens[declaration.cursor - 1].span.end,
            ),
        });
        table
            .types
            .push(crate::type_context::TypeDefinition::Record {
                identity: crate::type_context::NominalIdentity {
                    source_digest,
                    declaration: name,
                    arguments: Vec::new(),
                },
                fields,
            });
        let _ = span;
    }
    if has_octets {
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedText);
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedBytes);
    }
    let context = if profile.is_data() || profile.is_cpu() {
        crate::type_context::TypeContext::validate(
            &table,
            &crate::type_context::TypeContextLimits {
                max_work: limits.max_steps.clamp(1, 16_000_000),
                ..Default::default()
            },
        )
        .map_err(|e| {
            crate::check::type_context_error(e, tokens.first().map_or(Span::default(), |t| t.span))
        })?
    } else {
        crate::type_context::TypeContext::legacy()
    };
    for &ty in names.values() {
        if !context
            .capabilities_of(ty)
            .map_err(|e| crate::check::type_context_error(e, Span::default()))?
            .copy
            && !context
                .executable_owner(ty)
                .map_err(|e| crate::check::type_context_error(e, Span::default()))?
        {
            return Err(Diagnostic::new(
                "DT002",
                "owned record fields require aggregate ownership support",
                Span::default(),
            ));
        }
    }
    let mut p = Parser {
        controls: Vec::new(),
        control_expressions: Vec::new(),
        tokens,
        cursor: 0,
        limits,
        profile,
        binders: Vec::new(),
        recovery: None,
        module_work: None,
        loan_work: 0,
        type_names: &names,
        type_table: std::borrow::Cow::Borrowed(&table),
        constructor_names: &std::collections::BTreeMap::new(),
        constructors: None,
    };
    let mut declarations = Vec::new();
    while p.cursor < tokens.len() {
        if let Some(&end) = ends.get(&p.cursor) {
            p.cursor = end;
            continue;
        }
        if declarations.len() >= limits.max_functions {
            return Err(p.error("E0101", "function limit exceeded"));
        }
        if matches!(tokens.get(p.cursor).map(|t|&t.kind),Some(TokenKind::Atom(n)) if n=="word")
            && matches!(tokens.get(p.cursor+2).map(|t|&t.kind),Some(TokenKind::Atom(n)) if n=="generic")
        {
            declarations.push(Declaration::GenericWord(p.generic_word()?));
        } else {
            declarations.push(Declaration::Function(p.function()?));
        }
    }
    Ok(SourceProgram {
        controls: p.controls,
        control_expressions: p.control_expressions,
        constructors: crate::constructors::Catalogue::default(),
        declarations,
        types: table,
        profile,
        type_origins,
    })
}

/// Original declaration metadata; visibility becomes authority only after
/// graph resolution and an exact source witness. Indices refer to the supplied
/// original token slice, not to a rewritten or flattened source.
#[derive(Clone, Debug)]
pub(crate) struct ModuleRecordField {
    pub name: String,
    pub name_span: Span,
    pub type_name: String,
    pub type_span: Span,
    pub span: Span,
    pub public: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ModuleRecordDeclaration {
    pub name: String,
    #[cfg(test)]
    pub name_span: Span,
    pub span: Span,
    pub public: bool,
    pub fields: Vec<ModuleRecordField>,
    #[cfg(test)]
    pub token_start: usize,
    #[cfg(test)]
    pub token_end: usize,
}

#[derive(Debug)]
pub(crate) struct ModuleFunctionDeclaration {
    pub declaration: Declaration,
    pub public: bool,
    pub span: Span,
}

fn module_token_budget(tokens: &[Token], limits: &Limits) -> Result<(), Diagnostic> {
    let mut work = 0usize;
    if tokens.len() > limits.max_tokens {
        return Err(Diagnostic::new(
            "DT900",
            "module token limit exceeded",
            Span::default(),
        ));
    }
    for token in tokens {
        let cost = match &token.kind {
            TokenKind::Atom(a) => a.len().saturating_add(1),
            _ => 1,
        };
        work = work
            .checked_add(cost)
            .filter(|w| *w <= limits.max_steps.min(16_000_000))
            .ok_or_else(|| {
                Diagnostic::new("DT900", "module parser work limit exceeded", token.span)
            })?;
    }
    Ok(())
}

/// Collect unresolved fields before any function body or field type is resolved.
/// The caller removes only actual module/use header tokens by slicing.
pub(crate) fn collect_module_type_declarations(
    tokens: &[Token],
    limits: &Limits,
) -> Result<Vec<ModuleRecordDeclaration>, Diagnostic> {
    module_token_budget(tokens, limits)?;
    let mut cursor = 0usize;
    let mut records = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    let mut metadata = 4096usize;
    let mut total_fields = 0usize;
    while cursor < tokens.len() {
        let start = cursor;
        let public = atom_at(tokens, cursor) == Some("pub");
        cursor += usize::from(public);
        let head = atom_at(tokens, cursor);
        if !matches!(head, Some("record" | "fn" | "word" | "extern"))
            || public && head == Some("extern")
        {
            return Err(Diagnostic::new(
                "M001",
                "expected record/fn/word/extern declaration; pub does not apply to extern",
                tokens.get(cursor).map_or(tokens[start].span, |t| t.span),
            ));
        }
        if head != Some("record") {
            // This pass only discovers record declarations. The same Parser
            // validates complete non-record declarations in the second pass.
            let mut depth = 0usize;
            let mut opened = false;
            loop {
                let Some(token) = tokens.get(cursor) else {
                    return Err(Diagnostic::new(
                        "E0100",
                        "unterminated module declaration",
                        tokens[start].span,
                    ));
                };
                cursor += 1;
                match token.kind {
                    TokenKind::LBrace => {
                        opened = true;
                        depth += 1;
                        if depth > limits.max_depth.min(256) {
                            return Err(Diagnostic::new(
                                "DT900",
                                "module declaration depth limit exceeded",
                                token.span,
                            ));
                        }
                    }
                    TokenKind::RBrace if opened => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    TokenKind::Semicolon if !opened => break,
                    _ => {}
                }
            }
            continue;
        }
        cursor += 1;
        let name_span = tokens.get(cursor).map_or(tokens[start].span, |t| t.span);
        let name = atom_at(tokens, cursor)
            .filter(|n| valid_identifier(n) && !n.contains('.'))
            .ok_or_else(|| {
                Diagnostic::new("DT001", "expected unqualified record name", name_span)
            })?;
        if records.len() >= limits.max_functions.min(4090) {
            return Err(Diagnostic::new(
                "DT900",
                "module record declaration limit exceeded",
                name_span,
            ));
        }
        if name.len() > 256 {
            return Err(Diagnostic::new(
                "DT900",
                "module record name byte limit exceeded",
                name_span,
            ));
        }
        if names.contains(name)
            || matches!(
                name,
                "i64"
                    | "i32"
                    | "bool"
                    | "f32"
                    | "f64"
                    | "Buffer"
                    | "Copy"
                    | "Numeric"
                    | "Integer"
                    | "pub"
            )
            || crate::check::reserved_in_profile(
                name,
                crate::check::LanguageProfile::DataTypesExperiment0,
            )
        {
            return Err(Diagnostic::new(
                "DT001",
                "duplicate or reserved record name",
                name_span,
            ));
        }
        metadata = metadata
            .checked_add(512 + 4 * name.len())
            .filter(|n| *n <= 1_048_576)
            .ok_or_else(|| {
                Diagnostic::new("DT900", "module record metadata limit exceeded", name_span)
            })?;
        let name = name.to_owned();
        names.insert(name.clone());
        cursor += 1;
        if tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::LBrace) {
            return Err(Diagnostic::new(
                "E0100",
                "expected record field block",
                name_span,
            ));
        }
        cursor += 1;
        let mut fields = Vec::new();
        let mut field_names = std::collections::BTreeSet::new();
        while tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::RBrace) {
            let field_start = cursor;
            let field_public = atom_at(tokens, cursor) == Some("pub");
            cursor += usize::from(field_public);
            let field_span = tokens.get(cursor).map_or(name_span, |t| t.span);
            let field = atom_at(tokens, cursor)
                .filter(|n| valid_identifier(n) && !n.contains('.') && *n != "pub")
                .ok_or_else(|| {
                    Diagnostic::new(
                        "DT001",
                        "expected unqualified record field name",
                        field_span,
                    )
                })?;
            if fields.len() >= limits.max_stack_items.min(4096)
                || total_fields >= limits.max_tokens.min(65_536)
                || field.len() > 256
            {
                return Err(Diagnostic::new(
                    "DT900",
                    "module record field limit exceeded",
                    field_span,
                ));
            }
            let type_span = tokens.get(cursor + 1).map_or(field_span, |t| t.span);
            let type_name = atom_at(tokens, cursor + 1)
                .filter(|n| valid_identifier(n) || *n == "Buffer<i64>")
                .ok_or_else(|| Diagnostic::new("E0103", "expected field type name", type_span))?;
            if type_name.len() > 256 {
                return Err(Diagnostic::new(
                    "DT900",
                    "module field type name byte limit exceeded",
                    type_span,
                ));
            }
            metadata = metadata
                .checked_add(256 + 3 * field.len() + 2 * type_name.len())
                .filter(|n| *n <= 1_048_576)
                .ok_or_else(|| {
                    Diagnostic::new("DT900", "module field metadata limit exceeded", field_span)
                })?;
            if field_names.contains(field) {
                return Err(Diagnostic::new(
                    "DT001",
                    "duplicate record field name",
                    field_span,
                ));
            }
            field_names.insert(field.to_owned());
            fields.push(ModuleRecordField {
                name: field.to_owned(),
                name_span: field_span,
                type_name: type_name.to_owned(),
                type_span,
                span: Span::new(tokens[field_start].span.start, type_span.end),
                public: field_public,
            });
            total_fields += 1;
            cursor += 2;
            if tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::RBrace) {
                if tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::Comma) {
                    return Err(Diagnostic::new(
                        "E0100",
                        "expected comma between record fields",
                        tokens.get(cursor).map_or(type_span, |t| t.span),
                    ));
                }
                cursor += 1;
            }
        }
        cursor += 1;
        records.push(ModuleRecordDeclaration {
            name,
            #[cfg(test)]
            name_span,
            span: Span::new(tokens[start].span.start, tokens[cursor - 1].span.end),
            public,
            fields,
            #[cfg(test)]
            token_start: start,
            #[cfg(test)]
            token_end: cursor,
        });
    }
    Ok(records)
}

/// Retain the former ground-only seeded parser for compatibility unit tests.
/// Production module metadata and bodies use the constructor-aware helpers;
/// source witnesses still rederive the original ground-record field syntax.
/// This raw syntax API grants neither source authority nor import permissions.
#[cfg(test)]
pub(crate) fn parse_module_declarations_with_types(
    tokens: &[Token],
    limits: &Limits,
    type_names: &std::collections::BTreeMap<String, Type>,
    table: &crate::type_context::RawTypeTable,
    records: &[ModuleRecordDeclaration],
) -> Result<Vec<ModuleFunctionDeclaration>, Diagnostic> {
    module_token_budget(tokens, limits)?;
    let mut parser = Parser {
        controls: Vec::new(),
        control_expressions: Vec::new(),
        tokens,
        cursor: 0,
        limits,
        profile: crate::check::LanguageProfile::DataTypesExperiment0,
        binders: Vec::new(),
        recovery: None,
        type_names,
        type_table: std::borrow::Cow::Borrowed(table),
        constructor_names: &std::collections::BTreeMap::new(),
        constructors: None,
        module_work: Some(0),
        loan_work: 0,
    };
    let mut records = records.iter().peekable();
    let mut declarations = Vec::new();
    while parser.cursor < tokens.len() {
        if records
            .peek()
            .is_some_and(|r| r.token_start == parser.cursor)
        {
            let record = records.next().expect("peeked record");
            if record.token_end <= parser.cursor || record.token_end > tokens.len() {
                return Err(parser.error("DT001", "invalid collected record token range"));
            }
            parser.cursor = record.token_end;
            continue;
        }
        if declarations.len() >= limits.max_functions {
            return Err(parser.error("E0101", "function limit exceeded"));
        }
        let start = parser.span();
        let public = atom_at(tokens, parser.cursor) == Some("pub");
        if public {
            parser.take()?;
        }
        if public && atom_at(tokens, parser.cursor) == Some("extern") {
            return Err(parser.error("M001", "pub does not apply to extern"));
        }
        let declaration = if atom_at(tokens, parser.cursor) == Some("word")
            && atom_at(tokens, parser.cursor + 2) == Some("generic")
        {
            Declaration::GenericWord(parser.generic_word()?)
        } else {
            Declaration::Function(parser.function()?)
        };
        let span = Span::new(start.start, tokens[parser.cursor - 1].span.end);
        declarations.push(ModuleFunctionDeclaration {
            declaration,
            public,
            span,
        });
    }
    if records.next().is_some() {
        return Err(parser.error("DT001", "unused collected record token range"));
    }
    Ok(declarations)
}

struct Parser<'a, 'r> {
    controls: Vec<ControlType>,
    control_expressions: Vec<ControlExpr>,
    tokens: &'a [Token],
    cursor: usize,
    limits: &'a Limits,
    profile: crate::check::LanguageProfile,
    binders: Vec<String>,
    recovery: Option<&'r mut crate::diagnostics::Collector>,
    module_work: Option<usize>,
    loan_work: usize,
    type_names: &'a std::collections::BTreeMap<String, Type>,
    type_table: std::borrow::Cow<'a, crate::type_context::RawTypeTable>,
    constructor_names: &'a std::collections::BTreeMap<String, usize>,
    constructors: Option<&'a mut crate::constructors::Catalogue>,
}

#[derive(Clone, Copy)]
enum ResultInputs<'a> {
    Ground(&'a [InterfaceSort]),
    Symbolic(&'a [InterfaceExpr]),
}

impl ResultInputs<'_> {
    fn len(self) -> usize {
        match self {
            Self::Ground(inputs) => inputs.len(),
            Self::Symbolic(inputs) => inputs.len(),
        }
    }

    fn get(self, input: usize) -> Option<TypeExpr> {
        match self {
            Self::Ground(inputs) => inputs[input].data().map(TypeExpr::Ground),
            Self::Symbolic(inputs) => inputs[input].data(),
        }
    }
}

impl Parser<'_, '_> {
    fn span(&self) -> Span {
        self.tokens
            .get(self.cursor)
            .map(|t| t.span)
            .unwrap_or_else(|| {
                let end = self.recovery.as_ref().map_or_else(
                    || self.tokens.last().map_or(0, |t| t.span.end),
                    |collector| collector.source_len(),
                );
                Span::new(end, end)
            })
    }
    fn error(&self, code: &'static str, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(code, message, self.span())
    }
    fn take(&mut self) -> Result<Token, Diagnostic> {
        let cost = self
            .tokens
            .get(self.cursor)
            .map_or(1, |token| match &token.kind {
                TokenKind::Atom(atom) => atom.len().saturating_add(1),
                _ => 1,
            });
        self.charge(cost)?;
        let t = self
            .tokens
            .get(self.cursor)
            .cloned()
            .ok_or_else(|| self.error("E0100", "unexpected end of source"))?;
        self.cursor += 1;
        Ok(t)
    }
    fn charge(&mut self, cost: usize) -> Result<(), Diagnostic> {
        if let Some(work) = self.module_work.as_mut() {
            *work = work
                .checked_add(cost)
                .filter(|w| *w <= self.limits.max_steps.min(16_000_000))
                .ok_or_else(|| {
                    Diagnostic::new(
                        "DT900",
                        "module parser work limit exceeded",
                        self.tokens
                            .get(self.cursor)
                            .map_or(Span::default(), |t| t.span),
                    )
                })?;
        }
        if self
            .recovery
            .as_mut()
            .is_some_and(|collector| !collector.work(cost))
        {
            return Err(self.error("R900", "diagnostic work allowance exhausted"));
        }
        Ok(())
    }
    // Standalone syntax keeps its existing token budget semantics. Returned-loan
    // scans and retained storage still need cumulative admission, even without
    // a module work counter or a diagnostic recovery collector.
    fn charge_loan(&mut self, cost: usize) -> Result<(), Diagnostic> {
        if self.module_work.is_some() || self.recovery.is_some() {
            return self.charge(cost);
        }
        self.loan_work = self
            .loan_work
            .checked_add(cost)
            .filter(|work| *work <= self.limits.max_steps.min(16_000_000))
            .ok_or_else(|| self.error("DT900", "returned loan parser work limit exceeded"))?;
        Ok(())
    }
    fn at(&self, kind: &TokenKind) -> bool {
        self.tokens
            .get(self.cursor)
            .is_some_and(|t| &t.kind == kind)
    }
    fn expect(&mut self, kind: TokenKind) -> Result<(), Diagnostic> {
        if !self.at(&kind) {
            return Err(self.error("E0100", format!("expected {kind:?}")));
        }
        self.charge(1)?;
        self.cursor += 1;
        Ok(())
    }
    fn ident(&mut self) -> Result<(String, Span), Diagnostic> {
        if self.recovery.is_some() {
            self.charge(5)?;
            if declaration_boundary(self.tokens, self.cursor) {
                return Err(self.error("E0100", "declaration header interrupts operand payload"));
            }
        }
        let token = self.take()?;
        match token.kind {
            TokenKind::Atom(name)
                if valid_identifier(&name)
                    && (!(self.profile.is_active_variants() || self.profile.is_cpu())
                        || !name.starts_with("_khan_variant_match_")) =>
            {
                Ok((name, token.span))
            }
            _ => Err(Diagnostic::new("E0102", "expected identifier", token.span)),
        }
    }
    fn source_intrinsic(&self, name: &str) -> Option<crate::constructors::Intrinsic> {
        if self.profile.is_cpu() {
            crate::constructors::Intrinsic::parse_cpu(name)
        } else {
            crate::constructors::Intrinsic::parse(name)
        }
    }

    fn ty(&mut self) -> Result<Type, Diagnostic> {
        if self.constructors.is_some() {
            let span = self.span();
            let expression = self.constructor_expression()?;
            return self
                .constructors
                .as_deref_mut()
                .expect("constructor parser")
                .ground(
                    expression,
                    None,
                    self.type_table.to_mut(),
                    self.limits,
                    span,
                );
        }
        let token = self.take()?;
        let ty = match &token.kind {
            TokenKind::Atom(n) => match n.as_str() {
                "i64" => Some(Type::I64),
                "i32" => Some(Type::I32),
                "bool" => Some(Type::Bool),
                "f32" => Some(Type::F32),
                "f64" => Some(Type::F64),
                "Buffer<i64>" => Some(Type::BufferI64),
                _ => self.type_names.get(n).copied(),
            },
            _ => None,
        };
        ty.ok_or_else(|| {
            Diagnostic::new(
                "E0103",
                if self.profile.is_data() || self.profile.is_cpu() {
                    "expected declared ground or primitive type"
                } else {
                    "expected supported scalar type"
                },
                token.span,
            )
        })
    }
    fn function(&mut self) -> Result<Function, Diagnostic> {
        let token = self.take()?;
        let kind = match token.kind {
            TokenKind::Atom(ref n) if n == "fn" => FunctionKind::Fn,
            TokenKind::Atom(ref n) if n == "word" => FunctionKind::Word,
            TokenKind::Atom(ref n) if n == "extern" => {
                self.expect(TokenKind::Atom("c".into()))?;
                self.expect(TokenKind::Atom("fn".into()))?;
                FunctionKind::ExternC
            }
            _ => {
                return Err(Diagnostic::new(
                    "E0100",
                    "expected fn or word declaration",
                    token.span,
                ));
            }
        };
        let (name, _) = self.ident()?;
        let mut params = Vec::new();
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut input_modes = Vec::new();
        let mut result_loans = Vec::new();
        let mut signature_origin = SignatureOrigin::Explicit;
        if kind != FunctionKind::Word {
            self.expect(TokenKind::LParen)?;
            while !self.at(&TokenKind::RParen) {
                let (first, span) = self.ident()?;
                let (name, mode) = match first.as_str() {
                    "in" => (self.ident()?.0, ParameterMode::In),
                    "inout" => (self.ident()?.0, ParameterMode::InOut),
                    "take" => (self.ident()?.0, ParameterMode::Take),
                    _ => (first, ParameterMode::Copy),
                };
                let ty = self.interface_type()?;
                if matches!(ty, InterfaceSort::Data(data) if !matches!(data, Type::Defined(_)) && data.is_copy() != (mode == ParameterMode::Copy))
                    || matches!(ty, InterfaceSort::Control(_)) && mode == ParameterMode::Copy
                {
                    return Err(Diagnostic::new(
                        "E0106",
                        "buffer parameters require in/inout/take; scalar parameters use value mode",
                        span,
                    ));
                }
                params.push(Parameter {
                    name,
                    ty,
                    span,
                    mode,
                });
                inputs.push(ty);
                input_modes.push(mode);
                if !self.at(&TokenKind::RParen) {
                    self.expect(TokenKind::Comma)?;
                }
            }
            self.expect(TokenKind::RParen)?;
            if self.at(&TokenKind::Arrow) {
                self.take()?;
                if self.at(&TokenKind::LParen) {
                    self.take()?;
                    while !self.at(&TokenKind::RParen) {
                        let (ty, loan) =
                            self.result_item(ResultInputs::Ground(&inputs), Some(&params))?;
                        outputs.push(self.ground_interface(ty)?);
                        result_loans.push(loan);
                        if !self.at(&TokenKind::RParen) {
                            self.expect(TokenKind::Comma)?;
                        }
                    }
                    self.expect(TokenKind::RParen)?;
                } else {
                    let (ty, loan) =
                        self.result_item(ResultInputs::Ground(&inputs), Some(&params))?;
                    outputs.push(self.ground_interface(ty)?);
                    result_loans.push(loan);
                }
            }
        } else if self.at(&TokenKind::Atom("infer".into())) {
            if self.profile == crate::check::LanguageProfile::Legacy {
                return Err(self.error(
                    "I903",
                    "infer requires the explicit experimental language profile",
                ));
            }
            self.take()?;
            signature_origin = SignatureOrigin::Inferred;
        } else {
            self.expect(TokenKind::LBracket)?;
            while !self.at(&TokenKind::StackArrow) {
                let explicit = self.word_mode()?;
                let ty = self.interface_type()?;
                let mode = match explicit {
                    Some(mode) => mode,
                    None => self.default_input_mode(ty)?,
                };
                inputs.push(ty);
                input_modes.push(mode);
            }
            self.expect(TokenKind::StackArrow)?;
            while !self.at(&TokenKind::RBracket) {
                let (ty, loan) = self.result_item(ResultInputs::Ground(&inputs), None)?;
                outputs.push(self.ground_interface(ty)?);
                result_loans.push(loan);
            }
            self.expect(TokenKind::RBracket)?;
        }
        if result_loans.iter().any(Option::is_some) && params.iter().any(|p| p.name.contains('.')) {
            return Err(self.error(
                "RL003",
                "returned loan declarations forbid dotted parameter names",
            ));
        }
        let declared_effects = self.effects()?;
        let body = if kind == FunctionKind::ExternC {
            self.expect(TokenKind::Semicolon)?;
            Vec::new()
        } else {
            self.block(0)?
        };
        let end = self.tokens[self.cursor - 1].span.end;
        Ok(Function {
            name,
            kind,
            params,
            inputs,
            outputs,
            input_modes,
            result_loans,
            body,
            span: Span::new(token.span.start, end),
            signature_origin,
            declared_effects,
        })
    }
    fn word_mode(&mut self) -> Result<Option<ParameterMode>, Diagnostic> {
        let mode = match atom_at(self.tokens, self.cursor) {
            Some("in") => ParameterMode::In,
            Some("inout") => ParameterMode::InOut,
            Some("take") => ParameterMode::Take,
            _ => return Ok(None),
        };
        if !(self.profile.is_returned_loans() || self.profile.is_cpu()) {
            return Err(self.error(
                "RL002",
                "explicit word borrowing requires returned-loans-experiment-0",
            ));
        }
        self.take()?;
        Ok(Some(mode))
    }

    fn worker_reference(&mut self) -> Result<WorkerReferenceExpr, Diagnostic> {
        let (callee, start) = self.ident()?;
        self.expect(TokenKind::LBracket)?;
        let mut type_arguments = Vec::new();
        while !self.at(&TokenKind::RBracket) {
            if type_arguments.len() >= 8 {
                return Err(self.error("G900", "worker type argument limit exceeded"));
            }
            type_arguments.push(self.type_expression()?);
        }
        self.expect(TokenKind::RBracket)?;
        Ok(WorkerReferenceExpr {
            callee,
            type_arguments,
            span: Span::new(start.start, self.tokens[self.cursor - 1].span.end),
        })
    }

    fn interface_expression(&mut self) -> Result<InterfaceExpr, Diagnostic> {
        let control = atom_at(self.tokens, self.cursor)
            .filter(|name| {
                self.profile.is_cpu()
                    && matches!(
                        *name,
                        "Task"
                            | "TaskSpawn"
                            | "TaskOutcome"
                            | "Sender"
                            | "Receiver"
                            | "ChannelSend"
                            | "ChannelReceive"
                            | "TaskError"
                    )
            })
            .map(str::to_owned);
        let Some(name) = control else {
            return self.type_expression().map(InterfaceExpr::Data);
        };
        let start = self.take()?.span;
        let expression = if name == "TaskError" {
            ControlExpr::TaskError
        } else {
            self.expect(TokenKind::LBracket)?;
            let expression = match name.as_str() {
                "Task" => ControlExpr::Task(self.worker_reference()?),
                "TaskSpawn" => ControlExpr::TaskSpawn(self.worker_reference()?),
                "TaskOutcome" => ControlExpr::TaskOutcome(self.worker_reference()?),
                "Sender" => ControlExpr::Sender(self.type_expression()?),
                "Receiver" => ControlExpr::Receiver(self.type_expression()?),
                "ChannelSend" => ControlExpr::ChannelSend(self.type_expression()?),
                "ChannelReceive" => ControlExpr::ChannelReceive(self.type_expression()?),
                _ => unreachable!("recognized control constructor"),
            };
            self.expect(TokenKind::RBracket)?;
            expression
        };
        self.intern_control_expression(expression, start)
            .map(InterfaceExpr::Control)
    }

    fn intern_control_expression(
        &mut self,
        expression: ControlExpr,
        span: Span,
    ) -> Result<ControlExprRef, Diagnostic> {
        let mut selected = None;
        for control in crate::constructors::control_family(expression.clone())
            .into_iter()
            .flatten()
        {
            self.charge(128)?;
            if self.control_expressions.len() >= self.limits.max_tokens.min(65_536) {
                return Err(Diagnostic::new(
                    "CPU900",
                    "control expression limit exceeded",
                    span,
                ));
            }
            let reference = ControlExprRef(self.control_expressions.len());
            if control == expression {
                selected = Some(reference);
            }
            let ground = self.binders.is_empty() || control == ControlExpr::TaskError;
            self.control_expressions.push(control);
            if ground {
                self.ground_interface(InterfaceExpr::Control(reference))?;
            }
        }
        selected.ok_or_else(|| {
            Diagnostic::new(
                "CPU001",
                "control family omitted its selected interface",
                span,
            )
        })
    }

    fn interface_type(&mut self) -> Result<InterfaceSort, Diagnostic> {
        let expression = self.interface_expression()?;
        self.ground_interface(expression)
    }

    fn ground_interface(&mut self, expression: InterfaceExpr) -> Result<InterfaceSort, Diagnostic> {
        let span = self.tokens[self.cursor - 1].span;
        if let InterfaceExpr::Data(expression) = expression {
            return self.ground_result(expression).map(InterfaceSort::Data);
        }
        let catalogue = self.constructors.as_deref_mut().ok_or_else(|| {
            Diagnostic::new(
                "CPU001",
                "control interfaces require CPU source elaboration",
                span,
            )
        })?;
        crate::constructors::ground_interface(
            expression,
            &self.control_expressions,
            &mut self.controls,
            catalogue,
            None,
            self.type_table.to_mut(),
            self.limits,
            span,
        )
    }

    fn default_input_mode(&self, sort: InterfaceSort) -> Result<ParameterMode, Diagnostic> {
        let Some(ty) = sort.data() else {
            return Ok(ParameterMode::Take);
        };
        if !matches!(ty, Type::Defined(_)) {
            return Ok(if ty.is_copy() {
                ParameterMode::Copy
            } else {
                ParameterMode::Take
            });
        }
        let copy = if let Some(catalogue) = self.constructors.as_deref() {
            catalogue
                .capabilities(ty, &self.type_table, self.limits, self.span())?
                .copy
        } else {
            crate::type_context::TypeContext::validate(
                &self.type_table,
                &crate::type_context::TypeContextLimits::default(),
            )
            .map_err(|e| crate::check::type_context_error(e, self.span()))?
            .capabilities_of(ty)
            .map_err(|e| crate::check::type_context_error(e, self.span()))?
            .copy
        };
        Ok(if copy {
            ParameterMode::Copy
        } else {
            ParameterMode::Take
        })
    }

    fn ground_result(&mut self, expression: TypeExpr) -> Result<Type, Diagnostic> {
        match expression {
            TypeExpr::Ground(ty) => Ok(ty),
            _ => self.constructors.as_deref_mut().unwrap().ground(
                expression,
                None,
                self.type_table.to_mut(),
                self.limits,
                self.tokens[self.cursor - 1].span,
            ),
        }
    }

    fn result_item(
        &mut self,
        inputs: ResultInputs<'_>,
        params: Option<&[Parameter]>,
    ) -> Result<(InterfaceExpr, Option<ResultLoan>), Diagnostic> {
        let mode = match atom_at(self.tokens, self.cursor) {
            Some("in") => ParameterMode::In,
            Some("inout") => ParameterMode::InOut,
            _ => return Ok((self.interface_expression()?, None)),
        };
        if !(self.profile.is_returned_loans() || self.profile.is_cpu()) {
            return Err(self.error(
                "RL002",
                "borrowed results require returned-loans-experiment-0",
            ));
        }
        self.take()?;
        let owner_bytes = atom_at(self.tokens, self.cursor).map_or(0, str::len);
        self.charge_loan(owner_bytes.saturating_add(1))?;
        let (owner, span) = self.ident()?;
        let mut segments = owner.split('.');
        let root = segments.next().unwrap();
        let input = if let Some(params) = params {
            let mut found = None;
            for (input, parameter) in params.iter().enumerate() {
                self.charge_loan(root.len().min(parameter.name.len()).saturating_add(1))?;
                if parameter.name == root {
                    found = Some(input);
                    break;
                }
            }
            found.ok_or_else(|| Diagnostic::new("RL003", "unknown returned loan input", span))?
        } else {
            let digits = root
                .strip_prefix("arg")
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| {
                    Diagnostic::new("RL003", "word loan root must be canonical argN", span)
                })?;
            if digits.len() > 1 && digits.starts_with('0') {
                return Err(Diagnostic::new(
                    "RL003",
                    "word loan root must be canonical argN",
                    span,
                ));
            }
            digits
                .parse::<usize>()
                .ok()
                .filter(|at| *at < inputs.len())
                .ok_or_else(|| {
                    Diagnostic::new("RL003", "returned loan input ordinal is invalid", span)
                })?
        };
        let Some(mut projected) = inputs.get(input) else {
            if !self.profile.is_cpu() || segments.next().is_some() {
                return Err(Diagnostic::new(
                    "RL005",
                    "borrowed control results require a whole CPU control input",
                    span,
                ));
            }
            let result = self.interface_expression()?;
            if !matches!(result, InterfaceExpr::Control(_)) {
                return Err(Diagnostic::new(
                    "RL005",
                    "borrowed control results cannot become data",
                    span,
                ));
            }
            return Ok((
                result,
                Some(ResultLoan {
                    input,
                    path: Vec::new(),
                    mode,
                }),
            ));
        };
        let mut path_len = 0usize;
        for name in segments.clone() {
            if name.is_empty() || path_len >= self.limits.max_depth.min(128) {
                return Err(Diagnostic::new(
                    "RL005",
                    "invalid or excessive returned loan path",
                    span,
                ));
            }
            // Admit both segment visits and actual retained tagged storage
            // before the single exact path allocation.
            self.charge_loan(
                name.len()
                    .saturating_add(1)
                    .saturating_mul(2)
                    .saturating_add(std::mem::size_of::<LoanPathStep>()),
            )?;
            path_len += 1;
        }
        let mut path = Vec::new();
        path.try_reserve_exact(path_len)
            .map_err(|_| Diagnostic::new("RL005", "returned loan path allocation failed", span))?;
        for name in segments {
            if (self.profile.is_shared() || self.profile.is_cpu())
                && name == "payload"
                && let Some((family, next)) = self.constructors.as_deref().and_then(|catalogue| {
                    catalogue.shared_payload_expression(projected, &self.type_table)
                })
            {
                if mode != ParameterMode::In {
                    return Err(Diagnostic::new(
                        "RL005",
                        "shared payload results are immutable",
                        span,
                    ));
                }
                path.push(LoanPathStep::SharedPayload { family });
                projected = next;
                continue;
            }
            // String equality inspects at most the requested field-name bytes.
            // Admit the bounded membership scan before the catalogue performs it.
            let fields = match projected {
                TypeExpr::Ground(Type::Defined(at)) => match self.type_table.types.get(at) {
                    Some(crate::type_context::TypeDefinition::Record { fields, .. }) => {
                        fields.len()
                    }
                    _ => 0,
                },
                TypeExpr::Application(at) => self
                    .constructors
                    .as_deref()
                    .and_then(|catalogue| {
                        let application = catalogue.applications.get(at)?;
                        let crate::constructors::ApplicationTarget::Nominal(constructor) =
                            application.target
                        else {
                            return None;
                        };
                        catalogue.declarations.get(constructor)
                    })
                    .map_or(0, |declaration| declaration.fields.len()),
                _ => 0,
            };
            self.charge_loan(fields.saturating_mul(name.len().saturating_add(1)))?;
            let (field, next) = if let Some(catalogue) = self.constructors.as_deref_mut() {
                catalogue.loan_field(projected, name, &self.type_table, self.limits, span)?
            } else {
                crate::constructors::Catalogue::default().loan_field(
                    projected,
                    name,
                    &self.type_table,
                    self.limits,
                    span,
                )?
            };
            path.push(LoanPathStep::RecordField(field));
            projected = next;
        }
        let result = self.type_expression()?;
        Ok((result.into(), Some(ResultLoan { input, path, mode })))
    }

    fn effects(&mut self) -> Result<Option<crate::effects::EffectSet>, Diagnostic> {
        let mut declared_effects = None;
        if self.at(&TokenKind::Atom("effects".into())) {
            if self.profile == crate::check::LanguageProfile::Legacy {
                return Err(self.error(
                    "I903",
                    "effects require the explicit experimental language profile",
                ));
            }
            self.take()?;
            self.expect(TokenKind::LBracket)?;
            let mut effects = crate::effects::EffectSet::empty();
            while !self.at(&TokenKind::RBracket) {
                let effect_token = self.take()?;
                let effect = match &effect_token.kind {
                    TokenKind::Atom(name) => crate::effects::Effect::parse(name),
                    _ => None,
                }
                .ok_or_else(|| {
                    Diagnostic::new("EF001", "unknown effect name", effect_token.span)
                })?;
                if effects.contains(effect) {
                    return Err(Diagnostic::new(
                        "EF001",
                        "duplicate effect name",
                        effect_token.span,
                    ));
                }
                effects.insert(effect);
            }
            self.expect(TokenKind::RBracket)?;
            declared_effects = Some(effects);
        }
        Ok(declared_effects)
    }
    fn constructor_expression(&mut self) -> Result<TypeExpr, Diagnostic> {
        self.constructor_expression_mode(self.profile.is_shared() || self.profile.is_cpu())
    }
    fn constructor_expression_mode(&mut self, source_types: bool) -> Result<TypeExpr, Diagnostic> {
        struct Frame {
            target: crate::constructors::ApplicationTarget,
            arguments: Vec<TypeExpr>,
            start: usize,
        }
        let mut frames: Vec<Frame> = Vec::new();
        loop {
            let token = self.take()?;
            let TokenKind::Atom(name) = token.kind else {
                return Err(Diagnostic::new(
                    "E0103",
                    "expected type expression",
                    token.span,
                ));
            };
            let mut expression = if let Some(index) = self.binders.iter().position(|b| b == &name) {
                if self.at(&TokenKind::LBracket) {
                    return Err(Diagnostic::new(
                        "DT001",
                        "type parameter cannot be applied",
                        token.span,
                    ));
                }
                TypeExpr::Parameter(index as u8)
            } else if source_types && self.source_intrinsic(&name).is_some() {
                let intrinsic = self
                    .source_intrinsic(&name)
                    .expect("recognized source intrinsic");
                self.expect(TokenKind::LBracket)?;
                if frames.len() >= self.limits.max_depth.min(128) {
                    return Err(self.error("DT900", "type expression nesting limit exceeded"));
                }
                frames.push(Frame {
                    target: crate::constructors::ApplicationTarget::Intrinsic(intrinsic),
                    arguments: Vec::new(),
                    start: token.span.start,
                });
                if !self.at(&TokenKind::RBracket) {
                    continue;
                }
                return Err(self.error("DT001", "intrinsic type requires exactly one argument"));
            } else if let Some(&constructor) = self.constructor_names.get(&name) {
                let arity = self.constructors.as_deref().unwrap().declarations[constructor]
                    .binders
                    .len();
                if self.at(&TokenKind::LBracket) {
                    if arity == 0 {
                        return Err(Diagnostic::new(
                            "DT001",
                            "non-generic record cannot be applied",
                            token.span,
                        ));
                    }
                    self.expect(TokenKind::LBracket)?;
                    if frames.len() >= self.limits.max_depth.min(128) {
                        return Err(self.error("DT900", "type expression nesting limit exceeded"));
                    }
                    frames.push(Frame {
                        target: crate::constructors::ApplicationTarget::Nominal(constructor),
                        arguments: Vec::new(),
                        start: token.span.start,
                    });
                    if !self.at(&TokenKind::RBracket) {
                        continue;
                    }
                    self.expect(TokenKind::RBracket)?;
                    let frame = frames.pop().unwrap();
                    self.type_application(
                        frame.target,
                        frame.arguments,
                        Span::new(frame.start, self.tokens[self.cursor - 1].span.end),
                    )?
                } else {
                    if arity != 0 {
                        return Err(Diagnostic::new(
                            "DT001",
                            "generic constructor requires explicit arguments",
                            token.span,
                        ));
                    }
                    self.constructors.as_deref_mut().unwrap().application(
                        constructor,
                        Vec::new(),
                        token.span,
                        self.limits,
                    )?
                }
            } else {
                let ty = match name.as_str() {
                    "i64" => Some(Type::I64),
                    "i32" => Some(Type::I32),
                    "bool" => Some(Type::Bool),
                    "f32" => Some(Type::F32),
                    "f64" => Some(Type::F64),
                    "Buffer<i64>" => Some(Type::BufferI64),
                    "Text" | "Bytes" if (self.profile.is_text_bytes() || self.profile.is_cpu()) => {
                        self.type_table
                            .types
                            .iter()
                            .position(|definition| {
                                matches!(
                                    (definition, name.as_str()),
                                    (crate::type_context::TypeDefinition::OwnedText, "Text")
                                        | (
                                            crate::type_context::TypeDefinition::OwnedBytes,
                                            "Bytes"
                                        )
                                )
                            })
                            .map(Type::Defined)
                    }
                    _ => self.type_names.get(&name).copied(),
                }
                .ok_or_else(|| {
                    Diagnostic::new("E0103", "unknown or inaccessible type", token.span)
                })?;
                if self.at(&TokenKind::LBracket) {
                    return Err(Diagnostic::new(
                        "DT001",
                        "non-constructor type cannot be applied",
                        token.span,
                    ));
                }
                TypeExpr::Ground(ty)
            };
            loop {
                let Some(frame) = frames.last_mut() else {
                    return Ok(expression);
                };
                if frame.arguments.len() >= 8 {
                    return Err(self.error("DT900", "constructor argument limit exceeded"));
                }
                frame.arguments.push(expression);
                if !self.at(&TokenKind::RBracket) {
                    break;
                }
                self.expect(TokenKind::RBracket)?;
                let frame = frames.pop().unwrap();
                expression = self.type_application(
                    frame.target,
                    frame.arguments,
                    Span::new(frame.start, self.tokens[self.cursor - 1].span.end),
                )?;
            }
        }
    }
    fn type_application(
        &mut self,
        target: crate::constructors::ApplicationTarget,
        arguments: Vec<TypeExpr>,
        span: Span,
    ) -> Result<TypeExpr, Diagnostic> {
        let catalogue = self.constructors.as_deref_mut().unwrap();
        match target {
            crate::constructors::ApplicationTarget::Nominal(index) => {
                catalogue.application(index, arguments, span, self.limits)
            }
            crate::constructors::ApplicationTarget::Intrinsic(intrinsic) => {
                catalogue.intrinsic_application(intrinsic, arguments, span, self.limits)
            }
        }
    }
    fn type_expression(&mut self) -> Result<TypeExpr, Diagnostic> {
        if self.constructors.is_some() {
            return self.constructor_expression();
        }
        if let Some(Token {
            kind: TokenKind::Atom(name),
            ..
        }) = self.tokens.get(self.cursor)
            && let Some(index) = self.binders.iter().position(|binder| binder == name)
        {
            self.charge(1)?;
            self.cursor += 1;
            return Ok(TypeExpr::Parameter(index as u8));
        }
        self.ty().map(TypeExpr::Ground)
    }
    fn generic_word(&mut self) -> Result<GenericWord, Diagnostic> {
        if !matches!(
            self.profile,
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0
                | crate::check::LanguageProfile::DataTypesExperiment0
                | crate::check::LanguageProfile::ActiveVariantsExperiment0
                | crate::check::LanguageProfile::TextVariantsExperiment0
                | crate::check::LanguageProfile::TextBytesExperiment0
                | crate::check::LanguageProfile::TextViewsExperiment0
                | crate::check::LanguageProfile::TextViewsVariantsExperiment0
                | crate::check::LanguageProfile::ReturnedLoansExperiment0
                | crate::check::LanguageProfile::SharedOwnershipExperiment0
                | crate::check::LanguageProfile::CpuConcurrencyExperiment0
        ) {
            return Err(self.error(
                "G001",
                "generic declarations require the annotated generics profile",
            ));
        }
        let start = self.take()?.span;
        let (name, _) = self.ident()?;
        self.expect(TokenKind::Atom("generic".into()))?;
        self.expect(TokenKind::LBracket)?;
        let mut parameters = Vec::new();
        while !self.at(&TokenKind::RBracket) {
            if parameters.len() >= 8 {
                return Err(self.error("G900", "generic binder limit exceeded"));
            }
            let (name, span) = self.ident()?;
            if self.binders.contains(&name)
                || crate::check::reserved_in_profile(&name, self.profile)
                || self.module_work.is_some() && self.type_names.contains_key(&name)
                || self.constructor_names.contains_key(&name)
            {
                return Err(Diagnostic::new(
                    "G001",
                    "duplicate or reserved type binder",
                    span,
                ));
            }
            self.binders.push(name.clone());
            parameters.push((name, span));
        }
        if parameters.is_empty() {
            return Err(self.error("G001", "generic declaration requires at least one binder"));
        }
        self.expect(TokenKind::RBracket)?;
        self.expect(TokenKind::Atom("where".into()))?;
        self.expect(TokenKind::LBracket)?;
        let mut bounds: Vec<Option<CapabilitySet>> = vec![None; parameters.len()];
        let mut seen_bounds = std::collections::BTreeSet::new();
        while !self.at(&TokenKind::RBracket) {
            let (name, span) = self.ident()?;
            let index = self
                .binders
                .iter()
                .position(|b| b == &name)
                .ok_or_else(|| {
                    Diagnostic::new("G001", "constraint names an unknown binder", span)
                })?;
            let (bound, bound_span) = self.ident()?;
            let constraint = TypeConstraint::parse(&bound)
                .filter(|bound| {
                    (self.profile.is_shared() || self.profile.is_cpu())
                        || CapabilitySet::single(*bound).legacy_constraint().is_some()
                })
                .ok_or_else(|| Diagnostic::new("G001", "unknown generic capability", bound_span))?;
            let key = (
                index,
                if self.profile.is_shared() || self.profile.is_cpu() {
                    constraint as u8
                } else {
                    0
                },
            );
            if !seen_bounds.insert(key) {
                return Err(Diagnostic::new("G001", "duplicate binder constraint", span));
            }
            bounds[index] = Some(
                bounds[index]
                    .unwrap_or(CapabilitySet::EMPTY)
                    .union(CapabilitySet::single(constraint)),
            );
        }
        self.expect(TokenKind::RBracket)?;
        let binders = parameters
            .into_iter()
            .zip(bounds)
            .map(|((name, span), constraint)| {
                Ok(TypeParameter {
                    name,
                    span,
                    bounds: if self.profile.is_shared() || self.profile.is_cpu() {
                        constraint.unwrap_or(CapabilitySet::EMPTY)
                    } else {
                        constraint.ok_or_else(|| {
                            Diagnostic::new("G001", "each binder needs explicit constraints", span)
                        })?
                    },
                })
            })
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        self.expect(TokenKind::LBracket)?;
        let mut inputs = Vec::new();
        let mut input_modes = Vec::new();
        while !self.at(&TokenKind::StackArrow) {
            let mode = self.word_mode()?;
            let expression = self.interface_expression()?;
            input_modes.push(match (mode, expression) {
                (Some(mode), _) => mode,
                (None, InterfaceExpr::Control(_)) => ParameterMode::Take,
                (None, InterfaceExpr::Data(TypeExpr::Ground(ty))) => {
                    self.default_input_mode(ty.into())?
                }
                (None, InterfaceExpr::Data(TypeExpr::Parameter(at))) => {
                    if binders[at as usize].bounds.contains(TypeConstraint::Copy) {
                        ParameterMode::Copy
                    } else {
                        ParameterMode::Take
                    }
                }
                (None, InterfaceExpr::Data(TypeExpr::Application(_))) => {
                    let span = self.span();
                    if self
                        .constructors
                        .as_deref_mut()
                        .unwrap()
                        .loan_expression_is_copy(
                            expression.data().expect("data expression"),
                            &self.type_table,
                            self.limits,
                            span,
                            0,
                            &binders,
                        )?
                    {
                        ParameterMode::Copy
                    } else {
                        ParameterMode::Take
                    }
                }
            });
            inputs.push(expression);
        }
        self.expect(TokenKind::StackArrow)?;
        let mut outputs = Vec::new();
        let mut result_loans = Vec::new();
        while !self.at(&TokenKind::RBracket) {
            let (ty, loan) = self.result_item(ResultInputs::Symbolic(&inputs), None)?;
            outputs.push(ty);
            result_loans.push(loan);
        }
        self.expect(TokenKind::RBracket)?;
        let declared_effects = self
            .effects()?
            .ok_or_else(|| self.error("G001", "generic declarations require explicit effects"))?;
        let body = self.block(0)?;
        self.binders.clear();
        Ok(GenericWord {
            name,
            binders,
            inputs,
            outputs,
            input_modes,
            result_loans,
            declared_effects,
            body,
            span: Span::new(start.start, self.tokens[self.cursor - 1].span.end),
        })
    }
    fn block(&mut self, depth: usize) -> Result<Block, Diagnostic> {
        if depth >= self.limits.max_depth.min(256) {
            return Err(self.error("E0104", "block nesting limit exceeded"));
        }
        self.expect(TokenKind::LBrace)?;
        let mut nodes = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            if atom_at(self.tokens, self.cursor) == Some("enum.match")
                && (self.profile.is_active_variants() || self.profile.is_cpu())
            {
                self.block_variant_match(&mut nodes, depth)?;
                continue;
            }
            let before = self.cursor;
            self.check_block_cursor()?;
            match self.instruction(depth) {
                Ok(node) => nodes.push(node),
                Err(error) => self.recover_instruction(error, before)?,
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok(nodes)
    }
    #[inline(never)]
    fn block_variant_match(
        &mut self,
        nodes: &mut Vec<Node>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let expanded = self.variant_match(depth)?;
        if nodes.len().saturating_add(expanded.len()) > self.limits.max_tokens {
            return Err(self.error("DT900", "variant match expansion limit exceeded"));
        }
        nodes.extend(expanded);
        Ok(())
    }
    #[inline(never)]
    fn check_block_cursor(&self) -> Result<(), Diagnostic> {
        if self.recovery.is_some() && declaration_boundary(self.tokens, self.cursor) {
            return Err(self.error("E0100", "expected RBrace before declaration"));
        }
        if self.cursor >= self.tokens.len() {
            return Err(self.error("E0100", "unexpected end of source"));
        }
        Ok(())
    }
    #[inline(never)]
    fn recover_instruction(&mut self, error: Diagnostic, before: usize) -> Result<(), Diagnostic> {
        if self.recovery.is_none() {
            return Err(error);
        }
        let collector = self.recovery.as_mut().expect("reporting parser");
        if collector.halted() || !collector.push(error) {
            return Err(self.error("R900", "diagnostic reporting halted"));
        }
        // Failed structured instructions leave their owning closer
        // for this block; never steal a following declaration.
        if declaration_boundary(self.tokens, self.cursor) || self.cursor >= self.tokens.len() {
            return Err(self.error("E0100", "incomplete block"));
        }
        if self.cursor == before {
            self.take()?;
        }
        Ok(())
    }
    fn symbolic_variant_type(&mut self, span: Span) -> Result<(TypeExpr, usize), Diagnostic> {
        let expression = self.constructor_expression()?;
        let TypeExpr::Application(at) = expression else {
            return Err(Diagnostic::new(
                "DT001",
                "variant operation requires a union constructor",
                span,
            ));
        };
        let catalogue = self.constructors.as_deref().ok_or_else(|| {
            Diagnostic::new("DT001", "variant constructor metadata missing", span)
        })?;
        let constructor = catalogue.applications[at].nominal()?;
        if !catalogue.declarations[constructor].tagged_union {
            return Err(Diagnostic::new(
                "DT001",
                "variant operation requires a tagged union",
                span,
            ));
        }
        Ok((expression, constructor))
    }
    fn symbolic_variant_index(&mut self, constructor: usize) -> Result<usize, Diagnostic> {
        let (name, span) = self.ident()?;
        self.constructors.as_deref().unwrap().declarations[constructor]
            .fields
            .iter()
            .position(|field| field.name == name)
            .ok_or_else(|| Diagnostic::new("DT001", "unknown nominal variant", span))
    }
    fn variant_type(&mut self, span: Span) -> Result<Type, Diagnostic> {
        if !self.binders.is_empty() {
            return Err(self.error(
                "DT002",
                "generic source variant operations await symbolic union interfaces",
            ));
        }
        let expression = self.constructor_expression()?;
        let catalogue = self.constructors.as_deref_mut().ok_or_else(|| {
            Diagnostic::new(
                "DT001",
                "variant operation requires a source constructor",
                span,
            )
        })?;
        let ty = catalogue.ground(
            expression,
            None,
            self.type_table.to_mut(),
            self.limits,
            span,
        )?;
        if !matches!(
            self.type_table.types.get(match ty {
                Type::Defined(i) => i,
                _ => usize::MAX,
            }),
            Some(crate::type_context::TypeDefinition::TaggedUnion { .. })
        ) {
            return Err(Diagnostic::new(
                "DT001",
                "variant operation requires a tagged union",
                span,
            ));
        }
        Ok(ty)
    }
    fn variant_index(&mut self, ty: Type) -> Result<usize, Diagnostic> {
        let (name, span) = self.ident()?;
        let Type::Defined(index) = ty else {
            unreachable!()
        };
        let crate::type_context::TypeDefinition::TaggedUnion { variants, .. } =
            &self.type_table.types[index]
        else {
            unreachable!()
        };
        variants
            .iter()
            .position(|v| v.name == name)
            .ok_or_else(|| Diagnostic::new("DT001", "unknown nominal variant", span))
    }
    /// Elaborate exhaustive consuming Copy dispatch into authenticated tag tests
    /// and ordinary structured branches. Generated local names cannot collide
    /// with original source identifiers because this prefix is reserved below.
    #[inline(never)]
    fn symbolic_variant_match(
        &mut self,
        token: Token,
        depth: usize,
    ) -> Result<Vec<Node>, Diagnostic> {
        let (union_type, constructor) = self.symbolic_variant_type(token.span)?;
        let count = self.constructors.as_deref().unwrap().declarations[constructor]
            .fields
            .len();
        if count > 32 || depth.saturating_add(1) >= self.limits.max_depth.min(256) {
            return Err(self.error("DT900", "variant dispatch depth limit exceeded"));
        }
        self.expect(TokenKind::LBrace)?;
        let mut arms = std::collections::BTreeMap::new();
        while !self.at(&TokenKind::RBrace) {
            let variant = self.symbolic_variant_index(constructor)?;
            let body = self.block(depth + 1)?;
            if arms.insert(variant, body).is_some() {
                return Err(self.error("DT001", "duplicate variant match arm"));
            }
        }
        self.expect(TokenKind::RBrace)?;
        if arms.len() != count {
            return Err(Diagnostic::new(
                "DT001",
                "non-exhaustive variant match",
                token.span,
            ));
        }
        Ok(vec![Node {
            kind: NodeKind::VariantMatchExpr {
                union_type,
                arms: arms.into_iter().collect(),
            },
            span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
        }])
    }
    fn variant_match(&mut self, depth: usize) -> Result<Vec<Node>, Diagnostic> {
        let token = self.take()?;
        if !self.binders.is_empty() {
            return self.symbolic_variant_match(token, depth);
        }
        let ty = self.variant_type(token.span)?;
        let Type::Defined(index) = ty else {
            unreachable!()
        };
        let count = match &self.type_table.types[index] {
            crate::type_context::TypeDefinition::TaggedUnion { variants, .. } => variants.len(),
            _ => unreachable!(),
        };
        let context =
            crate::type_context::TypeContext::validate(&self.type_table, &Default::default())
                .map_err(|e| Diagnostic::new("DT001", e.to_string(), token.span))?;
        let copy = context
            .capabilities_of(ty)
            .map_err(|e| Diagnostic::new("DT001", e.to_string(), token.span))?
            .copy;
        let control_depth = if copy { count } else { 1 };
        if count > 32 || depth.saturating_add(control_depth) >= self.limits.max_depth.min(256) {
            return Err(self.error("DT900", "variant dispatch depth limit exceeded"));
        }
        self.expect(TokenKind::LBrace)?;
        let mut arms = std::collections::BTreeMap::new();
        while !self.at(&TokenKind::RBrace) {
            let variant = self.variant_index(ty)?;
            let body = self.block(depth + 1)?;
            if arms.insert(variant, body).is_some() {
                return Err(self.error("DT001", "duplicate variant match arm"));
            }
        }
        self.expect(TokenKind::RBrace)?;
        if arms.len() != count {
            return Err(Diagnostic::new(
                "DT001",
                "non-exhaustive variant match",
                token.span,
            ));
        }
        let span = Span::new(token.span.start, self.tokens[self.cursor - 1].span.end);
        Self::finish_variant_match(ty, copy, arms, span)
    }
    // Copy dispatch expansion has a larger temporary working set than parsing
    // one arm. Keep that storage off every recursively retained parse frame.
    #[inline(never)]
    fn finish_variant_match(
        ty: Type,
        copy: bool,
        arms: std::collections::BTreeMap<usize, Block>,
        span: Span,
    ) -> Result<Vec<Node>, Diagnostic> {
        if !copy {
            return Ok(vec![Node {
                kind: NodeKind::VariantMatch {
                    union_type: ty,
                    arms: arms.into_iter().collect(),
                },
                span,
            }]);
        }
        let binding = format!("_khan_variant_match_{}", span.start);
        let mut tail = vec![Node {
            kind: NodeKind::Trap,
            span,
        }];
        for (variant, body) in arms.into_iter().rev() {
            let mut yes = vec![
                Node {
                    kind: NodeKind::Word(binding.clone()),
                    span,
                },
                Node {
                    kind: NodeKind::VariantPayload {
                        union_type: ty,
                        variant,
                    },
                    span,
                },
            ];
            yes.extend(body);
            tail = vec![
                Node {
                    kind: NodeKind::Word(binding.clone()),
                    span,
                },
                Node {
                    kind: NodeKind::VariantTest {
                        union_type: ty,
                        variant,
                    },
                    span,
                },
                Node {
                    kind: NodeKind::If {
                        then_body: yes,
                        else_body: tail,
                    },
                    span,
                },
            ];
        }
        let mut result = vec![Node {
            kind: NodeKind::Let(binding),
            span,
        }];
        result.extend(tail);
        Ok(result)
    }
    fn shared_instruction(&mut self, depth: usize) -> Result<Node, Diagnostic> {
        let token = self.take()?;
        let TokenKind::Atom(name) = &token.kind else {
            unreachable!()
        };
        let (family, operation) = shared_instruction(name).expect("recognized shared instruction");
        self.expect(TokenKind::LBracket)?;
        let payload = self.type_expression()?;
        self.expect(TokenKind::RBracket)?;
        // Intern the exact operand and result descriptors before checking.
        let tags: &[crate::constructors::Intrinsic] = match family {
            crate::type_context::SharedHandleFamily::LocalStrong
            | crate::type_context::SharedHandleFamily::LocalWeak => &[
                crate::constructors::Intrinsic::LocalShared,
                crate::constructors::Intrinsic::LocalWeak,
                crate::constructors::Intrinsic::LocalUpgrade,
                crate::constructors::Intrinsic::LocalUnwrap,
            ],
            _ => &[
                crate::constructors::Intrinsic::AtomicShared,
                crate::constructors::Intrinsic::AtomicWeak,
                crate::constructors::Intrinsic::AtomicUpgrade,
                crate::constructors::Intrinsic::AtomicUnwrap,
            ],
        };
        for tag in tags {
            let expression = self
                .constructors
                .as_deref_mut()
                .unwrap()
                .intrinsic_application(*tag, vec![payload], token.span, self.limits)?;
            if self.binders.is_empty() {
                self.ground_result(expression)?;
            }
        }
        let kind = match operation {
            Ok(operation) => NodeKind::SharedOperation {
                operation,
                family,
                payload,
            },
            Err(operation) => NodeKind::SharedMatch {
                operation,
                family,
                payload,
                success_body: self.block(depth + 1)?,
                failure_body: self.block(depth + 1)?,
            },
        };
        Ok(Node {
            kind,
            span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
        })
    }

    // Keep the recursive control path independent of growing leaf operations.
    // Debug builds must honor the declared 255-level parser allowance without
    // retaining the record/generic/literal dispatch frame at every level.
    #[inline(never)]
    fn cpu_instruction(&mut self, depth: usize) -> Result<Node, Diagnostic> {
        use crate::cpu_atomic_contract::{Order, Scope};
        let token = self.take()?;
        let TokenKind::Atom(name) = &token.kind else {
            unreachable!("CPU operation token")
        };
        let operation = match name.as_str() {
            "task.scope" => CpuOperation::Scope {
                name: self.ident()?.0,
                body: self.block(depth + 1)?,
            },
            "task.spawn" => CpuOperation::Spawn {
                scope: self.ident()?.0,
                worker: self.worker_reference()?,
            },
            "task.join" => CpuOperation::Join,
            "task.cancel" => CpuOperation::Cancel {
                scope: self.ident()?.0,
            },
            "task.cancel.current" => CpuOperation::CancelCurrent,
            "task.cancelled" => CpuOperation::Cancelled,
            "task.wait_cancelled" => CpuOperation::WaitCancelled,
            "task.error.propagate" => CpuOperation::ErrorPropagate,
            "task.spawn.match"
            | "task.join.match"
            | "channel.send.match"
            | "channel.receive.match" => {
                let (kind, count) = match name.as_str() {
                    "task.spawn.match" => (CpuMatchKind::TaskSpawn, 6),
                    "task.join.match" => (CpuMatchKind::TaskOutcome, 3),
                    "channel.send.match" => (CpuMatchKind::ChannelSend, 5),
                    _ => (CpuMatchKind::ChannelReceive, 5),
                };
                self.charge(count * std::mem::size_of::<Block>())?;
                let mut arms = Vec::with_capacity(count);
                for _ in 0..count {
                    arms.push(self.block(depth + 1)?);
                }
                CpuOperation::Match { kind, arms }
            }
            "channel.new" => {
                let scope = self.ident()?.0;
                self.expect(TokenKind::LBracket)?;
                let payload = self.type_expression()?;
                self.expect(TokenKind::RBracket)?;
                CpuOperation::ChannelNew { scope, payload }
            }
            name if name.starts_with("channel.") => {
                let operation = match name {
                    "channel.send" => CpuChannelOperation::Send,
                    "channel.try_send" => CpuChannelOperation::TrySend,
                    "channel.receive" => CpuChannelOperation::Receive,
                    "channel.try_receive" => CpuChannelOperation::TryReceive,
                    "channel.sender.fork" => CpuChannelOperation::SenderFork,
                    "channel.sender.close" => CpuChannelOperation::SenderClose,
                    "channel.receiver.close" => CpuChannelOperation::ReceiverClose,
                    _ => unreachable!("recognized channel operation"),
                };
                self.expect(TokenKind::LBracket)?;
                let payload = self.type_expression()?;
                self.expect(TokenKind::RBracket)?;
                CpuOperation::Channel { operation, payload }
            }
            name => {
                let operation = cpu_atomic_operation(name).expect("recognized atomic operation");
                self.expect(TokenKind::LBracket)?;
                let scalar = self.type_expression()?;
                self.expect(TokenKind::RBracket)?;
                if !matches!(scalar, TypeExpr::Ground(Type::I32 | Type::I64 | Type::Bool)) {
                    return Err(Diagnostic::new(
                        "CPU001",
                        "atomic operations require an explicit ground i32, i64 or bool",
                        token.span,
                    ));
                }
                if matches!(scalar, TypeExpr::Ground(Type::Bool))
                    && matches!(
                        operation,
                        CpuAtomicOperation::FetchAdd
                            | CpuAtomicOperation::FetchSub
                            | CpuAtomicOperation::FetchMul
                            | CpuAtomicOperation::FetchDiv
                            | CpuAtomicOperation::FetchRem
                            | CpuAtomicOperation::FetchShl
                            | CpuAtomicOperation::FetchShr
                            | CpuAtomicOperation::FetchNeg
                    )
                    || matches!(scalar, TypeExpr::Ground(Type::I32 | Type::I64))
                        && operation == CpuAtomicOperation::FetchNot
                {
                    return Err(Diagnostic::new(
                        "CPU001",
                        "atomic operation does not support this scalar",
                        token.span,
                    ));
                }
                let mut order = None;
                let mut failure_order = None;
                if operation != CpuAtomicOperation::New {
                    order = Some(self.atomic_order()?);
                    if matches!(
                        operation,
                        CpuAtomicOperation::CompareExchange
                            | CpuAtomicOperation::CompareExchangeWeak
                    ) {
                        failure_order = Some(self.atomic_order()?);
                    }
                }
                if operation == CpuAtomicOperation::Load && !order.is_some_and(Order::permits_load)
                    || operation == CpuAtomicOperation::Store
                        && !order.is_some_and(Order::permits_store)
                    || failure_order.is_some_and(|failure| {
                        !order.is_some_and(|success| success.permits_failure(failure))
                    })
                {
                    return Err(Diagnostic::new(
                        "CPU001",
                        "invalid static atomic order",
                        token.span,
                    ));
                }
                let (scope, span) = self.ident()?;
                let scope = match scope.as_str() {
                    "scope.process" => Scope::Process,
                    "scope.thread" => Scope::Thread,
                    _ => {
                        return Err(Diagnostic::new(
                            "CPU001",
                            "expected exact atomic scope",
                            span,
                        ));
                    }
                };
                let intrinsic = if scope == Scope::Process {
                    crate::constructors::Intrinsic::Atomic
                } else {
                    crate::constructors::Intrinsic::ThreadAtomic
                };
                let expression = self
                    .constructors
                    .as_deref_mut()
                    .expect("CPU constructor parser")
                    .intrinsic_application(intrinsic, vec![scalar], token.span, self.limits)?;
                self.ground_result(expression)?;
                CpuOperation::Atomic {
                    operation,
                    scalar,
                    scope,
                    order,
                    failure_order,
                }
            }
        };
        if let Some(control) = crate::constructors::operation_control(&operation) {
            self.intern_control_expression(control, token.span)?;
        }
        Ok(Node {
            kind: NodeKind::Cpu(operation),
            span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
        })
    }

    fn atomic_order(&mut self) -> Result<crate::cpu_atomic_contract::Order, Diagnostic> {
        use crate::cpu_atomic_contract::Order;
        let (name, span) = self.ident()?;
        match name.as_str() {
            "order.relaxed" => Ok(Order::Relaxed),
            "order.acquire" => Ok(Order::Acquire),
            "order.release" => Ok(Order::Release),
            "order.acq_rel" => Ok(Order::AcqRel),
            "order.seq_cst" => Ok(Order::SeqCst),
            _ => Err(Diagnostic::new(
                "CPU001",
                "expected exact static atomic order",
                span,
            )),
        }
    }

    fn instruction(&mut self, depth: usize) -> Result<Node, Diagnostic> {
        let atom = atom_at(self.tokens, self.cursor);
        if self.profile.is_cpu() && atom.is_some_and(cpu_instruction_name) {
            return self.cpu_instruction(depth);
        }
        if (self.profile.is_shared() || self.profile.is_cpu())
            && self.constructors.is_some()
            && atom.is_some_and(|name| shared_instruction(name).is_some())
        {
            return self.shared_instruction(depth);
        }
        if matches!(atom, Some("if" | "while"))
            || ((self.profile.is_data() || self.profile.is_cpu()) && atom == Some("field.with"))
            || ((self.profile.is_text_views() || self.profile.is_cpu())
                && matches!(atom, Some("text.slice.with" | "bytes.slice.with")))
        {
            self.control_instruction(depth)
        } else {
            self.leaf_instruction()
        }
    }
    #[inline(never)]
    fn control_instruction(&mut self, depth: usize) -> Result<Node, Diagnostic> {
        let token = self.take()?;
        let span = token.span;
        let atom = match &token.kind {
            TokenKind::Atom(atom) => atom.as_str(),
            _ => "",
        };
        if (self.profile.is_text_views() || self.profile.is_cpu())
            && (atom == "text.slice.with" || atom == "bytes.slice.with")
        {
            let text = atom == "text.slice.with";
            self.control_octet(span, text, depth)
        } else if atom == "field.with" {
            self.control_field_with(span, depth)
        } else if atom == "if" {
            self.control_if(span, depth)
        } else {
            self.control_while(span, depth)
        }
    }
    // Each control family keeps its own small frame: only these frames and
    // `block` repeat per nested source level.
    fn close_control(&self, kind: NodeKind, start: Span) -> Node {
        Node {
            kind,
            span: Span::new(start.start, self.tokens[self.cursor - 1].span.end),
        }
    }
    #[inline(never)]
    fn control_octet(&mut self, span: Span, text: bool, depth: usize) -> Result<Node, Diagnostic> {
        let body = self.block(depth + 1)?;
        Ok(self.close_control(NodeKind::OctetWith { text, body }, span))
    }
    #[inline(never)]
    fn control_field_with(&mut self, span: Span, depth: usize) -> Result<Node, Diagnostic> {
        let mut head = self.projection_header(span)?;
        let body = self.block(depth + 1)?;
        match &mut head {
            NodeKind::FieldWith { body: slot, .. } | NodeKind::FieldWithExpr { body: slot, .. } => {
                *slot = body
            }
            _ => unreachable!("projection header"),
        }
        Ok(self.close_control(head, span))
    }
    #[inline(never)]
    fn control_if(&mut self, span: Span, depth: usize) -> Result<Node, Diagnostic> {
        let then_body = self.block(depth + 1)?;
        let else_body = if self.at(&TokenKind::Atom("else".into())) {
            self.take()?;
            self.block(depth + 1)?
        } else {
            Vec::new()
        };
        Ok(self.close_control(
            NodeKind::If {
                then_body,
                else_body,
            },
            span,
        ))
    }
    #[inline(never)]
    fn control_while(&mut self, span: Span, depth: usize) -> Result<Node, Diagnostic> {
        let condition = self.block(depth + 1)?;
        let body = self.block(depth + 1)?;
        Ok(self.close_control(NodeKind::While { condition, body }, span))
    }
    #[inline(never)]
    fn projection_header(&mut self, span: Span) -> Result<NodeKind, Diagnostic> {
        if !(self.profile.is_data() || self.profile.is_cpu()) {
            return Err(Diagnostic::new(
                "DT001",
                "field.with requires the data profile",
                span,
            ));
        }
        let (expression, ground, field) = if self.constructors.is_some() {
            let expression = self.constructor_expression()?;
            let (name, name_span) = self.ident()?;
            let catalogue = self.constructors.as_deref_mut().unwrap();
            let TypeExpr::Application(at) = expression else {
                return Err(Diagnostic::new(
                    "DT001",
                    "field.with requires a record constructor",
                    span,
                ));
            };
            let ctor = catalogue.applications[at].nominal()?;
            let field = catalogue.declarations[ctor]
                .fields
                .iter()
                .position(|f| f.name == name)
                .ok_or_else(|| Diagnostic::new("DT001", "unknown record field", name_span))?;
            if self.binders.is_empty() {
                let ground = catalogue.ground(
                    expression,
                    None,
                    self.type_table.to_mut(),
                    self.limits,
                    span,
                )?;
                (Some(expression), Some(ground), field)
            } else {
                (Some(expression), None, field)
            }
        } else {
            let ty = self.ty()?;
            let (name, name_span) = self.ident()?;
            let Type::Defined(at) = ty else {
                return Err(Diagnostic::new(
                    "DT001",
                    "field.with requires a record",
                    span,
                ));
            };
            let Some(crate::type_context::TypeDefinition::Record { fields, .. }) =
                self.type_table.types.get(at)
            else {
                return Err(Diagnostic::new(
                    "DT001",
                    "field.with requires a record",
                    span,
                ));
            };
            let field = fields
                .iter()
                .position(|f| f.name == name)
                .ok_or_else(|| Diagnostic::new("DT001", "unknown record field", name_span))?;
            self.charge(fields.len())?;
            (None, Some(ty), field)
        };
        let (permission, mode_span) = self.ident()?;
        let mode = match permission.as_str() {
            "in" => ParameterMode::In,
            "inout" => ParameterMode::InOut,
            _ => {
                return Err(Diagnostic::new(
                    "E0106",
                    "projection requires in or inout",
                    mode_span,
                ));
            }
        };
        Ok(match ground {
            Some(record_type) => NodeKind::FieldWith {
                record_type,
                field,
                mode,
                body: vec![],
            },
            None => NodeKind::FieldWithExpr {
                record_type: expression.unwrap(),
                field,
                mode,
                body: vec![],
            },
        })
    }
    fn leaf_instruction(&mut self) -> Result<Node, Diagnostic> {
        let token = self.take()?;
        if let TokenKind::Octets(data) = &token.kind {
            if !(self.profile.is_text_bytes() || self.profile.is_cpu()) {
                return Err(Diagnostic::new(
                    "TX001",
                    "text/bytes literals require the data experiment",
                    token.span,
                ));
            }
            self.charge(data.bytes().len())?;
            let kind = if data.is_text() {
                crate::type_context::TypeDefinition::OwnedText
            } else {
                crate::type_context::TypeDefinition::OwnedBytes
            };
            let index = self
                .type_table
                .types
                .iter()
                .position(|t| *t == kind)
                .ok_or_else(|| Diagnostic::new("TX001", "text descriptor absent", token.span))?;
            return Ok(Node {
                kind: NodeKind::OctetLiteral {
                    ty: Type::Defined(index),
                    data: data.clone(),
                },
                span: token.span,
            });
        }
        let TokenKind::Atom(atom) = token.kind else {
            return Err(Diagnostic::new(
                "E0100",
                "expected scalar expression",
                token.span,
            ));
        };
        if (self.profile.is_text_bytes() || self.profile.is_cpu())
            && let Some(operation) = crate::octets::Operation::parse(&atom)
        {
            return Ok(Node {
                kind: NodeKind::OctetOperation(operation),
                span: token.span,
            });
        }
        let kind = match atom.as_str() {
            "enum.new" if (self.profile.is_active_variants() || self.profile.is_cpu()) => {
                if !self.binders.is_empty() {
                    let (union_type, constructor) = self.symbolic_variant_type(token.span)?;
                    let variant = self.symbolic_variant_index(constructor)?;
                    return Ok(Node {
                        kind: NodeKind::VariantNewExpr {
                            union_type,
                            variant,
                        },
                        span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
                    });
                }
                let union_type = self.variant_type(token.span)?;
                let variant = self.variant_index(union_type)?;
                NodeKind::VariantNew {
                    union_type,
                    variant,
                }
            }
            "field.borrow" if (self.profile.is_returned_loans() || self.profile.is_cpu()) => {
                match self.projection_header(token.span)? {
                    NodeKind::FieldWith {
                        record_type,
                        field,
                        mode,
                        ..
                    } => NodeKind::FieldBorrow {
                        record_type,
                        field,
                        mode,
                    },
                    NodeKind::FieldWithExpr {
                        record_type,
                        field,
                        mode,
                        ..
                    } => NodeKind::FieldBorrowExpr {
                        record_type,
                        field,
                        mode,
                    },
                    _ => unreachable!("projection header"),
                }
            }
            "record.new" if (self.profile.is_data() || self.profile.is_cpu()) => {
                if self.constructors.is_some() {
                    let expression = self.constructor_expression()?;
                    if !self.binders.is_empty() {
                        return Ok(Node {
                            kind: NodeKind::RecordNewExpr(expression),
                            span: Span::new(
                                token.span.start,
                                self.tokens[self.cursor - 1].span.end,
                            ),
                        });
                    }
                    let ty = self.constructors.as_deref_mut().unwrap().ground(
                        expression,
                        None,
                        self.type_table.to_mut(),
                        self.limits,
                        token.span,
                    )?;
                    return Ok(Node {
                        kind: NodeKind::RecordNew(ty),
                        span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
                    });
                }
                let ty = self.ty()?;
                if !matches!(ty, Type::Defined(_)) {
                    return Err(self.error("DT001", "record.new requires a record type"));
                }
                NodeKind::RecordNew(ty)
            }
            "field.take" | "field.init" | "field.replace"
                if (self.profile.is_data() || self.profile.is_cpu()) =>
            {
                let action = match atom.as_str() {
                    "field.take" => crate::ast::FieldAction::Take,
                    "field.init" => crate::ast::FieldAction::Init,
                    _ => crate::ast::FieldAction::Replace,
                };
                if self.constructors.is_some() {
                    let expression = self.constructor_expression()?;
                    let (name, name_span) = self.ident()?;
                    let TypeExpr::Application(app) = expression else {
                        return Err(Diagnostic::new(
                            "DT001",
                            "partial field operation requires a record constructor",
                            token.span,
                        ));
                    };
                    let catalogue = self.constructors.as_deref().unwrap();
                    let ctor = catalogue.applications[app].nominal()?;
                    let field_work = catalogue.declarations[ctor]
                        .fields
                        .len()
                        .saturating_mul(name.len().saturating_add(1));
                    self.charge(field_work)?;
                    let catalogue = self.constructors.as_deref_mut().unwrap();
                    let field = catalogue.declarations[ctor]
                        .fields
                        .iter()
                        .position(|f| f.name == name)
                        .ok_or_else(|| {
                            Diagnostic::new("DT001", "unknown record field", name_span)
                        })?;
                    let kind = if !self.binders.is_empty() {
                        NodeKind::FieldActionExpr {
                            record_type: expression,
                            field,
                            action,
                        }
                    } else {
                        let record_type = catalogue.ground(
                            expression,
                            None,
                            self.type_table.to_mut(),
                            self.limits,
                            token.span,
                        )?;
                        NodeKind::FieldAction {
                            record_type,
                            field,
                            action,
                        }
                    };
                    return Ok(Node {
                        kind,
                        span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
                    });
                }
                let record_type = self.ty()?;
                let (name, span) = self.ident()?;
                let Type::Defined(index) = record_type else {
                    return Err(Diagnostic::new(
                        "DT001",
                        "partial field operation requires a record type",
                        span,
                    ));
                };
                let Some(crate::type_context::TypeDefinition::Record { fields, .. }) =
                    self.type_table.types.get(index)
                else {
                    return Err(Diagnostic::new(
                        "DT001",
                        "partial field operation requires a record type",
                        span,
                    ));
                };
                let field_work = fields.len().saturating_mul(name.len().saturating_add(1));
                self.charge(field_work)?;
                let Some(crate::type_context::TypeDefinition::Record { fields, .. }) =
                    self.type_table.types.get(index)
                else {
                    unreachable!("validated record descriptor");
                };
                let field = fields
                    .iter()
                    .position(|f| f.name == name)
                    .ok_or_else(|| Diagnostic::new("DT001", "unknown record field", span))?;
                NodeKind::FieldAction {
                    record_type,
                    field,
                    action,
                }
            }
            "field.get" if (self.profile.is_data() || self.profile.is_cpu()) => {
                if self.constructors.is_some() {
                    let expression = self.constructor_expression()?;
                    let (name, name_span) = self.ident()?;
                    let catalogue = self.constructors.as_deref_mut().unwrap();
                    let TypeExpr::Application(app) = expression else {
                        return Err(Diagnostic::new(
                            "DT001",
                            "field.get requires a record constructor",
                            token.span,
                        ));
                    };
                    let ctor = catalogue.applications[app].nominal()?;
                    let field = catalogue.declarations[ctor]
                        .fields
                        .iter()
                        .position(|f| f.name == name)
                        .ok_or_else(|| {
                            Diagnostic::new("DT001", "unknown record field", name_span)
                        })?;
                    let kind = if !self.binders.is_empty() {
                        NodeKind::RecordGetExpr {
                            record_type: expression,
                            field,
                        }
                    } else {
                        let record_type = catalogue.ground(
                            expression,
                            None,
                            self.type_table.to_mut(),
                            self.limits,
                            token.span,
                        )?;
                        NodeKind::RecordGet { record_type, field }
                    };
                    return Ok(Node {
                        kind,
                        span: Span::new(token.span.start, self.tokens[self.cursor - 1].span.end),
                    });
                }
                let record_type = self.ty()?;
                let (name, span) = self.ident()?;
                let Type::Defined(index) = record_type else {
                    return Err(Diagnostic::new(
                        "DT001",
                        "field.get requires a record type",
                        span,
                    ));
                };
                let Some(crate::type_context::TypeDefinition::Record { fields, .. }) =
                    self.type_table.types.get(index)
                else {
                    return Err(Diagnostic::new(
                        "DT001",
                        "field.get requires a record type",
                        span,
                    ));
                };
                let field_work = fields.len().saturating_add(name.len());
                let field = fields
                    .iter()
                    .position(|f| f.name == name)
                    .ok_or_else(|| Diagnostic::new("DT001", "unknown record field", span))?;
                self.charge(field_work)?;
                NodeKind::RecordGet { record_type, field }
            }
            "generic.call"
                if matches!(
                    self.profile,
                    crate::check::LanguageProfile::AnnotatedGenericsExperiment0
                        | crate::check::LanguageProfile::DataTypesExperiment0
                        | crate::check::LanguageProfile::ActiveVariantsExperiment0
                        | crate::check::LanguageProfile::TextVariantsExperiment0
                        | crate::check::LanguageProfile::TextBytesExperiment0
                        | crate::check::LanguageProfile::TextViewsExperiment0
                        | crate::check::LanguageProfile::TextViewsVariantsExperiment0
                        | crate::check::LanguageProfile::ReturnedLoansExperiment0
                        | crate::check::LanguageProfile::SharedOwnershipExperiment0
                        | crate::check::LanguageProfile::CpuConcurrencyExperiment0
                ) =>
            {
                let (callee, _) = self.ident()?;
                self.expect(TokenKind::LBracket)?;
                let mut type_arguments = Vec::new();
                while !self.at(&TokenKind::RBracket) {
                    if type_arguments.len() >= 8 {
                        return Err(self.error("G900", "generic type argument limit exceeded"));
                    }
                    type_arguments.push(self.type_expression()?);
                }
                self.expect(TokenKind::RBracket)?;
                NodeKind::GenericCall {
                    callee,
                    type_arguments,
                }
            }
            "trap" if self.profile.is_experimental() => NodeKind::Trap,
            "true" => NodeKind::Push(Literal::Bool(true)),
            "false" => NodeKind::Push(Literal::Bool(false)),
            "let" => NodeKind::Let(self.ident()?.0),
            "unsafe.call" => NodeKind::ForeignCall(self.ident()?.0),
            _ if looks_numeric(&atom) => {
                self.charge(atom.len())?;
                NodeKind::Push(parse_literal(&atom, token.span)?)
            }
            _ => NodeKind::Word(atom),
        };
        let end = self.tokens[self.cursor - 1].span.end;
        Ok(Node {
            kind,
            span: Span::new(token.span.start, end),
        })
    }
}

fn atom_at(tokens: &[Token], cursor: usize) -> Option<&str> {
    match &tokens.get(cursor)?.kind {
        TokenKind::Atom(atom) => Some(atom),
        _ => None,
    }
}

pub(crate) fn declaration_boundary(tokens: &[Token], cursor: usize) -> bool {
    let cursor = if atom_at(tokens, cursor) == Some("pub") {
        cursor + 1
    } else {
        cursor
    };
    match atom_at(tokens, cursor) {
        Some("fn") => {
            atom_at(tokens, cursor + 1).is_some_and(valid_identifier)
                && matches!(
                    tokens.get(cursor + 2).map(|t| &t.kind),
                    Some(TokenKind::LParen)
                )
        }
        Some("word") => {
            atom_at(tokens, cursor + 1).is_some_and(valid_identifier)
                && (matches!(
                    tokens.get(cursor + 2).map(|t| &t.kind),
                    Some(TokenKind::LBracket)
                ) || matches!(atom_at(tokens, cursor + 2), Some("infer" | "generic")))
        }
        Some("extern") => {
            atom_at(tokens, cursor + 1) == Some("c")
                && atom_at(tokens, cursor + 2) == Some("fn")
                && atom_at(tokens, cursor + 3).is_some_and(valid_identifier)
                && matches!(
                    tokens.get(cursor + 4).map(|t| &t.kind),
                    Some(TokenKind::LParen)
                )
        }
        _ => false,
    }
}

fn cpu_atomic_operation(name: &str) -> Option<CpuAtomicOperation> {
    use CpuAtomicOperation::*;
    Some(match name {
        "atomic.new" => New,
        "atomic.load" => Load,
        "atomic.store" => Store,
        "atomic.exchange" => Exchange,
        "atomic.compare_exchange" => CompareExchange,
        "atomic.compare_exchange_weak" => CompareExchangeWeak,
        "atomic.fetch_add" => FetchAdd,
        "atomic.fetch_sub" => FetchSub,
        "atomic.fetch_mul" => FetchMul,
        "atomic.fetch_div" => FetchDiv,
        "atomic.fetch_rem" => FetchRem,
        "atomic.fetch_shl" => FetchShl,
        "atomic.fetch_shr" => FetchShr,
        "atomic.fetch_and" => FetchAnd,
        "atomic.fetch_or" => FetchOr,
        "atomic.fetch_xor" => FetchXor,
        "atomic.fetch_neg" => FetchNeg,
        "atomic.fetch_not" => FetchNot,
        _ => return None,
    })
}

pub(crate) fn cpu_instruction_name(name: &str) -> bool {
    cpu_atomic_operation(name).is_some()
        || matches!(
            name,
            "task.scope"
                | "task.spawn"
                | "task.join"
                | "task.spawn.match"
                | "task.join.match"
                | "channel.new"
                | "channel.send"
                | "channel.try_send"
                | "channel.receive"
                | "channel.try_receive"
                | "channel.sender.fork"
                | "channel.sender.close"
                | "channel.receiver.close"
                | "channel.send.match"
                | "channel.receive.match"
                | "task.cancel"
                | "task.cancel.current"
                | "task.cancelled"
                | "task.wait_cancelled"
                | "task.error.propagate"
        )
}

pub(crate) fn recover_declaration(
    tokens: &[Token],
    cursor: usize,
    limits: &Limits,
    profile: crate::check::LanguageProfile,
    collector: &mut crate::diagnostics::Collector,
) -> usize {
    if !collector.work(1) {
        return tokens.len();
    }
    let names = std::collections::BTreeMap::new();
    let table = crate::type_context::RawTypeTable::legacy();
    let mut parser = Parser {
        controls: Vec::new(),
        control_expressions: Vec::new(),
        type_names: &names,
        type_table: std::borrow::Cow::Borrowed(&table),
        constructor_names: &std::collections::BTreeMap::new(),
        constructors: None,
        tokens,
        cursor,
        limits,
        profile,
        binders: Vec::new(),
        recovery: Some(collector),
        module_work: None,
        loan_work: 0,
    };
    let parsed = if atom_at(tokens, cursor) == Some("word")
        && atom_at(tokens, cursor + 2) == Some("generic")
    {
        parser.generic_word().map(|_| ())
    } else {
        parser.function().map(|_| ())
    };
    let mut next = parser.cursor;
    parser.binders.clear();
    if let Err(error) = parsed {
        let collector = parser.recovery.as_mut().expect("reporting parser");
        if !collector.halted() && !collector.push(error) {
            return tokens.len();
        }
        // A failed identifier/type routine may already have consumed the next
        // header's leading token. Reconsider that token, never the old start.
        next = next.saturating_sub(1).max(cursor + 1);
        while next < tokens.len()
            && !declaration_boundary(tokens, next)
            && !matches!(atom_at(tokens, next), Some("module" | "use" | "pub"))
        {
            if !collector.work(1) {
                return tokens.len();
            }
            next += 1;
        }
    }
    next
}

pub(crate) fn recover_source(
    tokens: &[Token],
    limits: &Limits,
    profile: crate::check::LanguageProfile,
    collector: &mut crate::diagnostics::Collector,
) {
    let mut cursor = 0;
    let mut attempts = 0;
    while cursor < tokens.len() && !collector.halted() {
        if attempts >= limits.max_functions {
            collector.push(Diagnostic::new(
                "E0101",
                "function limit exceeded",
                tokens[cursor].span,
            ));
            break;
        }
        attempts += 1;
        cursor = recover_declaration(tokens, cursor, limits, profile, collector);
    }
}

fn shared_instruction(
    name: &str,
) -> Option<(
    crate::type_context::SharedHandleFamily,
    Result<crate::ast::SharedOperation, crate::ast::SharedMatchOperation>,
)> {
    use crate::ast::{SharedMatchOperation as M, SharedOperation as O};
    use crate::type_context::SharedHandleFamily as F;
    let (family, operation, weak) = if let Some(rest) = name.strip_prefix("local.shared.") {
        (F::LocalStrong, rest, false)
    } else if let Some(rest) = name.strip_prefix("local.weak.") {
        (F::LocalWeak, rest, true)
    } else if let Some(rest) = name.strip_prefix("atomic.shared.") {
        (F::AtomicStrong, rest, false)
    } else {
        (F::AtomicWeak, name.strip_prefix("atomic.weak.")?, true)
    };
    let operation = match operation {
        "new" if !weak => Ok(O::New),
        "retain" => Ok(O::Retain),
        "downgrade" if !weak => Ok(O::Downgrade),
        "empty" if weak => Ok(O::Empty),
        "drop" => Ok(O::Drop),
        "payload" if !weak => Ok(O::Payload),
        "upgrade.match" if weak => Err(M::Upgrade),
        "try_unwrap.match" if !weak => Err(M::Unwrap),
        _ => return None,
    };
    Some((family, operation))
}

pub fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

fn looks_numeric(atom: &str) -> bool {
    atom.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || (atom.starts_with(['-', '+']) && atom.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
}

fn parse_literal(atom: &str, span: Span) -> Result<Literal, Diagnostic> {
    let (digits, suffix) = ["i64", "i32", "f32", "f64"]
        .iter()
        .find_map(|s| atom.strip_suffix(s).map(|n| (n, *s)))
        .unwrap_or((atom, ""));
    if digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return Err(Diagnostic::new("E0105", "invalid numeric separator", span));
    }
    // Separators may appear only between decimal digits, never beside signs/dots/exponents.
    let bytes = digits.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'_'
            && (i == 0
                || i + 1 == bytes.len()
                || !bytes[i - 1].is_ascii_digit()
                || !bytes[i + 1].is_ascii_digit())
        {
            return Err(Diagnostic::new(
                "E0105",
                "numeric separator must occur between digits",
                span,
            ));
        }
    }
    let digits = digits.replace('_', "");
    let result = match suffix {
        "i32" => digits.parse::<i32>().ok().map(Literal::I32),
        "i64" => digits.parse::<i64>().ok().map(Literal::I64),
        "f32" => digits
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Literal::F32),
        "f64" => digits
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Literal::F64),
        _ if digits.contains(['.', 'e', 'E']) => digits
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Literal::F64),
        _ => digits.parse::<i64>().ok().map(Literal::I64),
    };
    result
        .ok_or_else(|| Diagnostic::new("E0105", "malformed or out-of-range numeric literal", span))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConstructorHeader {
    pub declaration: crate::constructors::ConstructorDeclaration,
    pub name_span: Span,
    pub token_start: usize,
    pub token_body: usize,
    pub token_end: usize,
}

pub(crate) fn collect_module_constructor_headers(
    tokens: &[Token],
    limits: &Limits,
    source_digest: [u8; 32],
) -> Result<Vec<ConstructorHeader>, Diagnostic> {
    collect_constructor_headers(tokens, limits, source_digest, false, false)
}

pub(crate) fn collect_shared_module_constructor_headers(
    tokens: &[Token],
    limits: &Limits,
    source_digest: [u8; 32],
) -> Result<Vec<ConstructorHeader>, Diagnostic> {
    collect_constructor_headers(tokens, limits, source_digest, false, true)
}

fn collect_constructor_headers(
    tokens: &[Token],
    limits: &Limits,
    source_digest: [u8; 32],
    source_types: bool,
    executable_shared: bool,
) -> Result<Vec<ConstructorHeader>, Diagnostic> {
    module_token_budget(tokens, limits)?;
    let mut cursor = 0usize;
    let mut headers = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    while cursor < tokens.len() {
        let start = cursor;
        let public = atom_at(tokens, cursor) == Some("pub");
        if public {
            cursor += 1;
        }
        if !matches!(atom_at(tokens, cursor), Some("record" | "enum")) {
            if source_types {
                return Err(Diagnostic::new(
                    "ST001",
                    "source-type compilation accepts only record and enum declarations",
                    tokens[start].span,
                ));
            }
            // Skip one complete ordinary/template declaration; nested records
            // inside a function are not top-level constructor declarations.
            if atom_at(tokens, cursor) == Some("extern") {
                while cursor < tokens.len() && tokens[cursor].kind != TokenKind::Semicolon {
                    cursor += 1;
                }
                if cursor == tokens.len() {
                    return Err(Diagnostic::new(
                        "E0100",
                        "unterminated extern declaration",
                        tokens[start].span,
                    ));
                }
                cursor += 1;
                continue;
            }
            while cursor < tokens.len() && tokens[cursor].kind != TokenKind::LBrace {
                cursor += 1;
            }
            if cursor == tokens.len() {
                break;
            }
            let mut depth = 1usize;
            cursor += 1;
            while cursor < tokens.len() && depth != 0 {
                match tokens[cursor].kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => depth -= 1,
                    _ => {}
                }
                cursor += 1;
            }
            if depth != 0 {
                return Err(Diagnostic::new(
                    "E0100",
                    "unterminated declaration body",
                    tokens[start].span,
                ));
            }
            continue;
        }
        let tagged_union = atom_at(tokens, cursor) == Some("enum");
        cursor += 1;
        let name = atom_at(tokens, cursor)
            .filter(|n| valid_identifier(n) && !n.contains('.'))
            .ok_or_else(|| {
                Diagnostic::new(
                    "DT001",
                    "expected record constructor name",
                    tokens[start].span,
                )
            })?
            .to_owned();
        let name_span = tokens[cursor].span;
        cursor += 1;
        if name.len() > 256
            || crate::check::reserved_in_profile(
                &name,
                crate::check::LanguageProfile::DataTypesExperiment0,
            )
            || matches!(
                name.as_str(),
                "i64" | "i32" | "bool" | "f32" | "f64" | "Buffer" | "Copy" | "Numeric" | "Integer"
            )
            || (source_types || executable_shared)
                && crate::constructors::Intrinsic::parse(&name).is_some()
            || (source_types || executable_shared)
                && matches!(name.as_str(), "Text" | "Bytes" | "Transfer" | "Share")
            || !names.insert(name.clone())
        {
            return Err(Diagnostic::new(
                "DT001",
                "duplicate or reserved constructor name",
                name_span,
            ));
        }
        if headers.len() >= limits.max_functions.min(4090) {
            return Err(Diagnostic::new(
                "DT900",
                "constructor declaration count exceeded",
                name_span,
            ));
        }
        let mut binders = Vec::new();
        if atom_at(tokens, cursor) == Some("generic") {
            cursor += 1;
            if tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::LBracket) {
                return Err(Diagnostic::new(
                    "E0100",
                    "expected generic binder bracket",
                    name_span,
                ));
            }
            cursor += 1;
            let mut binder_names = std::collections::BTreeSet::new();
            while tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::RBracket) {
                let name = atom_at(tokens, cursor)
                    .filter(|n| n.len() <= 256 && valid_identifier(n) && !n.contains('.'))
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "G001",
                            "expected constructor binder",
                            tokens.get(cursor).map_or(name_span, |t| t.span),
                        )
                    })?
                    .to_owned();
                let span = tokens[cursor].span;
                cursor += 1;
                if binders.len() >= 8 {
                    return Err(Diagnostic::new(
                        "DT900",
                        "constructor binder count exceeded",
                        span,
                    ));
                }
                if !binder_names.insert(name.clone())
                    || crate::check::reserved_in_profile(
                        &name,
                        crate::check::LanguageProfile::DataTypesExperiment0,
                    )
                    || (source_types || executable_shared)
                        && crate::constructors::Intrinsic::parse(&name).is_some()
                    || (source_types || executable_shared)
                        && matches!(
                            name.as_str(),
                            "Text"
                                | "Bytes"
                                | "Transfer"
                                | "Share"
                                | "Copy"
                                | "Numeric"
                                | "Integer"
                                | "i64"
                                | "i32"
                                | "bool"
                                | "f32"
                                | "f64"
                                | "Buffer"
                        )
                {
                    return Err(Diagnostic::new(
                        "G001",
                        "duplicate or reserved constructor binder",
                        span,
                    ));
                }
                binders.push(TypeParameter {
                    name,
                    bounds: CapabilitySet::EMPTY,
                    span,
                });
            }
            cursor += 1;
            if binders.is_empty() {
                return Err(Diagnostic::new(
                    "G001",
                    "generic constructor requires a binder",
                    name_span,
                ));
            }
            if atom_at(tokens, cursor) != Some("where")
                || tokens.get(cursor + 1).map(|t| &t.kind) != Some(&TokenKind::LBracket)
            {
                return Err(Diagnostic::new(
                    "G001",
                    "constructor requires explicit bounds",
                    name_span,
                ));
            }
            cursor += 2;
            let mut bounded = std::collections::BTreeSet::new();
            while tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::RBracket) {
                let binder = atom_at(tokens, cursor)
                    .ok_or_else(|| Diagnostic::new("G001", "expected binder bound", name_span))?;
                let at = binders
                    .iter()
                    .position(|b| b.name == binder)
                    .ok_or_else(|| {
                        Diagnostic::new("G001", "bound names unknown binder", tokens[cursor].span)
                    })?;
                let constraint = atom_at(tokens, cursor + 1)
                    .and_then(TypeConstraint::parse)
                    .filter(|bound| {
                        source_types
                            || executable_shared
                            || CapabilitySet::single(*bound).legacy_constraint().is_some()
                    })
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "G001",
                            "unknown constructor capability",
                            tokens.get(cursor + 1).map_or(name_span, |t| t.span),
                        )
                    })?;
                let pair = (
                    at,
                    if source_types || executable_shared {
                        constraint as u8
                    } else {
                        0
                    },
                );
                if !bounded.insert(pair) {
                    return Err(Diagnostic::new(
                        "G001",
                        "duplicate constructor bound",
                        tokens[cursor].span,
                    ));
                }
                binders[at].bounds = binders[at].bounds.union(CapabilitySet::single(constraint));
                cursor += 2;
            }
            cursor += 1;
            if !source_types && !executable_shared && bounded.len() != binders.len() {
                return Err(Diagnostic::new(
                    "G001",
                    "each constructor binder needs one explicit bound",
                    name_span,
                ));
            }
        }
        if tokens.get(cursor).map(|t| &t.kind) != Some(&TokenKind::LBrace) {
            return Err(Diagnostic::new(
                "E0100",
                "expected record body",
                tokens.get(cursor).map_or(name_span, |t| t.span),
            ));
        }
        cursor += 1;
        let token_body = cursor;
        while cursor < tokens.len() && tokens[cursor].kind != TokenKind::RBrace {
            if tokens[cursor].kind == TokenKind::LBrace {
                return Err(Diagnostic::new(
                    "DT001",
                    "nested declaration in record",
                    tokens[cursor].span,
                ));
            }
            cursor += 1;
        }
        if cursor == tokens.len() {
            return Err(Diagnostic::new(
                "E0100",
                "unterminated record body",
                name_span,
            ));
        }
        cursor += 1;
        let span = Span::new(tokens[start].span.start, tokens[cursor - 1].span.end);
        headers.push(ConstructorHeader {
            declaration: crate::constructors::ConstructorDeclaration {
                tagged_union,
                name,
                source_digest,
                binders,
                fields: Vec::new(),
                span,
                public,
            },
            name_span,
            token_start: start,
            token_body,
            token_end: cursor,
        });
    }
    Ok(headers)
}

pub(crate) fn parse_module_constructor_fields(
    tokens: &[Token],
    limits: &Limits,
    headers: &[(ConstructorHeader, usize)],
    names: &std::collections::BTreeMap<String, usize>,
    catalogue: &mut crate::constructors::Catalogue,
    profile: crate::check::LanguageProfile,
) -> Result<(), Diagnostic> {
    if profile.is_cpu() {
        for (header, _) in headers {
            if crate::check::reserved_in_profile(&header.declaration.name, profile)
                || header
                    .declaration
                    .binders
                    .iter()
                    .any(|binder| crate::check::reserved_in_profile(&binder.name, profile))
            {
                return Err(Diagnostic::new(
                    "CPU001",
                    "CPU constructor declarations cannot shadow intrinsic names",
                    header.declaration.span,
                ));
            }
        }
    }
    parse_constructor_fields(tokens, limits, headers, names, catalogue, profile, false).map(|_| ())
}

fn parse_constructor_fields(
    tokens: &[Token],
    limits: &Limits,
    headers: &[(ConstructorHeader, usize)],
    names: &std::collections::BTreeMap<String, usize>,
    catalogue: &mut crate::constructors::Catalogue,
    profile: crate::check::LanguageProfile,
    source_types: bool,
) -> Result<crate::type_context::RawTypeTable, Diagnostic> {
    let empty = std::collections::BTreeMap::new();
    let table = if source_types || (profile.is_shared() || profile.is_cpu()) {
        let mut table = crate::type_context::RawTypeTable::legacy();
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedText);
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedBytes);
        table
    } else {
        octet_source_table(tokens, profile)
    };
    let mut total_fields = 0usize;
    for (header, ctor) in headers {
        if *ctor >= catalogue.declarations.len()
            || header.token_end > tokens.len()
            || header.token_body >= header.token_end
        {
            return Err(Diagnostic::new(
                "DT001",
                "invalid constructor header mapping",
                header.declaration.span,
            ));
        }
        if header.declaration.binders.len() > 8 {
            return Err(Diagnostic::new(
                "DT900",
                "constructor binder limit exceeded",
                header.declaration.span,
            ));
        }
        let binders = header
            .declaration
            .binders
            .iter()
            .map(|b| b.name.clone())
            .collect();
        if header.declaration.binders.iter().any(|b| {
            names.contains_key(&b.name) || crate::check::reserved_in_profile(&b.name, profile)
        }) {
            return Err(Diagnostic::new(
                "G001",
                "constructor binder shadows a type declaration",
                header.declaration.span,
            ));
        }
        let mut parser = Parser {
            controls: Vec::new(),
            control_expressions: Vec::new(),
            tokens,
            cursor: header.token_body,
            limits,
            profile,
            binders,
            recovery: None,
            module_work: Some(0),
            loan_work: 0,
            type_names: &empty,
            type_table: std::borrow::Cow::Borrowed(&table),
            constructor_names: names,
            constructors: Some(catalogue),
        };
        let mut fields = Vec::new();
        let mut field_names = std::collections::BTreeSet::new();
        while !parser.at(&TokenKind::RBrace) {
            if fields.len() >= limits.max_stack_items.min(4096)
                || total_fields >= limits.max_tokens.min(65_536)
            {
                return Err(parser.error("DT900", "constructor field count exceeded"));
            }
            let start = parser.span();
            let public = atom_at(tokens, parser.cursor) == Some("pub");
            if public {
                parser.take()?;
            }
            let name_bytes = atom_at(tokens, parser.cursor).map_or(0, str::len);
            if name_bytes > 256 {
                return Err(parser.error("DT900", "constructor field name limit exceeded"));
            }
            let field_span = parser.span();
            parser
                .constructors
                .as_deref_mut()
                .unwrap()
                .reserve_field(name_bytes, limits, field_span)?;
            let (name, name_span) = parser.ident()?;
            if name.len() > 256 || !field_names.insert(name.clone()) {
                return Err(Diagnostic::new(
                    "DT001",
                    "duplicate or oversized constructor field",
                    name_span,
                ));
            }
            let type_start = parser.span().start;
            let expression = parser.constructor_expression_mode(
                source_types || (profile.is_shared() || profile.is_cpu()),
            )?;
            let type_span = Span::new(type_start, tokens[parser.cursor - 1].span.end);
            fields.push(crate::constructors::ConstructorField {
                name,
                expression,
                span: Span::new(start.start, type_span.end),
                name_span,
                type_span,
                public,
            });
            total_fields += 1;
            if !parser.at(&TokenKind::RBrace) {
                parser.expect(TokenKind::Comma)?;
            }
        }
        if parser.cursor + 1 != header.token_end {
            return Err(parser.error("DT001", "constructor field range mismatch"));
        }
        parser
            .constructors
            .as_deref_mut()
            .unwrap()
            .set_reserved_fields(*ctor, fields, header.declaration.span)?;
    }
    Ok(table)
}

/// Reused declaration-name index and intrinsic table for all requested roots.
pub(crate) struct SourceTypeScope {
    names: std::collections::BTreeMap<String, usize>,
    table: crate::type_context::RawTypeTable,
}

/// Standalone type-only grammar reuses the actual declaration inventory and
/// canonical constructor-expression parser. No executable profile is introduced.
pub(crate) fn parse_source_types(
    tokens: &[Token],
    limits: &Limits,
    digest: [u8; 32],
) -> Result<(crate::constructors::Catalogue, SourceTypeScope), Diagnostic> {
    let headers = collect_constructor_headers(tokens, limits, digest, true, false)?;
    let mut catalogue = crate::constructors::Catalogue::default();
    let mut names = std::collections::BTreeMap::new();
    let mut mapped = Vec::new();
    for (ordinal, header) in headers.into_iter().enumerate() {
        names.insert(header.declaration.name.clone(), ordinal);
        catalogue.declarations.push(header.declaration.clone());
        mapped.push((header, ordinal));
    }
    let table = parse_constructor_fields(
        tokens,
        limits,
        &mapped,
        &names,
        &mut catalogue,
        crate::check::LanguageProfile::TextVariantsExperiment0,
        true,
    )?;
    Ok((catalogue, SourceTypeScope { names, table }))
}

pub(crate) fn parse_source_type_root(
    tokens: &[Token],
    limits: &Limits,
    catalogue: &mut crate::constructors::Catalogue,
    scope: &SourceTypeScope,
) -> Result<TypeExpr, Diagnostic> {
    module_token_budget(tokens, limits)?;
    let empty = std::collections::BTreeMap::new();
    let mut parser = Parser {
        controls: Vec::new(),
        control_expressions: Vec::new(),
        tokens,
        cursor: 0,
        limits,
        profile: crate::check::LanguageProfile::TextVariantsExperiment0,
        binders: Vec::new(),
        recovery: None,
        module_work: Some(0),
        loan_work: 0,
        type_names: &empty,
        type_table: std::borrow::Cow::Borrowed(&scope.table),
        constructor_names: &scope.names,
        constructors: Some(catalogue),
    };
    let root = parser.constructor_expression_mode(true)?;
    if parser.cursor != tokens.len() {
        return Err(parser.error("ST001", "expected exactly one requested root type"));
    }
    Ok(root)
}

type ModuleControlDeclarations = (
    Vec<ModuleFunctionDeclaration>,
    Vec<ControlType>,
    Vec<ControlExpr>,
);

pub(crate) fn parse_module_declarations_with_controls(
    tokens: &[Token],
    limits: &Limits,
    names: &std::collections::BTreeMap<String, usize>,
    catalogue: &mut crate::constructors::Catalogue,
    table: &mut crate::type_context::RawTypeTable,
    headers: &[ConstructorHeader],
    profile: crate::check::LanguageProfile,
) -> Result<ModuleControlDeclarations, Diagnostic> {
    module_token_budget(tokens, limits)?;
    catalogue.cpu_source = profile.is_cpu();
    catalogue.shared_source = profile.is_shared() || profile.is_cpu();
    let empty = std::collections::BTreeMap::new();
    let owned = std::mem::replace(table, crate::type_context::RawTypeTable::legacy());
    let mut parser = Parser {
        controls: Vec::new(),
        control_expressions: Vec::new(),
        tokens,
        cursor: 0,
        limits,
        profile,
        binders: Vec::new(),
        recovery: None,
        module_work: Some(0),
        loan_work: 0,
        type_names: &empty,
        type_table: std::borrow::Cow::Owned(owned),
        constructor_names: names,
        constructors: Some(catalogue),
    };
    let mut records = headers.iter().peekable();
    let mut declarations = Vec::new();
    while parser.cursor < tokens.len() {
        if records
            .peek()
            .is_some_and(|h| h.token_start == parser.cursor)
        {
            parser.cursor = records.next().unwrap().token_end;
            continue;
        }
        if declarations.len() >= limits.max_functions {
            return Err(parser.error("E0101", "function count exceeded"));
        }
        let start = parser.span();
        let public = atom_at(tokens, parser.cursor) == Some("pub");
        if public {
            parser.take()?;
        }
        if public && atom_at(tokens, parser.cursor) == Some("extern") {
            return Err(parser.error("M001", "pub does not apply to extern"));
        }
        let declaration = if atom_at(tokens, parser.cursor) == Some("word")
            && atom_at(tokens, parser.cursor + 2) == Some("generic")
        {
            Declaration::GenericWord(parser.generic_word()?)
        } else {
            Declaration::Function(parser.function()?)
        };
        let span = Span::new(start.start, tokens[parser.cursor - 1].span.end);
        declarations.push(ModuleFunctionDeclaration {
            declaration,
            public,
            span,
        });
    }
    *table = parser.type_table.into_owned();
    Ok((declarations, parser.controls, parser.control_expressions))
}

fn parse_constructor_source(
    tokens: &[Token],
    limits: &Limits,
    profile: crate::check::LanguageProfile,
    source_digest: [u8; 32],
) -> Result<SourceProgram, Diagnostic> {
    let headers = collect_constructor_headers(
        tokens,
        limits,
        source_digest,
        false,
        profile.is_shared() || profile.is_cpu(),
    )?;
    if (profile.is_text_bytes() || profile.is_cpu())
        && headers
            .iter()
            .any(|header| crate::check::reserved_in_profile(&header.declaration.name, profile))
    {
        return Err(Diagnostic::new(
            "DT001",
            "constructor name is reserved in the text-bytes experiment",
            headers[0].name_span,
        ));
    }
    if headers.iter().any(|h| h.declaration.public) {
        return Err(Diagnostic::new(
            "DT001",
            "standalone record declarations do not use pub",
            headers[0].declaration.span,
        ));
    }
    let mut catalogue = crate::constructors::Catalogue::default();
    catalogue.declarations = headers.iter().map(|h| h.declaration.clone()).collect();
    let names = headers
        .iter()
        .enumerate()
        .map(|(i, h)| (h.declaration.name.clone(), i))
        .collect::<std::collections::BTreeMap<_, _>>();
    let indexed = headers
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, h)| (h, i))
        .collect::<Vec<_>>();
    parse_module_constructor_fields(tokens, limits, &indexed, &names, &mut catalogue, profile)?;
    catalogue.shared_source = profile.is_shared() || profile.is_cpu();
    catalogue.cpu_source = profile.is_cpu();
    let mut table = if profile.is_shared() || profile.is_cpu() {
        let mut table = crate::type_context::RawTypeTable::legacy();
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedText);
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedBytes);
        table
    } else {
        octet_source_table(tokens, profile)
    };
    catalogue.seed_zero_arity(&mut table, limits)?;
    let (parsed_declarations, controls, control_expressions) =
        parse_module_declarations_with_controls(
            tokens,
            limits,
            &names,
            &mut catalogue,
            &mut table,
            &headers,
            profile,
        )?;
    if let Some(d) = parsed_declarations.iter().find(|d| d.public) {
        return Err(Diagnostic::new("DT001", "pub requires a module", d.span));
    }
    if let Some(f) = catalogue
        .declarations
        .iter()
        .flat_map(|d| &d.fields)
        .find(|f| f.public)
    {
        return Err(Diagnostic::new(
            "DT001",
            "pub fields require a module",
            f.span,
        ));
    }
    let declarations = parsed_declarations
        .into_iter()
        .map(|d| d.declaration)
        .collect();
    let type_origins = headers
        .iter()
        .enumerate()
        .filter(|(_, h)| h.declaration.binders.is_empty())
        .map(|(ctor, h)| TypeDeclarationOrigin {
            name: h.declaration.name.clone(),
            ty: catalogue
                .instances
                .iter()
                .find(|i| i.constructor == ctor && i.arguments.is_empty())
                .unwrap()
                .ty,
            span: h.declaration.span,
        })
        .collect();
    catalogue.validate_instances(&table, limits)?;
    Ok(SourceProgram {
        controls,
        control_expressions,
        constructors: catalogue,
        profile,
        types: table,
        type_origins,
        declarations,
    })
}

/// Builtin owning families are seeded only for source that actually uses them.
pub(crate) fn uses_octets(tokens: &[Token], profile: crate::check::LanguageProfile) -> bool {
    tokens.iter().any(|t| match &t.kind {
        TokenKind::Octets(_) => true,
        TokenKind::Atom(name) => {
            name == "Text"
                || name == "Bytes"
                || crate::octets::Operation::parse(name).is_some()
                || ((profile.is_text_views() || profile.is_cpu())
                    && matches!(name.as_str(), "text.slice.with" | "bytes.slice.with"))
        }
        _ => false,
    })
}
fn octet_source_table(
    tokens: &[Token],
    profile: crate::check::LanguageProfile,
) -> crate::type_context::RawTypeTable {
    let mut table = crate::type_context::RawTypeTable::legacy();
    if (profile.is_text_bytes() || profile.is_cpu()) && uses_octets(tokens, profile) {
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedText);
        table
            .types
            .push(crate::type_context::TypeDefinition::OwnedBytes);
    }
    table
}
