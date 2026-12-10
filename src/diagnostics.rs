//! Bounded diagnostics for editor/CLI use. A report is never an executable
//! certificate and exposes no recovered AST or silently repaired program.
use crate::{Diagnostic, Limits, Span, check::LanguageProfile};

#[derive(Clone, Debug)]
pub struct RecoveryLimits {
    pub max_diagnostics: usize,
    pub max_work: usize,
    pub max_retained_bytes: usize,
}
impl Default for RecoveryLimits {
    fn default() -> Self {
        Self {
            max_diagnostics: 32,
            max_work: 4_000_000,
            max_retained_bytes: 65_536,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixIt {
    pub span: Span,
    pub replacement: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedDiagnostic {
    pub diagnostic: Diagnostic,
    pub fixits: Vec<FixIt>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticReport {
    pub diagnostics: Vec<ReportedDiagnostic>,
    pub truncated: bool,
    pub work: usize,
    pub semantic_checked: bool,
}
impl DiagnosticReport {
    pub fn has_errors(&self) -> bool {
        self.truncated || !self.diagnostics.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDiagnosticReport {
    pub source_id: String,
    pub report: DiagnosticReport,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageDiagnosticReport {
    pub diagnostics: Vec<ReportedDiagnostic>,
    pub sources: Vec<SourceDiagnosticReport>,
    pub work: usize,
    pub truncated: bool,
    pub semantic_checked: bool,
}
impl PackageDiagnosticReport {
    pub fn has_errors(&self) -> bool {
        self.truncated
            || !self.diagnostics.is_empty()
            || self.sources.iter().any(|s| s.report.has_errors())
    }
}

pub(crate) struct Collector {
    limits: RecoveryLimits,
    pub(crate) report: DiagnosticReport,
    retained: usize,
    source_len: usize,
    stopped: bool,
}
impl Collector {
    pub(crate) fn new(source_len: usize, limits: &RecoveryLimits) -> Self {
        let mut out = Self {
            limits: limits.clone(),
            report: Default::default(),
            retained: 0,
            source_len,
            stopped: false,
        };
        if !(2..=256).contains(&limits.max_diagnostics)
            || !(1..=16_000_000).contains(&limits.max_work)
            || !(256..=1_048_576).contains(&limits.max_retained_bytes)
        {
            out.exhaust(
                "diagnostic limit configuration is outside the bounded profile",
                Span::default(),
            );
        }
        out
    }
    pub(crate) fn source_len(&self) -> usize {
        self.source_len
    }
    pub(crate) fn halted(&self) -> bool {
        self.stopped
    }
    pub(crate) fn work(&mut self, n: usize) -> bool {
        if self.stopped {
            return false;
        }
        match self
            .report
            .work
            .checked_add(n)
            .filter(|n| *n <= self.limits.max_work)
        {
            Some(total) => {
                self.report.work = total;
                true
            }
            None => {
                self.exhaust("diagnostic work allowance exhausted", Span::default());
                false
            }
        }
    }
    pub(crate) fn push(&mut self, diagnostic: Diagnostic) -> bool {
        if self.stopped {
            return false;
        }
        if self.report.diagnostics.len() >= self.limits.max_diagnostics - 1 {
            self.exhaust("diagnostic count allowance exhausted", diagnostic.span);
            return false;
        }
        let Some(next) = self
            .retained
            .checked_add(64)
            .and_then(|n| n.checked_add(diagnostic.message.len()))
            .filter(|n| *n <= self.limits.max_retained_bytes - 128)
        else {
            self.exhaust(
                "diagnostic retained-byte allowance exhausted",
                diagnostic.span,
            );
            return false;
        };
        self.retained = next;
        self.report.diagnostics.push(ReportedDiagnostic {
            diagnostic,
            fixits: Vec::new(),
        });
        true
    }
    fn exhaust(&mut self, message: &'static str, span: Span) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.report.truncated = true;
        self.report.diagnostics.push(ReportedDiagnostic {
            diagnostic: Diagnostic::new("R900", message, span),
            fixits: Vec::new(),
        });
    }
    pub(crate) fn has_errors(&self) -> bool {
        self.report.has_errors()
    }
    fn optional_work(&mut self, n: usize) -> bool {
        if self.stopped {
            return false;
        }
        if let Some(total) = self
            .report
            .work
            .checked_add(n)
            .filter(|n| *n <= self.limits.max_work)
        {
            self.report.work = total;
            true
        } else {
            false
        }
    }
    fn fix(&mut self, index: usize, fix: FixIt) {
        if let Some(next) = self
            .retained
            .checked_add(64)
            .and_then(|n| n.checked_add(fix.replacement.len()))
            .filter(|n| *n <= self.limits.max_retained_bytes - 128)
        {
            self.retained = next;
            self.report.diagnostics[index].fixits.push(fix);
        }
    }
}

pub fn analyze(
    source: &str,
    frontend: &Limits,
    profile: LanguageProfile,
    recovery: &RecoveryLimits,
) -> DiagnosticReport {
    let mut collector = Collector::new(source.len(), recovery);
    if profile.is_data() {
        if !collector.halted() {
            if collector.work(
                source
                    .len()
                    .saturating_add(frontend.max_tokens)
                    .saturating_add(frontend.max_steps),
            ) {
                collector.report.semantic_checked = true;
                if let Err(error) = crate::compile_with_profile(source, frontend, profile) {
                    collector.push(error);
                }
            } else {
                collector.exhaust("data diagnostic work allowance exhausted", Span::default());
            }
        }
        return collector.report;
    }
    if let Some(tokens) = crate::lexer::recover(source, frontend, &mut collector) {
        crate::parser::recover_source(&tokens, frontend, profile, &mut collector);
        eof_fix(source, &tokens, frontend, profile, None, &mut collector);
        if !collector.has_errors()
            && collector.work(
                source
                    .len()
                    .saturating_add(tokens.len())
                    .saturating_add(frontend.max_steps),
            )
        {
            collector.report.semantic_checked = true;
            if let Err(error) = crate::compile_with_profile(source, frontend, profile) {
                collector.push(error);
            }
        }
    }
    collector.report
}

/// Explicit module context selects the module grammar, including actual name
/// and route checks. This local report does not check a complete module graph.
pub fn analyze_module(
    source: &crate::modules::ModuleSource,
    frontend: &Limits,
    profile: LanguageProfile,
    recovery: &RecoveryLimits,
) -> DiagnosticReport {
    let mut collector = Collector::new(source.text.len(), recovery);
    if profile.is_data() {
        collector.push(Diagnostic::new(
            "M001",
            "data module diagnostics require the complete authorized package graph",
            Span::default(),
        ));
        return collector.report;
    }
    if let Some(tokens) = crate::lexer::recover(&source.text, frontend, &mut collector) {
        crate::modules::recover_unit(source, &tokens, frontend, profile, &mut collector);
        eof_fix(
            &source.text,
            &tokens,
            frontend,
            profile,
            Some(source),
            &mut collector,
        );
    }
    collector.report
}

/// Diagnose exact supplied units under explicit module authority, then run the
/// unchanged graph compiler only when every syntax report is clean.
pub fn analyze_package(
    root: &str,
    sources: &[crate::modules::ModuleSource],
    module_limits: &crate::modules::ModuleLimits,
    recovery: &RecoveryLimits,
) -> PackageDiagnosticReport {
    analyze_package_with_checker(root, sources, module_limits, recovery, || {
        crate::modules::compile_package(root, sources, module_limits).map(|_| ())
    })
}

/// Run bounded report collection with a caller-supplied semantic front door.
/// The callback runs at most once, after the same input/work/report allowances
/// as `analyze_package`. It lets an anchored package caller prepare its ABI lock
/// during that actual check, without compiling the graph a second time.
///
/// This report-only hook trusts the caller's checker; its public mutable report
/// is not an executable certificate, source witness or lock authority. Callers
/// must validate their prepared lock before publishing the report externally.
pub fn analyze_package_with_checker<F>(
    root: &str,
    sources: &[crate::modules::ModuleSource],
    module_limits: &crate::modules::ModuleLimits,
    recovery: &RecoveryLimits,
    checker: F,
) -> PackageDiagnosticReport
where
    F: FnOnce() -> Result<(), crate::modules::ModuleDiagnostic>,
{
    let mut out = PackageDiagnosticReport::default();
    let config = Collector::new(0, recovery);
    if config.halted() {
        out.truncated = true;
        out.diagnostics = config.report.diagnostics;
        return out;
    }
    let total = sources
        .iter()
        .try_fold(0usize, |n, s| n.checked_add(s.text.len()));
    if root.len() > 512
        || sources.is_empty()
        || sources.len() > module_limits.max_modules.min(64)
        || sources
            .iter()
            .any(|s| s.id.len() > 512 || s.name.len() > 64 || s.imports.len() > 256)
        || total.is_none_or(|n| n > module_limits.max_total_source_bytes.min(4_194_304))
    {
        package_limit(
            &mut out,
            None,
            "package diagnostic input allowance exhausted",
            recovery,
        );
        return out;
    }
    if module_limits.language_profile.is_data() {
        // Imported nominal types require the actual whole graph. Recovered
        // per-unit syntax cannot authorize them or create a checked witness.
        let reserve = total
            .unwrap()
            .saturating_add(module_limits.frontend.max_steps)
            .saturating_add(module_limits.max_total_tokens);
        let retained = sources
            .iter()
            .fold(0usize, |n, s| n.saturating_add(64 + s.id.len()));
        if reserve > recovery.max_work || retained.saturating_add(256) > recovery.max_retained_bytes
        {
            package_limit(
                &mut out,
                None,
                "data package diagnostic allowance exhausted",
                recovery,
            );
            return out;
        }
        out.work = reserve;
        let mut ordered: Vec<_> = sources.iter().collect();
        ordered.sort_by(|a, b| a.id.cmp(&b.id));
        out.sources = ordered
            .iter()
            .map(|s| SourceDiagnosticReport {
                source_id: s.id.clone(),
                report: DiagnosticReport::default(),
            })
            .collect();
        out.semantic_checked = true;
        if let Err(failure) = checker() {
            let limits = RecoveryLimits {
                max_retained_bytes: recovery.max_retained_bytes - retained,
                ..recovery.clone()
            };
            let mut collector = Collector::new(0, &limits);
            collector.push(failure.diagnostic);
            out.truncated |= collector.report.truncated;
            if let Some(row) = failure
                .source_id
                .as_deref()
                .and_then(|id| out.sources.iter_mut().find(|s| s.source_id == id))
            {
                row.report.diagnostics = collector.report.diagnostics;
                row.report.semantic_checked = true;
                row.report.truncated = collector.report.truncated;
            } else {
                out.diagnostics = collector.report.diagnostics;
            }
        }
        return out;
    }
    let mut ordered: Vec<_> = sources.iter().collect();
    ordered.sort_by(|a, b| a.id.cmp(&b.id));
    let mut retained = 0usize;
    let mut diagnostics = 0usize;
    for source in ordered {
        let work = recovery.max_work.saturating_sub(out.work);
        let bytes = recovery
            .max_retained_bytes
            .saturating_sub(retained + 64 + source.id.len());
        let count = recovery.max_diagnostics.saturating_sub(diagnostics);
        if work == 0 || bytes < 256 || count < 2 {
            package_limit(
                &mut out,
                Some(source.id.as_str()),
                "package diagnostic report allowance exhausted",
                recovery,
            );
            break;
        }
        let mut limits = RecoveryLimits {
            max_work: work,
            max_retained_bytes: bytes,
            max_diagnostics: count,
        };
        let report = if module_limits.allow_legacy_root && sources.len() == 1 {
            let probe_work = source
                .text
                .len()
                .saturating_mul(2)
                .saturating_add(module_limits.frontend.max_tokens);
            if probe_work >= limits.max_work {
                package_limit(
                    &mut out,
                    Some(source.id.as_str()),
                    "package legacy syntax probe allowance exhausted",
                    recovery,
                );
                break;
            }
            out.work += probe_work;
            limits.max_work -= probe_work;
            let probe = crate::lexer::lex(&source.text, &module_limits.frontend);
            if probe.as_ref().is_ok_and(|tokens|!matches!(tokens.first().map(|t|&t.kind),Some(crate::lexer::TokenKind::Atom(name)) if name=="module")) {
                analyze(&source.text,&module_limits.frontend,module_limits.language_profile,&limits)
            } else {analyze_module(source,&module_limits.frontend,module_limits.language_profile,&limits)}
        } else {
            analyze_module(
                source,
                &module_limits.frontend,
                module_limits.language_profile,
                &limits,
            )
        };
        out.work += report.work;
        out.truncated |= report.truncated;
        diagnostics += report.diagnostics.len();
        retained += 64 + source.id.len() + report_bytes(&report);
        out.sources.push(SourceDiagnosticReport {
            source_id: source.id.clone(),
            report,
        });
        if out.truncated {
            break;
        }
    }
    if !out.has_errors() {
        let reserve = total
            .unwrap()
            .saturating_add(module_limits.frontend.max_steps)
            .saturating_add(module_limits.max_total_tokens);
        if out
            .work
            .checked_add(reserve)
            .is_none_or(|n| n > recovery.max_work)
        {
            package_limit(
                &mut out,
                sources.iter().find(|s| s.id == root).map(|s| s.id.as_str()),
                "package semantic diagnostic work allowance exhausted",
                recovery,
            );
            return out;
        }
        out.work += reserve;
        out.semantic_checked = true;
        if let Err(failure) = checker() {
            let owner = failure
                .source_id
                .as_deref()
                .filter(|id| sources.iter().any(|s| s.id == *id));
            let semantic_limits = RecoveryLimits {
                max_retained_bytes: recovery.max_retained_bytes.saturating_sub(retained),
                ..recovery.clone()
            };
            let mut collector = Collector::new(0, &semantic_limits);
            collector.push(failure.diagnostic);
            out.truncated |= collector.report.truncated;
            if let Some(row) =
                owner.and_then(|owner| out.sources.iter_mut().find(|s| s.source_id == owner))
            {
                row.report.diagnostics = collector.report.diagnostics;
                row.report.semantic_checked = true;
            } else {
                out.diagnostics.extend(collector.report.diagnostics);
            }
        }
    }
    out
}
fn report_bytes(report: &DiagnosticReport) -> usize {
    report
        .diagnostics
        .iter()
        .map(|d| {
            64 + d.diagnostic.message.len()
                + d.fixits
                    .iter()
                    .map(|f| 64 + f.replacement.len())
                    .sum::<usize>()
        })
        .sum()
}
fn package_limit(
    report: &mut PackageDiagnosticReport,
    source: Option<&str>,
    message: &'static str,
    recovery: &RecoveryLimits,
) {
    report.truncated = true;
    let entry = ReportedDiagnostic {
        diagnostic: Diagnostic::new("R900", message, Span::default()),
        fixits: Vec::new(),
    };
    let entry_bytes = 64 + message.len();
    let used = report
        .sources
        .iter()
        .map(|s| 64 + s.source_id.len() + report_bytes(&s.report))
        .sum::<usize>()
        + report
            .diagnostics
            .iter()
            .map(|d| {
                64 + d.diagnostic.message.len()
                    + d.fixits
                        .iter()
                        .map(|f| 64 + f.replacement.len())
                        .sum::<usize>()
            })
            .sum::<usize>();
    // A package-wide quota error has no invented source owner. Keep the real
    // owner only if it already exists or its complete label fits the pool.
    if used
        .checked_add(entry_bytes)
        .is_none_or(|n| n > recovery.max_retained_bytes)
    {
        // The assembly path reserves 128 bytes for this fixed terminal record.
        // Invalid configurations use their separate fixed validation report.
        debug_assert!(false, "package terminal reservation was not preserved");
        return;
    }
    if let Some(row) =
        source.and_then(|source| report.sources.iter_mut().find(|s| s.source_id == source))
    {
        row.report.diagnostics.push(entry);
        row.report.truncated = true;
    } else if source.is_some_and(|source| {
        used.checked_add(entry_bytes + 64 + source.len())
            .is_some_and(|n| n <= recovery.max_retained_bytes)
    }) {
        report.sources.push(SourceDiagnosticReport {
            source_id: source.unwrap().into(),
            report: DiagnosticReport {
                diagnostics: vec![entry],
                truncated: true,
                ..Default::default()
            },
        });
    } else {
        report.diagnostics.push(entry);
    }
}

fn eof_fix(
    source: &str,
    tokens: &[crate::lexer::Token],
    frontend: &Limits,
    profile: LanguageProfile,
    module: Option<&crate::modules::ModuleSource>,
    collector: &mut Collector,
) {
    use crate::lexer::TokenKind;
    if collector.report.diagnostics.len() != 1 || collector.report.truncated {
        return;
    }
    let error = &collector.report.diagnostics[0].diagnostic;
    if error.code != "E0100" || error.span != Span::new(source.len(), source.len()) {
        return;
    }
    if !collector.optional_work(tokens.len()) {
        return;
    }
    let mut stack = Vec::new();
    for token in tokens {
        match token.kind {
            TokenKind::LBrace => stack.push('}'),
            TokenKind::LParen => stack.push(')'),
            TokenKind::LBracket => stack.push(']'),
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => {
                let expected = match token.kind {
                    TokenKind::RBrace => '}',
                    TokenKind::RParen => ')',
                    _ => ']',
                };
                if stack.pop() != Some(expected) {
                    return;
                }
            }
            _ => {}
        }
    }
    if stack.len() != 1 {
        return;
    }
    let closing = stack[0];
    // The strict lexer ends '#' comments at LF, including when CR is present.
    let comment = source
        .rsplit('\n')
        .next()
        .is_some_and(|line| line.contains('#'));
    let replacement = if comment {
        format!("\n{closing}")
    } else {
        closing.to_string()
    };
    if !collector.optional_work(
        source
            .len()
            .saturating_mul(3)
            .saturating_add(tokens.len().saturating_mul(4)),
    ) {
        return;
    }
    let mut repaired = String::with_capacity(source.len() + replacement.len());
    repaired.push_str(source);
    repaired.push_str(&replacement);
    let valid = crate::lexer::lex(&repaired, frontend).is_ok_and(|tokens| match module {
        Some(module) => crate::modules::syntax_accepts_unit(module, &tokens, frontend, profile),
        None => crate::parser::parse_source(&tokens, frontend, profile).is_ok(),
    });
    if valid {
        collector.fix(
            0,
            FixIt {
                span: Span::new(source.len(), source.len()),
                replacement,
            },
        );
    }
}
