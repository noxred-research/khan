//! Local developer tools. No network/package registry or publication capability.
use crate::{
    check::LanguageProfile,
    compile, compile_with_profile,
    eval::{RunLimits, execute},
    lexer::{TokenKind, lex},
    source::{Diagnostic, Limits, Span},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path},
};

fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}

/// Format only statically valid source; retain lexer lexemes and every comment.
pub fn format_source(source: &str) -> Result<String, Diagnostic> {
    format_source_with_profile(source, &Limits::default(), LanguageProfile::Legacy)
}

/// Format standalone source under an explicit supported editor/compiler profile.
pub fn format_source_with_profile(
    source: &str,
    limits: &Limits,
    profile: LanguageProfile,
) -> Result<String, Diagnostic> {
    format_source_bounded(source, limits, profile, limits.max_source_bytes)
}

pub(crate) fn format_source_bounded(
    source: &str,
    limits: &Limits,
    profile: LanguageProfile,
    max_output_bytes: usize,
) -> Result<String, Diagnostic> {
    if !matches!(
        profile,
        LanguageProfile::Legacy
            | LanguageProfile::RowEffectsExperiment0
            | LanguageProfile::AnnotatedGenericsExperiment0
    ) {
        return Err(error("T004", "formatter language profile is unsupported"));
    }
    compile_with_profile(source, limits, profile)?;
    let tokens = lex(source, limits)?;
    let maximum = max_output_bytes.min(limits.max_source_bytes);
    let mut out = String::new();
    let mut indent = 0usize;
    let mut cursor = 0usize;
    for token in &tokens {
        comments(&source[cursor..token.span.start], &mut out, indent, maximum)?;
        match token.kind {
            TokenKind::LBrace => {
                word(
                    &mut out,
                    &source[token.span.start..token.span.end],
                    indent,
                    maximum,
                )?;
                newline(&mut out, maximum)?;
                indent += 1;
            }
            TokenKind::RBrace => {
                newline(&mut out, maximum)?;
                indent = indent.saturating_sub(1);
                word(
                    &mut out,
                    &source[token.span.start..token.span.end],
                    indent,
                    maximum,
                )?;
                newline(&mut out, maximum)?;
            }
            _ => word(
                &mut out,
                &source[token.span.start..token.span.end],
                indent,
                maximum,
            )?,
        }
        cursor = token.span.end;
    }
    comments(&source[cursor..], &mut out, indent, maximum)?;
    newline(&mut out, maximum)?;
    let after = lex(&out, limits)?;
    if !tokens
        .iter()
        .map(|t| &t.kind)
        .eq(after.iter().map(|t| &t.kind))
    {
        return Err(error("T002", "formatter changed the lexer token stream"));
    }
    compile_with_profile(&out, limits, profile)?;
    Ok(out)
}
fn output_budget() -> Diagnostic {
    error("T001", "formatted source exceeds the source byte budget")
}
fn word(out: &mut String, value: &str, indent: usize, maximum: usize) -> Result<(), Diagnostic> {
    let prefix = if out.is_empty() || out.ends_with('\n') {
        indent.saturating_mul(4)
    } else {
        1
    };
    if prefix.saturating_add(value.len()) > maximum.saturating_sub(out.len()) {
        return Err(output_budget());
    }
    if out.is_empty() || out.ends_with('\n') {
        for _ in 0..indent {
            out.push_str("    ");
        }
    } else {
        out.push(' ');
    }
    out.push_str(value);
    Ok(())
}
fn newline(out: &mut String, maximum: usize) -> Result<(), Diagnostic> {
    if !out.is_empty() && !out.ends_with('\n') {
        if out.len() >= maximum {
            return Err(output_budget());
        }
        out.push('\n');
    }
    Ok(())
}
fn comments(gap: &str, out: &mut String, indent: usize, maximum: usize) -> Result<(), Diagnostic> {
    // The actual lexer already established this gap contains whitespace/comments.
    for line in gap.split_inclusive('\n') {
        if let Some(at) = line.find('#') {
            let text = line[at..].trim_end_matches(['\n', '\r']);
            word(out, text, indent, maximum)?;
            newline(out, maximum)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub publish: bool,
}
fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}
fn quoted(value: &str) -> Result<String, Diagnostic> {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| error("T010", "manifest value must be a quoted string"))?;
    if inner.contains(['"', '\\', '\n', '\r'])
        || !inner.is_ascii()
        || inner.bytes().any(|b| b.is_ascii_control())
    {
        return Err(error(
            "T010",
            "escaped/non-ASCII manifest strings are outside this version",
        ));
    }
    Ok(inner.into())
}
/// Parse a deliberately closed TOML-compatible subset, not arbitrary TOML.
pub fn validate_manifest(text: &str) -> Result<PackageManifest, Diagnostic> {
    if text.len() > 16_384 {
        return Err(error("T010", "manifest byte limit exceeded"));
    }
    let mut fields = BTreeMap::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| error("T010", "expected manifest key = value"))?;
        let key = key.trim();
        if !["schema_version", "name", "version", "entry", "publish"].contains(&key)
            || fields.insert(key, value.trim()).is_some()
        {
            return Err(error("T010", "unknown or duplicate manifest field"));
        }
    }
    if fields.len() != 5
        || fields.get("schema_version") != Some(&"1")
        || fields.get("publish") != Some(&"false")
    {
        return Err(error(
            "T010",
            "manifest requires schema_version = 1 and publish = false plus name/version/entry",
        ));
    }
    let name = quoted(fields["name"])?;
    if !valid_name(&name) {
        return Err(error("T010", "invalid private package name"));
    }
    let version = quoted(fields["version"])?;
    let parts: Vec<_> = version.split('.').collect();
    if parts.len() != 3
        || parts.iter().any(|p| {
            p.is_empty()
                || p.len() > 1 && p.starts_with('0')
                || !p.bytes().all(|b| b.is_ascii_digit())
                || p.parse::<u32>().is_err()
        })
    {
        return Err(error(
            "T010",
            "version requires three nonnegative decimal components",
        ));
    }
    let entry = quoted(fields["entry"])?;
    if entry.contains(['\\', ':'])
        || entry
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        || !Path::new(&entry)
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
        || !entry.ends_with(".kh")
    {
        return Err(error("T010", "entry must be a confined relative .kh path"));
    }
    Ok(PackageManifest {
        name,
        version,
        entry,
        publish: false,
    })
}

/// Create a private source package in a new directory; never replace a path.
pub fn create_project(path: &Path, name: &str) -> Result<(), Diagnostic> {
    if !valid_name(name) {
        return Err(error("T010", "invalid private package name"));
    }
    let manifest = format!(
        "schema_version = 1\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/main.kh\"\npublish = false\n"
    );
    validate_manifest(&manifest)?;
    let source = "# Private local Khan package.\nfn main() {\n    42 println\n}\n";
    compile(source)?;
    fs::create_dir(path).map_err(|e| error("T011", format!("cannot create new project: {e}")))?;
    let result = (|| -> std::io::Result<()> {
        fs::create_dir(path.join("src"))?;
        fs::write(path.join("Khan.toml"), manifest)?;
        fs::write(path.join("src/main.kh"), source)?;
        fs::write(path.join(".gitignore"), "target/\n.local/\n")?;
        Ok(())
    })();
    if let Err(e) = result {
        let cleanup = fs::remove_dir_all(path);
        return Err(error(
            "T011",
            format!("project creation failed: {e}; cleanup: {cleanup:?}"),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct SourceTest {
    pub name: String,
    pub source: String,
    pub expected_output: String,
}
#[derive(Clone, Debug)]
pub struct SourceTestResult {
    pub name: String,
    pub passed: bool,
    pub diagnostic: Option<Diagnostic>,
    pub steps: Option<usize>,
    pub actual_output: Option<String>,
}
fn run_source(
    source: &str,
    profile: LanguageProfile,
    limits: &RunLimits,
) -> Result<crate::eval::RunResult, Diagnostic> {
    let program = if profile == LanguageProfile::Legacy {
        compile(source)?
    } else {
        compile_with_profile(source, &Limits::default(), profile)?
    };
    execute(&program, "main", vec![], limits)
}
fn compare_output(
    name: &str,
    result: Result<crate::eval::RunResult, Diagnostic>,
    expected_output: &str,
) -> SourceTestResult {
    match result {
        Ok(run) => {
            let passed = run.output == expected_output;
            SourceTestResult {
                name: name.into(),
                passed,
                diagnostic: (!passed).then(|| {
                    error(
                        "T100",
                        "actual output differs from the independent expected output",
                    )
                }),
                steps: Some(run.steps),
                actual_output: Some(run.output),
            }
        }
        Err(diagnostic) => SourceTestResult {
            name: name.into(),
            passed: false,
            diagnostic: Some(diagnostic),
            steps: None,
            actual_output: None,
        },
    }
}
/// Execute actual compiler/reference paths; mismatched output is a test failure.
pub fn run_test_sources(cases: &[SourceTest], limits: &RunLimits) -> Vec<SourceTestResult> {
    cases
        .iter()
        .map(|case| {
            compare_output(
                &case.name,
                run_source(&case.source, LanguageProfile::Legacy, limits),
                &case.expected_output,
            )
        })
        .collect()
}

const PROFILES: [LanguageProfile; 12] = [
    LanguageProfile::Legacy,
    LanguageProfile::RowEffectsExperiment0,
    LanguageProfile::AnnotatedGenericsExperiment0,
    LanguageProfile::DataTypesExperiment0,
    LanguageProfile::TextBytesExperiment0,
    LanguageProfile::ActiveVariantsExperiment0,
    LanguageProfile::TextVariantsExperiment0,
    LanguageProfile::TextViewsExperiment0,
    LanguageProfile::TextViewsVariantsExperiment0,
    LanguageProfile::ReturnedLoansExperiment0,
    LanguageProfile::SharedOwnershipExperiment0,
    LanguageProfile::CpuConcurrencyExperiment0,
];
/// The language profile whose `LanguageProfile::name` is exactly `name`.
pub fn profile_from_name(name: &str) -> Option<LanguageProfile> {
    PROFILES.into_iter().find(|profile| profile.name() == name)
}

/// What a documentation example declares about itself. There is no undeclared skipping:
/// an example is executed with an output comparison, only compiled, or explicitly not executed
/// for a stated reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocExpectation {
    /// Run `main` and compare stdout with the immediately following `output` fence.
    Output(String),
    /// Compile under the profile (fragments without `main`, declaration-only examples).
    Check,
    /// Reported as not executed, with the declared reason.
    NotExecuted(String),
}
#[derive(Clone, Debug)]
pub struct DocExample {
    pub name: String,
    /// One-based line of the opening Khan fence.
    pub line: usize,
    pub profile: LanguageProfile,
    pub source: String,
    pub expectation: DocExpectation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocStatus {
    Passed,
    Failed,
    NotExecuted(String),
}
#[derive(Clone, Debug)]
pub struct DocExampleResult {
    pub name: String,
    pub line: usize,
    pub profile: LanguageProfile,
    /// `run`, `check` or `not-executed`.
    pub mode: &'static str,
    pub status: DocStatus,
    pub diagnostic: Option<Diagnostic>,
    pub steps: Option<usize>,
    pub actual_output: Option<String>,
}

const MAX_DOC_BYTES: usize = 4_194_304;
const MAX_DOC_EXAMPLES: usize = 128;
const MAX_REASON_BYTES: usize = 200;

struct FenceAttributes {
    mode: &'static str,
    profile: LanguageProfile,
    reason: Option<String>,
}
/// `Some(info)` when the line opens a three-backtick `khan` fence; the info string is what follows.
fn khan_fence_info(line: &str) -> Option<&str> {
    let rest = fence_text(line).strip_prefix("```khan")?;
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then_some(rest.trim_start())
}
fn fence_attributes(info: &str) -> Result<FenceAttributes, Diagnostic> {
    let mut mode: Option<&'static str> = None;
    let mut profile = None;
    let mut reason = None;
    let mut rest = info;
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let key = &rest[..end];
        rest = &rest[end..];
        let value = if let Some(after) = rest.strip_prefix('=') {
            if let Some(quoted) = after.strip_prefix('"') {
                let close = quoted
                    .find('"')
                    .ok_or_else(|| error("T020", "unterminated Khan fence attribute string"))?;
                rest = &quoted[close + 1..];
                Some(&quoted[..close])
            } else {
                let stop = after.find(char::is_whitespace).unwrap_or(after.len());
                rest = &after[stop..];
                Some(&after[..stop])
            }
        } else {
            None
        };
        rest = rest.trim_start();
        match (key, value) {
            ("run" | "check" | "nonexec", None) => {
                let selected = match key {
                    "run" => "run",
                    "check" => "check",
                    _ => "not-executed",
                };
                if mode.replace(selected).is_some() {
                    return Err(error("T020", "Khan fence declares more than one mode"));
                }
            }
            ("profile", Some(name)) => {
                let selected = profile_from_name(name)
                    .ok_or_else(|| error("T020", "Khan fence names an unknown language profile"))?;
                if profile.replace(selected).is_some() {
                    return Err(error("T020", "Khan fence declares more than one profile"));
                }
            }
            ("reason", Some(text)) => {
                if reason.replace(text.to_string()).is_some() {
                    return Err(error("T020", "Khan fence declares more than one reason"));
                }
            }
            _ => return Err(error("T020", "unknown Khan fence attribute")),
        }
    }
    let mode = mode.unwrap_or("run");
    match (mode, &reason) {
        ("not-executed", None) => {
            return Err(error(
                "T020",
                "a nonexec Khan example requires reason=\"...\"",
            ));
        }
        ("not-executed", Some(text)) => {
            if text.trim().is_empty()
                || text.len() > MAX_REASON_BYTES
                || text.chars().any(char::is_control)
            {
                return Err(error(
                    "T020",
                    "nonexec reason must be 1..=200 bytes of printable text",
                ));
            }
            if profile.is_some() {
                return Err(error("T020", "a nonexec Khan example takes no profile"));
            }
        }
        (_, Some(_)) => {
            return Err(error(
                "T020",
                "reason is only valid on a nonexec Khan example",
            ));
        }
        _ => {}
    }
    Ok(FenceAttributes {
        mode,
        profile: profile.unwrap_or(LanguageProfile::Legacy),
        reason,
    })
}

/// Extract every Khan fence with its declared handling. Fences nested in other fences are ignored.
///
/// A bare `khan` fence is a run example and requires an immediately following `output` fence.
/// Attributes after `khan` select `check` (compile only), `nonexec reason="..."` (explicitly not
/// executed) or `run` (explicit default), and `profile=<name>` picks the language profile.
/// `check` and `nonexec` examples must not be followed by an output fence. This does not approve prose.
pub fn extract_doc_examples(markdown: &str) -> Result<Vec<DocExample>, Diagnostic> {
    if markdown.len() > MAX_DOC_BYTES {
        return Err(error("T020", "documentation byte limit exceeded"));
    }
    let lines: Vec<_> = markdown.lines().collect();
    let mut at = 0usize;
    let mut examples = Vec::new();
    while at < lines.len() {
        let Some(info) = khan_fence_info(lines[at]) else {
            if let Some((marker, width)) = fence_marker(lines[at]) {
                at += 1;
                while at < lines.len() {
                    let text = fence_text(lines[at]);
                    if text.chars().all(|c| c == marker) && text.len() >= width {
                        break;
                    }
                    at += 1;
                }
                if at == lines.len() {
                    return Err(error("T020", "unclosed documentation fence"));
                }
            }
            at += 1;
            continue;
        };
        if examples.len() >= MAX_DOC_EXAMPLES {
            return Err(error("T020", "documentation example limit exceeded"));
        }
        let attributes = fence_attributes(info)?;
        let line = at + 1;
        at += 1;
        let mut source = String::new();
        while at < lines.len() && fence_text(lines[at]) != "```" {
            source.push_str(lines[at]);
            source.push('\n');
            at += 1;
        }
        if at == lines.len() {
            return Err(error("T020", "unclosed Khan example fence"));
        }
        at += 1;
        let mut next = at;
        while next < lines.len() && lines[next].trim().is_empty() {
            next += 1;
        }
        let output_follows = next < lines.len() && fence_text(lines[next]) == "```output";
        let expectation = match attributes.mode {
            "run" => {
                if !output_follows {
                    return Err(error(
                        "T020",
                        "Khan example requires an immediately following output fence",
                    ));
                }
                at = next + 1;
                let mut expected_output = String::new();
                while at < lines.len() && fence_text(lines[at]) != "```" {
                    expected_output.push_str(lines[at]);
                    expected_output.push('\n');
                    at += 1;
                }
                if at == lines.len() {
                    return Err(error("T020", "unclosed expected-output fence"));
                }
                at += 1;
                DocExpectation::Output(expected_output)
            }
            mode => {
                if output_follows {
                    return Err(error(
                        "T020",
                        "only a run Khan example may be followed by an output fence",
                    ));
                }
                match attributes.reason {
                    Some(reason) if mode == "not-executed" => DocExpectation::NotExecuted(reason),
                    _ => DocExpectation::Check,
                }
            }
        };
        examples.push(DocExample {
            name: format!("doc-example-{}", examples.len() + 1),
            line,
            profile: attributes.profile,
            source,
            expectation,
        });
    }
    Ok(examples)
}

/// Execute or compile each example as declared; nothing is skipped without a stated reason.
pub fn run_doc_examples(examples: &[DocExample], limits: &RunLimits) -> Vec<DocExampleResult> {
    examples
        .iter()
        .map(|example| {
            let result = |mode, status, diagnostic, steps, actual_output| DocExampleResult {
                name: example.name.clone(),
                line: example.line,
                profile: example.profile,
                mode,
                status,
                diagnostic,
                steps,
                actual_output,
            };
            match &example.expectation {
                DocExpectation::NotExecuted(reason) => result(
                    "not-executed",
                    DocStatus::NotExecuted(reason.clone()),
                    None,
                    None,
                    None,
                ),
                DocExpectation::Check => {
                    let compiled = if example.profile == LanguageProfile::Legacy {
                        compile(&example.source)
                    } else {
                        compile_with_profile(&example.source, &Limits::default(), example.profile)
                    };
                    match compiled {
                        Ok(_) => result("check", DocStatus::Passed, None, None, None),
                        Err(diagnostic) => {
                            result("check", DocStatus::Failed, Some(diagnostic), None, None)
                        }
                    }
                }
                DocExpectation::Output(expected) => {
                    let outcome = compare_output(
                        &example.name,
                        run_source(&example.source, example.profile, limits),
                        expected,
                    );
                    let status = if outcome.passed {
                        DocStatus::Passed
                    } else {
                        DocStatus::Failed
                    };
                    result(
                        "run",
                        status,
                        outcome.diagnostic,
                        outcome.steps,
                        outcome.actual_output,
                    )
                }
            }
        })
        .collect()
}

/// Rendered outcome of `khan test <page.md> --doc`.
#[derive(Debug)]
pub struct DocReport {
    pub stdout: String,
    pub stderr: String,
    /// The process error message when any example failed.
    pub failure: Option<String>,
}
/// Run every declared example of one documentation page and render one line per example plus a
/// summary. A page declaring no Khan example at all fails with `T020`.
pub fn run_doc_page(markdown: &str, limits: &RunLimits) -> Result<DocReport, Diagnostic> {
    use std::fmt::Write;
    let examples = extract_doc_examples(markdown)?;
    if examples.is_empty() {
        return Err(error("T020", "no executable documentation examples found"));
    }
    let results = run_doc_examples(&examples, limits);
    let (mut stdout, mut stderr) = (String::new(), String::new());
    let (mut passed, mut checked, mut skipped, mut failed) = (0usize, 0usize, 0usize, 0usize);
    for result in &results {
        let at = format!(
            "{} line {} profile={}",
            result.name,
            result.line,
            result.profile.name()
        );
        match (&result.status, result.mode) {
            (DocStatus::Passed, "run") => {
                passed += 1;
                let _ = writeln!(stdout, "PASS {at} ({} steps)", result.steps.unwrap_or(0));
            }
            (DocStatus::Passed, _) => {
                checked += 1;
                let _ = writeln!(stdout, "CHECKED {at}");
            }
            (DocStatus::NotExecuted(reason), _) => {
                skipped += 1;
                let _ = writeln!(stdout, "NOT-EXECUTED {at}: {reason}");
            }
            (DocStatus::Failed, _) => {
                failed += 1;
                let _ = writeln!(
                    stderr,
                    "FAIL {at}: {}",
                    result
                        .diagnostic
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default()
                );
            }
        }
    }
    let _ = writeln!(
        stdout,
        "doc examples: declared={} run-passed={passed} check-passed={checked} not-executed={skipped} failed={failed}",
        results.len()
    );
    Ok(DocReport {
        stdout,
        stderr,
        failure: (failed != 0).then(|| format!("{failed}/{} doc examples failed", results.len())),
    })
}

fn fence_text(line: &str) -> &str {
    let spaces = line.len() - line.trim_start_matches(' ').len();
    if spaces <= 3 {
        line[spaces..].trim_end()
    } else {
        line
    }
}
fn fence_marker(line: &str) -> Option<(char, usize)> {
    let text = fence_text(line);
    let marker = text.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let width = text.chars().take_while(|c| *c == marker).count();
    (width >= 3).then_some((marker, width))
}
