use khan::{
    Limits,
    check::LanguageProfile,
    diagnostics::{RecoveryLimits, analyze, analyze_module},
};

#[test]
fn nested_instruction_errors_preserve_the_enclosing_control_blocks() {
    let source = "fn bad(){true if {1__2 drop ; 3__4 drop} else {5__6 drop} while {false} {7__8 drop}} fn good(){}";
    let report = analyze(
        source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0105")
            .count(),
        4
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0100")
            .count(),
        1
    );
    assert!(!report.truncated);
    assert!(!report.semantic_checked);
    assert!(khan::compile(source).is_err());
}

#[test]
fn failed_generic_binders_do_not_escape_to_the_next_declaration() {
    let source = "word bad generic [T] where [T Unknown] [T -- T] effects []{} word good generic [T] where [T Copy] [T -- T] effects []{}";
    let report = analyze(
        source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
        &RecoveryLimits::default(),
    );
    assert_eq!(report.diagnostics.len(), 1, "{report:?}");
    assert_eq!(
        report.diagnostics[0].diagnostic.message,
        "unknown generic capability"
    );
    assert!(!report.semantic_checked);
}

#[test]
fn comment_only_work_is_bounded_even_without_tokens() {
    let source = format!("# {}", "x".repeat(100));
    let limits = RecoveryLimits {
        max_work: 10,
        ..Default::default()
    };
    let report = analyze(
        &source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &limits,
    );
    assert!(report.truncated);
    assert_eq!(report.diagnostics.last().unwrap().diagnostic.code, "R900");
    assert!(!report.semantic_checked);
}

#[test]
fn token_quota_prevents_scanning_and_copying_the_next_huge_atom() {
    let source = "x".repeat(1000);
    let frontend = Limits {
        max_tokens: 0,
        ..Default::default()
    };
    let report = analyze(
        &source,
        &frontend,
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(report.diagnostics[0].diagnostic.code, "E0003");
    assert!(report.work < source.len());
    assert!(!report.semantic_checked);
}

#[test]
fn module_import_recovery_keeps_authority_errors_and_later_declarations() {
    let source = khan::modules::ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: "module root; use ghost as g; fn a()->mystery{} fn b()->unknown{}".into(),
        imports: Default::default(),
    };
    let report = analyze_module(
        &source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "M002")
            .count(),
        1
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0103")
            .count(),
        2
    );
    assert!(!report.semantic_checked);
}

#[test]
fn missing_block_before_a_declaration_progresses_without_certifying_it() {
    let report = analyze(
        "fn a(){ fn b()->unknown{} fn c()->mystery{}",
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0103")
            .count(),
        2
    );
    assert!(!report.truncated);
    assert!(!report.semantic_checked);
}

#[test]
fn a_consumed_bad_type_cannot_hide_the_following_declaration_header() {
    let source = "fn a()-> fn b()->unknown{} fn c()->mystery{}";
    let report = analyze(
        source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(
        report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0103")
            .count(),
        3
    );
    assert!(!report.truncated);
}

#[test]
fn oversized_route_targets_are_rejected_before_the_import_parser_copies_them() {
    let source = khan::modules::ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: "module root; use lib as l; fn main(){}".into(),
        imports: [("lib".into(), "x".repeat(100_000))].into(),
    };
    let report = analyze_module(
        &source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(report.diagnostics[0].diagnostic.code, "M002");
    assert!(report.work < 1000);
    assert!(!report.semantic_checked);
}

#[test]
fn declaration_headers_are_not_consumed_as_instruction_identifier_payloads() {
    for (instruction, profile) in [
        ("let", LanguageProfile::Legacy),
        ("unsafe.call", LanguageProfile::Legacy),
        (
            "generic.call",
            LanguageProfile::AnnotatedGenericsExperiment0,
        ),
    ] {
        let source = format!("fn main(){{{instruction} fn next()->unknown{{}}");
        let strict_code = khan::compile_with_profile(&source, &Limits::default(), profile)
            .unwrap_err()
            .code;
        assert_eq!(strict_code, "E0100");
        let report = analyze(
            &source,
            &Limits::default(),
            profile,
            &RecoveryLimits::default(),
        );
        assert_eq!(
            report.diagnostics[0].diagnostic.code, strict_code,
            "{instruction}: {report:?}"
        );
        let errors: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0103")
            .collect();
        assert_eq!(errors.len(), 1, "{instruction}: {report:?}");
        let span = errors[0].diagnostic.span;
        assert_eq!(&source[span.start..span.end], "unknown");
        assert!(!report.truncated);
        assert!(!report.semantic_checked);
    }
}

#[test]
fn ordinary_identifier_payloads_and_operand_words_do_not_trigger_header_recovery() {
    for source in [
        "fn next(){} fn main(){next}",
        "fn main(){1 let fn_value fn_value drop}",
        "fn main(){1 let word_value word_value drop}",
    ] {
        let report = analyze(
            source,
            &Limits::default(),
            LanguageProfile::Legacy,
            &RecoveryLimits::default(),
        );
        assert!(!report.has_errors(), "{source}: {report:?}");
        assert!(report.semantic_checked);
        assert!(khan::compile(source).is_ok());
    }
    // A bare declaration keyword lacks a credible header. Preserve the strict
    // parser's existing syntactic acceptance and subsequent semantic rejection.
    let report = analyze(
        "fn main(){fn}",
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert!(report.semantic_checked);
    assert_eq!(report.diagnostics[0].diagnostic.code, "E0203");
}
