//! P001-T01 production-to-fixture grammar coverage gate (library half).
//!
//! `docs/spec/grammar.md` is the only source of the production list: its
//! `ebnf` fences are parsed here, never copied. `tests/fixtures/grammar/
//! coverage-v1.json` supplies accept/reject fixtures per production and per
//! top-level alternative plus one fixture set per row of the document's
//! "Excluded and profile-gated constructs" table. `evaluate` fails on any
//! production, alternative or boundary row without coverage and then executes
//! every fixture through the real lexer, parser and (boundaries only) compiler,
//! asserting exact diagnostic codes. Expected results come from the grammar text
//! and the fixture file, never from querying the compiler.
#![allow(dead_code)]

use khan::{Limits, check::LanguageProfile};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub const GRAMMAR: &str = "docs/spec/grammar.md";
pub const FIXTURES: &str = "tests/fixtures/grammar/coverage-v1.json";
pub const SCHEMA: &str = "grammar-coverage-v1";
pub const BOUNDARY_HEADING: &str = "## Excluded and profile-gated constructs";
/// Applicable open RFC rows (KHAN_PLANS_V2 section 7) named by C-GRAMMAR.
pub const RFC_ROWS: [&str; 6] = [
    "Exact surface grammar",
    "Data types and layout",
    "Text and bytes",
    "Error model",
    "Modules, visibility, packages",
    "Generics and constraints",
];
const STATUSES: [&str; 3] = ["excluded", "profile-gated", "extension"];

#[derive(Debug, Clone, PartialEq)]
pub enum Factor {
    Terminal(String),
    Special(String),
    Reference(String),
    Optional(Vec<Factor>),
    Repeat(Vec<Factor>),
    Group(Vec<Factor>),
}

#[derive(Debug, Clone)]
pub struct Production {
    pub name: String,
    pub alternatives: Vec<Vec<Factor>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Str(String),
    Special(String),
    Eq,
    Comma,
    Bar,
    Semi,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    LParen,
    RParen,
}

fn tokenize(text: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '(' && chars.get(i + 1) == Some(&'*') {
            let mut j = i + 2;
            while j + 1 < chars.len() && !(chars[j] == '*' && chars[j + 1] == ')') {
                j += 1;
            }
            if j + 1 >= chars.len() {
                return Err("unterminated (* comment".into());
            }
            i = j + 2;
        } else if c == '"' || c == '\'' || c == '?' {
            let close = if c == '?' { '?' } else { c };
            let Some(len) = chars[i + 1..].iter().position(|x| *x == close) else {
                return Err(format!("unterminated {c} literal"));
            };
            let body: String = chars[i + 1..i + 1 + len].iter().collect();
            tokens.push(if c == '?' {
                Tok::Special(body.trim().into())
            } else {
                Tok::Str(body)
            });
            i += len + 2;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Tok::Name(chars[start..i].iter().collect()));
        } else {
            tokens.push(match c {
                '=' => Tok::Eq,
                ',' => Tok::Comma,
                '|' => Tok::Bar,
                ';' => Tok::Semi,
                '[' => Tok::LBracket,
                ']' => Tok::RBracket,
                '{' => Tok::LBrace,
                '}' => Tok::RBrace,
                '(' => Tok::LParen,
                ')' => Tok::RParen,
                other => return Err(format!("unexpected character {other:?} in ebnf")),
            });
            i += 1;
        }
    }
    Ok(tokens)
}

struct Cursor<'a> {
    tokens: &'a [Tok],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at)
    }
    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn sequence(&mut self, nested_in: &str) -> Result<Vec<Factor>, String> {
        let mut out = vec![self.factor()?];
        while self.eat(&Tok::Comma) {
            out.push(self.factor()?);
        }
        if !nested_in.is_empty() && self.peek() == Some(&Tok::Bar) {
            return Err(format!(
                "alternation nested inside {nested_in}: hoist it into a named production"
            ));
        }
        Ok(out)
    }
    fn closed(&mut self, close: Tok, what: &str) -> Result<Vec<Factor>, String> {
        let body = self.sequence(what)?;
        if !self.eat(&close) {
            return Err(format!("unclosed {what}"));
        }
        Ok(body)
    }
    fn factor(&mut self) -> Result<Factor, String> {
        let tok = self.peek().cloned().ok_or("unexpected end of production")?;
        self.at += 1;
        Ok(match tok {
            Tok::Name(name) => Factor::Reference(name),
            Tok::Str(text) => Factor::Terminal(text),
            Tok::Special(text) => Factor::Special(text),
            Tok::LBracket => Factor::Optional(self.closed(Tok::RBracket, "[ ]")?),
            Tok::LBrace => Factor::Repeat(self.closed(Tok::RBrace, "{ }")?),
            Tok::LParen => Factor::Group(self.closed(Tok::RParen, "( )")?),
            other => return Err(format!("unexpected {other:?} in production body")),
        })
    }
}

/// Productions of every `ebnf` fence, in document order.
pub fn parse_productions(markdown: &str) -> Result<Vec<Production>, String> {
    let mut text = String::new();
    let mut inside = false;
    for line in markdown.lines() {
        if line.trim_end() == "```ebnf" {
            inside = true;
        } else if inside && line.trim_end() == "```" {
            inside = false;
        } else if inside {
            text.push_str(line);
            text.push('\n');
        }
    }
    let tokens = tokenize(&text)?;
    let mut cursor = Cursor {
        tokens: &tokens,
        at: 0,
    };
    let mut productions: Vec<Production> = Vec::new();
    while cursor.peek().is_some() {
        let Some(Tok::Name(name)) = cursor.peek().cloned() else {
            return Err(format!("expected a production name at token {}", cursor.at));
        };
        cursor.at += 1;
        if !cursor.eat(&Tok::Eq) {
            return Err(format!("production {name}: expected ="));
        }
        let mut alternatives = vec![cursor.sequence("")?];
        while cursor.eat(&Tok::Bar) {
            alternatives.push(cursor.sequence("")?);
        }
        if !cursor.eat(&Tok::Semi) {
            return Err(format!("production {name}: expected ;"));
        }
        if productions.iter().any(|p| p.name == name) {
            return Err(format!("production {name} defined twice"));
        }
        productions.push(Production { name, alternatives });
    }
    Ok(productions)
}

fn references(factors: &[Factor], out: &mut BTreeSet<String>) {
    for factor in factors {
        match factor {
            Factor::Reference(name) => {
                out.insert(name.clone());
            }
            Factor::Optional(inner) | Factor::Repeat(inner) | Factor::Group(inner) => {
                references(inner, out)
            }
            Factor::Terminal(_) | Factor::Special(_) => {}
        }
    }
}

/// Top-level terminals an input exercising this alternative must contain.
fn required_terminals(alternative: &[Factor]) -> Vec<&str> {
    alternative
        .iter()
        .filter_map(|f| match f {
            Factor::Terminal(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct BoundaryRow {
    pub id: String,
    pub status: String,
    pub rfc: String,
    pub decision: String,
    pub spec: String,
}

pub fn parse_boundary_table(markdown: &str) -> Result<Vec<BoundaryRow>, String> {
    let Some(start) = markdown.find(BOUNDARY_HEADING) else {
        return Err(format!("missing section {BOUNDARY_HEADING:?}"));
    };
    let section = &markdown[start + BOUNDARY_HEADING.len()..];
    let section = section.split("\n## ").next().unwrap();
    let mut rows = Vec::new();
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        let cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() != 6 {
            return Err(format!("boundary row needs 6 cells: {line}"));
        }
        rows.push(BoundaryRow {
            id: cells[0].trim_matches('`').into(),
            status: cells[2].trim_matches('`').into(),
            rfc: cells[3].into(),
            decision: cells[4].trim_matches('`').into(),
            spec: cells[5].into(),
        });
    }
    Ok(rows)
}

fn markdown_link_target(cell: &str) -> Option<&str> {
    let open = cell.find("](")?;
    let rest = &cell[open + 2..];
    Some(&rest[..rest.find(')')?])
}

/// Counts reported by a successful gate run.
#[derive(Debug, Default, Clone)]
pub struct Coverage {
    pub productions: usize,
    pub alternatives: usize,
    pub accept: usize,
    pub reject: usize,
    pub reject_with_exact_code: usize,
    pub per_production: BTreeMap<String, (usize, usize, usize)>,
    pub boundary_rows: usize,
    pub boundary_fixtures: usize,
    pub boundary_rejections: usize,
    pub excluded: Vec<String>,
    pub profile_gated: Vec<String>,
    pub extensions: Vec<String>,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// Structural coverage: no compiler is consulted.
pub fn check_structure(
    root: &Path,
    grammar: &str,
    fixtures: &Value,
) -> Result<Coverage, Vec<String>> {
    let mut errors = Vec::new();
    let productions = match parse_productions(grammar) {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => return Err(vec!["grammar has no ebnf productions".into()]),
        Err(e) => return Err(vec![format!("grammar.md ebnf: {e}")]),
    };
    let by_name: BTreeMap<&str, &Production> =
        productions.iter().map(|p| (p.name.as_str(), p)).collect();
    if !by_name.contains_key("program") {
        errors.push("grammar defines no start production `program`".into());
    }
    for production in &productions {
        let mut used = BTreeSet::new();
        for alternative in &production.alternatives {
            references(alternative, &mut used);
        }
        for name in used {
            if !by_name.contains_key(name.as_str()) {
                errors.push(format!(
                    "production {} references undefined production {name}",
                    production.name
                ));
            }
        }
    }
    if text(fixtures, "schema") != Some(SCHEMA) {
        errors.push(format!("fixture schema must be {SCHEMA}"));
    }
    let mut ids = BTreeSet::new();
    let mut sources = BTreeSet::new();
    // production -> (accept, reject, accepted alternatives)
    let mut accepted: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut coverage = Coverage::default();
    for fixture in fixtures["fixtures"].as_array().map_or(&[][..], |a| &a[..]) {
        let id = text(fixture, "id").unwrap_or("<missing id>");
        if !ids.insert(id.to_owned()) {
            errors.push(format!("duplicate fixture id {id}"));
        }
        let Some(name) = text(fixture, "production") else {
            errors.push(format!("{id}: missing production"));
            continue;
        };
        let Some(production) = by_name.get(name) else {
            errors.push(format!(
                "{id}: production {name} is not defined in grammar.md"
            ));
            continue;
        };
        let Some(source) = text(fixture, "source") else {
            errors.push(format!("{id}: missing source"));
            continue;
        };
        if !sources.insert((name.to_owned(), source.to_owned())) {
            errors.push(format!("{id}: duplicate source for production {name}"));
        }
        let entry = counts.entry(name.to_owned()).or_default();
        match text(fixture, "polarity") {
            Some("accept") => {
                entry.0 += 1;
                coverage.accept += 1;
                let alts: Vec<usize> = match fixture.get("alts") {
                    Some(list) => list
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_u64)
                                .map(|n| n as usize)
                                .collect()
                        })
                        .unwrap_or_default(),
                    None if production.alternatives.len() == 1 => vec![1],
                    None => {
                        errors.push(format!(
                            "{id}: production {name} has {} alternatives; accept fixture must list `alts`",
                            production.alternatives.len()
                        ));
                        vec![]
                    }
                };
                for alt in alts {
                    let Some(alternative) = production.alternatives.get(alt.wrapping_sub(1)) else {
                        errors.push(format!("{id}: {name} has no alternative {alt}"));
                        continue;
                    };
                    for terminal in required_terminals(alternative) {
                        if !source.contains(terminal) {
                            errors.push(format!(
                                "{id}: claims {name} alternative {alt} but source lacks terminal {terminal:?}"
                            ));
                        }
                    }
                    accepted.entry(name).or_default().insert(alt);
                }
                if text(fixture, "stage").is_some() || text(fixture, "code").is_some() {
                    errors.push(format!("{id}: accept fixture must not carry stage/code"));
                }
            }
            Some("reject") => {
                entry.1 += 1;
                coverage.reject += 1;
                match (text(fixture, "stage"), text(fixture, "code")) {
                    (Some("lex" | "parse"), Some(code)) if !code.is_empty() => {
                        coverage.reject_with_exact_code += 1
                    }
                    _ => errors.push(format!(
                        "{id}: reject fixture needs stage lex|parse and an exact diagnostic code"
                    )),
                }
            }
            other => errors.push(format!(
                "{id}: polarity must be accept|reject, found {other:?}"
            )),
        }
    }
    for production in &productions {
        let (accept, reject) = counts.get(&production.name).copied().unwrap_or_default();
        let alts = accepted.get(production.name.as_str());
        let covered = alts.map_or(0, BTreeSet::len);
        coverage.productions += 1;
        coverage.alternatives += production.alternatives.len();
        coverage
            .per_production
            .insert(production.name.clone(), (accept, reject, covered));
        if accept == 0 {
            errors.push(format!(
                "production {} has no positive fixture",
                production.name
            ));
        }
        if reject == 0 {
            errors.push(format!(
                "production {} has no negative fixture",
                production.name
            ));
        }
        for alt in 1..=production.alternatives.len() {
            if !alts.is_some_and(|a| a.contains(&alt)) {
                errors.push(format!(
                    "production {} alternative {alt} has no positive fixture",
                    production.name
                ));
            }
        }
    }
    check_boundaries(root, grammar, fixtures, &mut coverage, &mut errors);
    if errors.is_empty() {
        Ok(coverage)
    } else {
        Err(errors)
    }
}

fn check_boundaries(
    root: &Path,
    grammar: &str,
    fixtures: &Value,
    coverage: &mut Coverage,
    errors: &mut Vec<String>,
) {
    let rows = match parse_boundary_table(grammar) {
        Ok(rows) if !rows.is_empty() => rows,
        Ok(_) => {
            errors.push("boundary table has no rows".into());
            return;
        }
        Err(e) => {
            errors.push(e);
            return;
        }
    };
    let mut by_row: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for row in &rows {
        if !ids.insert(row.id.as_str()) {
            errors.push(format!("boundary row {} defined twice", row.id));
        }
        if !STATUSES.contains(&row.status.as_str()) {
            errors.push(format!("{}: status must be one of {STATUSES:?}", row.id));
        }
        if row.decision != "open" {
            errors.push(format!(
                "{}: decision must be `open` (no RFC row is decided by this document)",
                row.id
            ));
        }
        if !RFC_ROWS.contains(&row.rfc.as_str()) && row.rfc != "none" {
            errors.push(format!(
                "{}: RFC row {:?} is not a C-GRAMMAR row",
                row.id, row.rfc
            ));
        }
        match row.status.as_str() {
            "profile-gated" | "extension" => match markdown_link_target(&row.spec) {
                Some(target) if root.join("docs/spec").join(target).is_file() => {}
                other => errors.push(format!(
                    "{}: {} row needs a link to an existing spec, found {other:?}",
                    row.id, row.status
                )),
            },
            _ => {}
        }
        match row.status.as_str() {
            "excluded" => coverage.excluded.push(row.id.clone()),
            "profile-gated" => coverage.profile_gated.push(row.id.clone()),
            "extension" => coverage.extensions.push(row.id.clone()),
            _ => {}
        }
        by_row.insert(row.id.as_str(), (0, 0));
    }
    coverage.boundary_rows = rows.len();
    let mut fixture_ids = BTreeSet::new();
    for fixture in fixtures["boundaries"]
        .as_array()
        .map_or(&[][..], |a| &a[..])
    {
        let id = text(fixture, "id").unwrap_or("<missing id>");
        if !fixture_ids.insert(id.to_owned()) {
            errors.push(format!("duplicate boundary fixture id {id}"));
        }
        let Some(row) = text(fixture, "row") else {
            errors.push(format!("{id}: missing row"));
            continue;
        };
        let Some(entry) = by_row.get_mut(row) else {
            errors.push(format!("{id}: row {row} is not in the boundary table"));
            continue;
        };
        if profile_of(text(fixture, "profile").unwrap_or("")).is_none() {
            errors.push(format!("{id}: unknown profile"));
        }
        if !matches!(text(fixture, "api"), None | Some("compile" | "package")) {
            errors.push(format!("{id}: api must be compile|package"));
        }
        coverage.boundary_fixtures += 1;
        match text(fixture, "polarity") {
            Some("accept") => entry.0 += 1,
            Some("reject") => {
                entry.1 += 1;
                coverage.boundary_rejections += 1;
                if text(fixture, "code").is_none_or(str::is_empty) {
                    errors.push(format!("{id}: reject boundary fixture needs an exact code"));
                }
            }
            other => errors.push(format!(
                "{id}: polarity must be accept|reject, found {other:?}"
            )),
        }
    }
    for row in &rows {
        let (accept, reject) = by_row[row.id.as_str()];
        match row.status.as_str() {
            // Excluded constructs are rejected in every profile of this document.
            "excluded" if reject == 0 => errors.push(format!(
                "{}: excluded construct needs a rejection fixture",
                row.id
            )),
            // Profile-gated: rejected by the legacy profile, admitted by the named one.
            "profile-gated" if accept == 0 || reject == 0 => errors.push(format!(
                "{}: profile-gated construct needs a legacy rejection and an admitting-profile fixture",
                row.id
            )),
            // Extension: accepted by the legacy parser under the separate spec, with a limit.
            "extension" if accept == 0 || reject == 0 => errors.push(format!(
                "{}: extension needs an accepted and a rejected fixture",
                row.id
            )),
            _ => {}
        }
    }
}

pub fn profile_of(name: &str) -> Option<LanguageProfile> {
    use LanguageProfile::*;
    [
        Legacy,
        RowEffectsExperiment0,
        AnnotatedGenericsExperiment0,
        DataTypesExperiment0,
        TextBytesExperiment0,
        ActiveVariantsExperiment0,
        TextVariantsExperiment0,
        TextViewsExperiment0,
        TextViewsVariantsExperiment0,
        ReturnedLoansExperiment0,
        SharedOwnershipExperiment0,
        CpuConcurrencyExperiment0,
    ]
    .into_iter()
    .find(|profile| profile.name() == name)
}

/// Outcome of the real lexer and parser over one grammar fixture.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    Rejected { stage: &'static str, code: String },
}

pub fn lex_and_parse(source: &str) -> Outcome {
    let limits = Limits::default();
    let tokens = match khan::lexer::lex(source, &limits) {
        Ok(tokens) => tokens,
        Err(e) => return reject("lex", source, e),
    };
    match khan::parser::parse_with_profile(&tokens, &limits, LanguageProfile::Legacy) {
        Ok(_) => Outcome::Accepted,
        Err(e) => reject("parse", source, e),
    }
}

fn reject(stage: &'static str, source: &str, e: khan::Diagnostic) -> Outcome {
    assert!(
        e.span.start <= e.span.end
            && e.span.end <= source.len()
            && source.is_char_boundary(e.span.start)
            && source.is_char_boundary(e.span.end),
        "invalid diagnostic span {:?} for {source:?}",
        e.span
    );
    Outcome::Rejected {
        stage,
        code: e.code.into(),
    }
}

/// Execute every fixture. Returns one message per disagreement.
pub fn execute(fixtures: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    for fixture in fixtures["fixtures"].as_array().map_or(&[][..], |a| &a[..]) {
        let (id, source) = (
            text(fixture, "id").unwrap(),
            text(fixture, "source").unwrap(),
        );
        let actual = lex_and_parse(source);
        let expected = match text(fixture, "polarity") {
            Some("accept") => Outcome::Accepted,
            _ => Outcome::Rejected {
                stage: match text(fixture, "stage") {
                    Some("lex") => "lex",
                    _ => "parse",
                },
                code: text(fixture, "code").unwrap().into(),
            },
        };
        if actual != expected {
            errors.push(format!(
                "{id} ({}): expected {expected:?}, got {actual:?}\n  source: {source:?}",
                text(fixture, "production").unwrap()
            ));
        }
    }
    for fixture in fixtures["boundaries"]
        .as_array()
        .map_or(&[][..], |a| &a[..])
    {
        let (id, source) = (
            text(fixture, "id").unwrap(),
            text(fixture, "source").unwrap(),
        );
        let profile = profile_of(text(fixture, "profile").unwrap()).unwrap();
        let actual = match text(fixture, "api") {
            Some("package") => compile_single_module(source, profile),
            _ => khan::compile_with_profile(source, &Limits::default(), profile).map(drop),
        };
        match (text(fixture, "polarity"), actual) {
            (Some("accept"), Ok(())) => {}
            (Some("accept"), Err(e)) => errors.push(format!(
                "{id}: expected acceptance under {}, got {}: {}\n  source: {source:?}",
                profile.name(),
                e.code,
                e.message.lines().next().unwrap_or("")
            )),
            (Some("reject"), Ok(())) => errors.push(format!(
                "{id}: expected rejection under {}, compiled\n  source: {source:?}",
                profile.name()
            )),
            (Some("reject"), Err(e)) => {
                let code = text(fixture, "code").unwrap();
                if e.code != code {
                    errors.push(format!(
                        "{id}: expected {code}, got {} under {}\n  source: {source:?}",
                        e.code,
                        profile.name()
                    ));
                }
            }
            _ => unreachable!("structure check validated polarity"),
        }
    }
    errors
}

/// A one-source package: the module header and `use` routes are admitted only
/// through this API, never by `compile_with_profile` on a bare source.
fn compile_single_module(source: &str, profile: LanguageProfile) -> Result<(), khan::Diagnostic> {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let unit = ModuleSource {
        id: "app".into(),
        name: "app".into(),
        text: source.into(),
        imports: BTreeMap::new(),
    };
    let limits = ModuleLimits {
        language_profile: profile,
        ..ModuleLimits::default()
    };
    compile_package("app", &[unit], &limits)
        .map(drop)
        .map_err(|e| e.diagnostic)
}

pub fn load(root: &Path) -> (String, Value) {
    let grammar = fs::read_to_string(root.join(GRAMMAR)).expect("grammar.md");
    let fixtures =
        serde_json::from_str(&fs::read_to_string(root.join(FIXTURES)).expect("fixtures"))
            .expect("fixture JSON");
    (grammar, fixtures)
}

/// Full gate: structure, then execution. Err carries every disagreement.
pub fn evaluate(root: &Path) -> Result<Coverage, Vec<String>> {
    let (grammar, fixtures) = load(root);
    let coverage = check_structure(root, &grammar, &fixtures)?;
    let errors = execute(&fixtures);
    if errors.is_empty() {
        Ok(coverage)
    } else {
        Err(errors)
    }
}

pub fn report(coverage: &Coverage) -> Value {
    let rejected = coverage.reject + coverage.boundary_rejections;
    let total = coverage.accept + coverage.reject + coverage.boundary_fixtures;
    json!({
        "schema": "grammar-coverage-report-v1",
        "grammar": GRAMMAR,
        "fixtures": FIXTURES,
        "productions": coverage.productions,
        "top_level_alternatives": coverage.alternatives,
        "grammar_fixtures": {
            "accept": coverage.accept,
            "reject": coverage.reject,
            "reject_with_exact_code": coverage.reject_with_exact_code,
        },
        "per_production": coverage.per_production.iter().map(|(name, (accept, reject, alts))| {
            (name.clone(), json!({"accept": accept, "reject": reject, "alternatives_covered": alts}))
        }).collect::<serde_json::Map<_, _>>(),
        "boundary_rows": coverage.boundary_rows,
        "boundary_fixtures": coverage.boundary_fixtures,
        "excluded": coverage.excluded,
        "profile_gated": coverage.profile_gated,
        "extensions": coverage.extensions,
        "rejection_fixtures": rejected,
        "fixtures_total": total,
        "limitations": "Parse-level production coverage of the scalar-experiment-0 grammar plus compiler-level boundary probes. Not a proof of parser/grammar equivalence, not language qualification; undecided RFC choices are listed as excluded/profile-gated, never as accepted grammar."
    })
}
