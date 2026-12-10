//! P001-T02: seeded malformed-input mutation corpus over a frozen subset of the
//! foundation corpus, plus REPL-versus-direct-interpreter differentials.
//!
//! The mutants are derived with a fully specified xorshift64 generator from the
//! lexer's own token spans. No expectation is chosen by querying the recovery
//! analyzer: the properties below compare independent entry points (the
//! recovering analyzer, the direct lexer/parser/checker and the REPL) and check
//! determinism, boundedness and span/code stability.
use khan::{
    Limits,
    check::LanguageProfile,
    diagnostics::{DiagnosticReport, RecoveryLimits, analyze},
    eval::{RunLimits, Value, execute_with_writer},
    repl::{Repl, ReplLimits, StopReason, serve},
};
use serde_json::Value as Json;
use std::io::Cursor;

const SEED: u64 = 0x5040_0102_2026_1114;
const MUTANTS_PER_CASE: usize = 48;
const VOCABULARY: &[&str] = &[
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "->",
    "--",
    ",",
    ";",
    "+",
    "dup",
    "if",
    "else",
    "while",
    "fn",
    "word",
    "let",
    "1",
    "1__2",
    "é",
    "i99",
    "\"x",
    "#",
    "effects",
    "infer",
    "generic",
    "main",
    "9223372036854775808",
];

struct Case {
    family: String,
    index: u64,
    profile: LanguageProfile,
    accepted: bool,
    source: String,
}

fn profile(name: &str) -> LanguageProfile {
    match name {
        "Legacy" => LanguageProfile::Legacy,
        "RowEffectsExperiment0" => LanguageProfile::RowEffectsExperiment0,
        "AnnotatedGenericsExperiment0" => LanguageProfile::AnnotatedGenericsExperiment0,
        other => panic!("unknown frozen corpus profile {other}"),
    }
}

fn corpus() -> Vec<Case> {
    let root: Json = serde_json::from_slice(include_bytes!("fixtures/recovery-corpus.json"))
        .expect("frozen corpus parses");
    assert_eq!(root["schema"], "khan-recovery-corpus-v1");
    root["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| Case {
            family: case["family"].as_str().unwrap().into(),
            index: case["index"].as_u64().unwrap(),
            profile: profile(case["profile"].as_str().unwrap()),
            accepted: case["accepted"].as_bool().unwrap(),
            source: case["source"].as_str().unwrap().into(),
        })
        .collect()
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Delete,
    Insert,
    Swap,
}

/// Token deletion, insertion and adjacent swap over the base source's own tokens.
fn mutate(source: &str, state: &mut u64) -> (Kind, String) {
    let pick = |state: &mut u64, n: usize| (next(state) % n as u64) as usize;
    let Ok(tokens) = khan::lexer::lex(source, &Limits::default()) else {
        // Stacked mutants may no longer lex: delete one character instead.
        let chars: Vec<_> = source.char_indices().collect();
        let (at, c) = chars[pick(state, chars.len())];
        return (
            Kind::Delete,
            format!("{}{}", &source[..at], &source[at + c.len_utf8()..]),
        );
    };
    if tokens.is_empty() {
        return (Kind::Insert, format!("{source} fn"));
    }
    match pick(state, 3) {
        0 => {
            let t = &tokens[pick(state, tokens.len())];
            (
                Kind::Delete,
                format!("{}{}", &source[..t.span.start], &source[t.span.end..]),
            )
        }
        1 => {
            let at = pick(state, tokens.len() + 1);
            let position = tokens.get(at).map_or(source.len(), |t| t.span.start);
            let word = VOCABULARY[pick(state, VOCABULARY.len())];
            (
                Kind::Insert,
                format!("{} {word} {}", &source[..position], &source[position..]),
            )
        }
        _ if tokens.len() < 2 => (Kind::Swap, source.into()),
        _ => {
            let i = pick(state, tokens.len() - 1);
            let (a, b) = (&tokens[i], &tokens[i + 1]);
            (
                Kind::Swap,
                format!(
                    "{}{}{}{}{}",
                    &source[..a.span.start],
                    &source[b.span.start..b.span.end],
                    &source[a.span.end..b.span.start],
                    &source[a.span.start..a.span.end],
                    &source[b.span.end..]
                ),
            )
        }
    }
}

fn stable_code(code: &str) -> bool {
    let letters = code.chars().take_while(char::is_ascii_uppercase).count();
    (1..=4).contains(&letters)
        && code.len() > letters
        && code[letters..].chars().all(|c| c.is_ascii_digit())
}

fn check_report(report: &DiagnosticReport, source: &str, limits: &RecoveryLimits, ctx: &str) {
    assert!(
        report.diagnostics.len() <= limits.max_diagnostics,
        "{ctx}: {} diagnostics exceed {}",
        report.diagnostics.len(),
        limits.max_diagnostics
    );
    assert!(
        report.work <= limits.max_work,
        "{ctx}: work {}",
        report.work
    );
    if report.truncated {
        assert_eq!(
            report.diagnostics.last().map(|d| d.diagnostic.code),
            Some("R900"),
            "{ctx}: truncation must end with R900"
        );
        assert!(!report.semantic_checked, "{ctx}");
    }
    for reported in &report.diagnostics {
        let d = &reported.diagnostic;
        assert!(stable_code(d.code), "{ctx}: unstable code {:?}", d.code);
        assert!(!d.message.is_empty(), "{ctx}: empty message for {}", d.code);
        assert!(
            d.span.start <= d.span.end
                && d.span.end <= source.len()
                && source.is_char_boundary(d.span.start)
                && source.is_char_boundary(d.span.end),
            "{ctx}: span {:?} for {} is not a character range of the source",
            d.span,
            d.code
        );
        for fix in &reported.fixits {
            assert!(
                fix.span.start <= fix.span.end
                    && fix.span.end <= source.len()
                    && source.is_char_boundary(fix.span.start)
                    && source.is_char_boundary(fix.span.end),
                "{ctx}: fix span {:?}",
                fix.span
            );
        }
    }
}

fn run_limits() -> RunLimits {
    RunLimits {
        max_steps: 20_000,
        max_heap_bytes: 4096,
        max_output_bytes: 4096,
        ..RunLimits::default()
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::I32(v) => format!("{v}i32"),
        Value::I64(v) => format!("{v}i64"),
        Value::F32(v) => format!("{v}f32"),
        Value::F64(v) => format!("{v}f64"),
        Value::Bool(v) => v.to_string(),
        other => panic!("non-scalar value {other:?}"),
    }
}

type DirectRun = Result<(Vec<String>, String, usize), (String, khan::Span)>;

/// Reference result of `main` through the direct compiler and interpreter.
fn direct_run(checked: &khan::CheckedProgram) -> Option<DirectRun> {
    let signature = checked.signatures().get("main")?;
    if !signature.inputs.is_empty() || signature.outputs.iter().any(|s| !s.is_scalar()) {
        return None;
    }
    let mut output = Vec::new();
    Some(
        match execute_with_writer(checked, "main", vec![], &run_limits(), &mut output) {
            Ok(run) => Ok((
                run.values.iter().map(display).collect(),
                String::from_utf8(output).unwrap(),
                run.steps,
            )),
            Err(e) => Err((e.code.to_string(), e.span)),
        },
    )
}

fn repl_limits() -> ReplLimits {
    ReplLimits {
        runtime: run_limits(),
        ..ReplLimits::default()
    }
}

/// Direct and REPL front doors must agree on one chunk: accepted sources run
/// identically; rejected sources report the same code and original span.
fn differential(case: &Case, source: &str, ctx: &str) -> bool {
    let direct = khan::compile_with_profile(source, &Limits::default(), case.profile);
    let mut repl = Repl::with_profile(repl_limits(), case.profile).unwrap();
    let committed = repl.submit("chunk.kh", source);
    match (&direct, &committed) {
        (Ok(checked), Ok(generation)) => {
            assert_eq!(*generation, 1, "{ctx}");
            let Some(expected) = direct_run(checked) else {
                return true;
            };
            let mut output = Vec::new();
            let actual = repl.run("main", vec![], &mut output);
            match (expected, actual) {
                (Ok((values, text, steps)), Ok(run)) => {
                    let got: Vec<String> = run
                        .values
                        .iter()
                        .map(|v| {
                            // Scalar::display is private; format through Debug-free rules.
                            match v {
                                khan::repl::Scalar::I32(v) => format!("{v}i32"),
                                khan::repl::Scalar::I64(v) => format!("{v}i64"),
                                khan::repl::Scalar::F32(v) => format!("{v}f32"),
                                khan::repl::Scalar::F64(v) => format!("{v}f64"),
                                khan::repl::Scalar::Bool(v) => v.to_string(),
                            }
                        })
                        .collect();
                    assert_eq!(values, got, "{ctx}");
                    assert_eq!(text.as_bytes(), output.as_slice(), "{ctx}");
                    assert_eq!(steps, run.steps, "{ctx}");
                }
                (Err((code, span)), Err(e)) => {
                    assert_eq!(
                        (code.as_str(), span),
                        (e.diagnostic.code, e.diagnostic.span),
                        "{ctx}"
                    );
                    assert_eq!(e.source_name, "chunk.kh", "{ctx}");
                }
                (expected, actual) => {
                    panic!("{ctx}: direct {expected:?} but REPL {actual:?}")
                }
            }
            true
        }
        (Err(d), Err(e)) => {
            assert_eq!(
                (d.code, d.span),
                (e.diagnostic.code, e.diagnostic.span),
                "{ctx}: direct {d} but REPL {e}"
            );
            let (line, column) = line_column(source, d.span.start);
            assert_eq!((e.line, e.column), (line, column), "{ctx}");
            false
        }
        (Ok(_), Err(e))
            if e.diagnostic.code == "Q101" && e.diagnostic.message.contains("declarations") =>
        {
            // An empty program is accepted directly but is not a commit.
            false
        }
        (direct, committed) => panic!(
            "{ctx}: direct accepted={} but REPL {committed:?}",
            direct.is_ok()
        ),
    }
}

fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
    (line, column)
}

#[test]
fn frozen_corpus_subset_is_the_documented_selection() {
    let cases = corpus();
    assert_eq!(cases.len(), 250);
    assert!(cases.iter().all(|c| c.index % 20 == 3));
    assert_eq!(cases.iter().filter(|c| c.accepted).count(), 125);
    let mut families: Vec<_> = cases.iter().map(|c| c.family.as_str()).collect();
    families.dedup();
    assert_eq!(families.len(), 50);
}

#[test]
fn accepted_frozen_sources_agree_between_repl_and_direct_interpreter() {
    for case in corpus() {
        let ctx = format!("{}:{} {}", case.family, case.index, case.source);
        let accepted = differential(&case, &case.source, &ctx);
        assert_eq!(accepted, case.accepted, "{ctx}");
        let report = analyze(
            &case.source,
            &Limits::default(),
            case.profile,
            &RecoveryLimits::default(),
        );
        assert_eq!(report.has_errors(), !case.accepted, "{ctx}: {report:?}");
        if case.accepted {
            assert!(report.semantic_checked, "{ctx}");
        }
    }
}

#[test]
fn interactive_stream_matches_direct_interpreter_on_accepted_sources() {
    for case in corpus().into_iter().filter(|c| c.accepted) {
        let ctx = format!("{}:{} {}", case.family, case.index, case.source);
        let checked =
            khan::compile_with_profile(&case.source, &Limits::default(), case.profile).unwrap();
        let Some(Ok((values, text, _))) = direct_run(&checked) else {
            continue;
        };
        let mut expected = String::from("committed generation 1\n");
        expected.push_str(&text);
        for value in values {
            expected.push_str(&format!("=> {value}\n"));
        }
        let input = format!("{}\n:commit\n:run main\n:quit\n", case.source);
        let mut output = Vec::new();
        let mut cursor = Cursor::new(input.into_bytes());
        let report = if case.profile == LanguageProfile::Legacy {
            serve(&mut cursor, &mut output, repl_limits())
        } else {
            khan::repl::serve_with_profile(&mut cursor, &mut output, repl_limits(), case.profile)
        }
        .unwrap();
        assert_eq!(report.stop, StopReason::Quit, "{ctx}");
        assert_eq!(report.diagnostics, 0, "{ctx}");
        assert_eq!(String::from_utf8(output).unwrap(), expected, "{ctx}");
    }
}

#[test]
fn mutated_sources_recover_deterministically_and_agree_across_front_doors() {
    let limits = Limits::default();
    let recovery = RecoveryLimits::default();
    let tight = RecoveryLimits {
        max_diagnostics: 2,
        max_work: 64,
        max_retained_bytes: 256,
    };
    let two = RecoveryLimits {
        max_diagnostics: 2,
        ..RecoveryLimits::default()
    };
    let mut capped_multi = 0usize;
    let (mut total, mut rejected, mut accepted, mut truncated) = (0, 0, 0, 0);
    for case in corpus() {
        let mut state = SEED
            ^ (case.index << 24)
            ^ case
                .family
                .bytes()
                .fold(0u64, |h, b| h.wrapping_mul(131).wrapping_add(u64::from(b)));
        for n in 0..MUTANTS_PER_CASE {
            let (kind, mut source) = mutate(&case.source, &mut state);
            // Every fourth mutant stacks two more edits so several diagnostics occur.
            if n % 4 == 3 {
                for _ in 0..2 {
                    source = mutate(&source, &mut state).1;
                }
            }
            let ctx = format!(
                "{}:{} mutant {n} {kind:?}: {source:?}",
                case.family, case.index
            );
            total += 1;

            let first = analyze(&source, &limits, case.profile, &recovery);
            let second = analyze(&source, &limits, case.profile, &recovery);
            assert_eq!(first, second, "{ctx}: recovery is not deterministic");
            check_report(&first, &source, &recovery, &ctx);
            let _ = &first;

            let capped = analyze(&source, &limits, case.profile, &two);
            assert_eq!(
                capped,
                analyze(&source, &limits, case.profile, &two),
                "{ctx}"
            );
            check_report(&capped, &source, &two, &ctx);
            if capped.truncated && capped.work < two.max_work {
                // A diagnostic-count cap only truncates the tail of the full report.
                let kept = capped.diagnostics.len() - 1;
                assert_eq!(
                    &capped.diagnostics[..kept],
                    &first.diagnostics[..kept],
                    "{ctx}: capped report is not a prefix of the full report"
                );
                capped_multi += 1;
            }
            let small = analyze(&source, &limits, case.profile, &tight);
            assert_eq!(
                small,
                analyze(&source, &limits, case.profile, &tight),
                "{ctx}"
            );
            check_report(&small, &source, &tight, &ctx);
            truncated += usize::from(small.truncated);

            let direct = khan::compile_with_profile(&source, &limits, case.profile);
            let again = khan::compile_with_profile(&source, &limits, case.profile);
            match (&direct, &again) {
                (Ok(_), Ok(_)) => {}
                (Err(a), Err(b)) => assert_eq!(a, b, "{ctx}: direct diagnostic not stable"),
                _ => panic!("{ctx}: direct outcome not stable"),
            }
            match &direct {
                Ok(_) => {
                    assert!(
                        !first.has_errors(),
                        "{ctx}: accepted source reported {first:?}"
                    );
                    assert!(first.semantic_checked, "{ctx}");
                    accepted += 1;
                }
                Err(error) => {
                    assert!(
                        first.has_errors(),
                        "{ctx}: rejected by {error} but report is clean"
                    );
                    rejected += 1;
                    if !first.truncated {
                        // Recovery never skips past the first real error ...
                        let earliest = first
                            .diagnostics
                            .iter()
                            .map(|d| d.diagnostic.span.start)
                            .min()
                            .unwrap();
                        // (A zero-width end-of-tokens error is anchored by recovery at
                        // the real end of the source, past trailing whitespace/comments.)
                        let bound = if error.span.start == error.span.end {
                            source.len()
                        } else {
                            error.span.start
                        };
                        assert!(
                            earliest <= bound,
                            "{ctx}: direct {error} ({:?}) precedes recovery {first:?}",
                            error.span
                        );
                        // ... and when the syntax is clean the semantic phase
                        // reports the unchanged direct diagnostic.
                        if first.semantic_checked {
                            let last = &first.diagnostics.last().unwrap().diagnostic;
                            assert_eq!(last, error, "{ctx}: semantic diagnostic differs");
                        }
                    }
                }
            }
            differential(&case, &source, &ctx);
        }
    }
    assert_eq!(total, 250 * MUTANTS_PER_CASE);
    println!(
        "mutants {total}: rejected {rejected}, accepted {accepted}, tight-limit truncations {truncated}, count-capped {capped_multi}"
    );
    // Guard against a vacuous corpus: both outcomes and truncation must occur.
    assert!(rejected > total / 3, "rejected {rejected} of {total}");
    assert!(accepted > 20, "accepted {accepted} of {total}");
    assert!(truncated > 0, "tight limits never truncated");
    assert!(
        capped_multi > 0,
        "no mutant produced more diagnostics than the cap"
    );
}
