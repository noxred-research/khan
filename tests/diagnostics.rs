use khan::{
    Limits, Span,
    check::LanguageProfile,
    diagnostics::{RecoveryLimits, analyze, analyze_module},
};

fn report(source: &str) -> khan::diagnostics::DiagnosticReport {
    analyze(
        source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    )
}
#[test]
fn independent_declaration_errors_keep_original_codes_and_positions() {
    let source = "fn a()->i99{} fn b()->i98{} fn good()->i64{42}";
    let actual = report(source);
    assert!(actual.has_errors());
    let errors: Vec<_> = actual
        .diagnostics
        .iter()
        .filter(|d| d.diagnostic.code == "E0103")
        .collect();
    assert_eq!(errors.len(), 2);
    assert_eq!(
        errors[0].diagnostic.span,
        Span::new(source.find("i99").unwrap(), source.find("i99").unwrap() + 3)
    );
    assert_eq!(
        errors[1].diagnostic.span,
        Span::new(source.find("i98").unwrap(), source.find("i98").unwrap() + 3)
    );
    assert!(!actual.semantic_checked);
    assert!(khan::compile(source).is_err());
}
#[test]
fn malformed_literals_recover_within_one_block() {
    let actual = report("fn bad(){1__2 drop 3__4 drop}");
    assert_eq!(
        actual
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0105")
            .count(),
        2
    );
    assert!(!actual.semantic_checked);
}
#[test]
fn contaminated_atoms_never_join_ascii_spellings_or_hide_unicode_errors() {
    let source = "fn a(){abcλdef} fn b(){xyzЖq}";
    let actual = report(source);
    let errors: Vec<_> = actual
        .diagnostics
        .iter()
        .filter(|d| d.diagnostic.code == "E0002")
        .collect();
    assert_eq!(errors.len(), 2);
    assert_eq!(
        &source[errors[0].diagnostic.span.start..errors[0].diagnostic.span.end],
        "λ"
    );
    assert_eq!(
        &source[errors[1].diagnostic.span.start..errors[1].diagnostic.span.end],
        "Ж"
    );
    assert!(actual.has_errors());
}
#[test]
fn sole_eof_closer_fix_is_at_real_byte_eof_and_escapes_unterminated_comment() {
    let source = "fn main(){ # trailing 😀";
    let actual = report(source);
    assert_eq!(actual.diagnostics.len(), 1);
    let error = &actual.diagnostics[0];
    assert_eq!(error.diagnostic.span, Span::new(source.len(), source.len()));
    assert_eq!(error.fixits.len(), 1);
    let fix = &error.fixits[0];
    let mut repaired = source.to_owned();
    repaired.replace_range(fix.span.start..fix.span.end, &fix.replacement);
    assert!(khan::compile(&repaired).is_ok(), "{repaired}");
}
#[test]
fn ambiguous_closers_or_semantic_errors_do_not_invent_edits() {
    let many = report("fn main(){true if{");
    assert!(many.has_errors());
    assert!(many.diagnostics.iter().all(|d| d.fixits.is_empty()));
    let typed = report("fn main(){drop}");
    assert!(typed.semantic_checked);
    assert_eq!(typed.diagnostics[0].diagnostic.code, "E0204");
    assert!(typed.diagnostics[0].fixits.is_empty());
}
#[test]
fn budget_exhaustion_is_distinct_and_never_validates_partial_input() {
    let limits = RecoveryLimits {
        max_diagnostics: 2,
        ..Default::default()
    };
    let actual = analyze(
        "fn a()->i99{} fn b()->i99{} fn c()->i99{}",
        &Limits::default(),
        LanguageProfile::Legacy,
        &limits,
    );
    assert!(actual.truncated);
    assert!(actual.has_errors());
    assert!(
        actual
            .diagnostics
            .iter()
            .any(|d| d.diagnostic.code == "R900")
    );
    assert!(actual.diagnostics.len() <= 2);
}
#[test]
fn module_recovery_requires_the_actual_declared_context() {
    let source = khan::modules::ModuleSource {
        id: "root.kh".into(),
        name: "root".into(),
        text: "module root; pub fn a()->i99{} pub fn b()->i98{}".into(),
        imports: Default::default(),
    };
    let actual = analyze_module(
        &source,
        &Limits::default(),
        LanguageProfile::Legacy,
        &RecoveryLimits::default(),
    );
    assert_eq!(
        actual
            .diagnostics
            .iter()
            .filter(|d| d.diagnostic.code == "E0103")
            .count(),
        2
    );
    assert!(!actual.semantic_checked);
    assert!(report(&source.text).has_errors());
}
#[test]
fn all_clean_supported_profiles_agree_with_strict_compilation() {
    for (source, profile) in [
        ("fn main()->i64{42}", LanguageProfile::Legacy),
        (
            "word twice infer{dup +} fn main()->i64 effects []{21 twice}",
            LanguageProfile::RowEffectsExperiment0,
        ),
        (
            "word id generic [T] where[T Copy] [T -- T] effects []{} fn main()->i64 effects []{42 generic.call id[i64]}",
            LanguageProfile::AnnotatedGenericsExperiment0,
        ),
    ] {
        let actual = analyze(
            source,
            &Limits::default(),
            profile,
            &RecoveryLimits::default(),
        );
        assert!(!actual.has_errors(), "{actual:?}");
        assert!(actual.semantic_checked);
        assert!(khan::compile_with_profile(source, &Limits::default(), profile).is_ok());
    }
}

#[test]
fn package_reporting_preserves_each_source_owner_and_checks_clean_graphs() {
    use khan::modules::{ModuleLimits, ModuleSource};
    let sources = [
        ModuleSource {
            id: "root".into(),
            name: "root".into(),
            text: "module root; pub fn bad()->i99{}".into(),
            imports: Default::default(),
        },
        ModuleSource {
            id: "lib".into(),
            name: "lib".into(),
            text: "module lib; fn bad()->i98{}".into(),
            imports: Default::default(),
        },
    ];
    let actual = khan::diagnostics::analyze_package(
        "root",
        &sources,
        &ModuleLimits::default(),
        &RecoveryLimits::default(),
    );
    assert!(actual.has_errors());
    assert!(!actual.semantic_checked);
    assert!(actual.sources.iter().any(|s| {
        s.source_id == "root"
            && s.report
                .diagnostics
                .iter()
                .any(|d| d.diagnostic.code == "E0103")
    }));
    assert!(actual.sources.iter().any(|s| {
        s.source_id == "lib"
            && s.report
                .diagnostics
                .iter()
                .any(|d| d.diagnostic.code == "E0103")
    }));
    let clean = [ModuleSource {
        id: "root".into(),
        name: "root".into(),
        text: "module root; pub fn answer()->i64{42} fn main(){}".into(),
        imports: Default::default(),
    }];
    let actual = khan::diagnostics::analyze_package(
        "root",
        &clean,
        &ModuleLimits::default(),
        &RecoveryLimits::default(),
    );
    assert!(!actual.has_errors(), "{actual:?}");
    assert!(actual.semantic_checked);
}

#[test]
fn package_resource_reports_do_not_copy_an_owner_that_exceeds_the_pool() {
    let id = "x".repeat(512);
    let sources = [khan::modules::ModuleSource {
        id: id.clone(),
        name: "root".into(),
        text: "module root; fn main(){}".into(),
        imports: Default::default(),
    }];
    let limits = RecoveryLimits {
        max_retained_bytes: 256,
        ..Default::default()
    };
    let report = khan::diagnostics::analyze_package(&id, &sources, &Default::default(), &limits);
    assert!(report.has_errors());
    assert!(report.truncated);
    assert!(report.sources.is_empty());
    assert_eq!(report.diagnostics[0].diagnostic.code, "R900");
    let bytes: usize = report
        .diagnostics
        .iter()
        .map(|d| 64 + d.diagnostic.message.len())
        .sum();
    assert!(bytes <= limits.max_retained_bytes);
}
#[test]
fn missing_package_root_is_reported_without_manufacturing_source_ownership() {
    let root = "x".repeat(512);
    let sources = [khan::modules::ModuleSource {
        id: "present".into(),
        name: "present".into(),
        text: "module present; fn main(){}".into(),
        imports: Default::default(),
    }];
    let limits = RecoveryLimits {
        max_retained_bytes: 384,
        ..Default::default()
    };
    let report = khan::diagnostics::analyze_package(&root, &sources, &Default::default(), &limits);
    assert!(report.has_errors());
    assert!(!report.sources.iter().any(|s| s.source_id == root));
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.diagnostic.code == "M002")
    );
}
#[test]
fn data_package_reports_use_whole_authorized_graph_and_exact_source_errors() {
    use khan::{
        check::LanguageProfile,
        diagnostics::{RecoveryLimits, analyze_package},
        modules::{ModuleLimits, ModuleSource},
    };
    let mut sources = vec![
        ModuleSource {id:"a".into(),name:"app".into(),text:"module app; use geometry as g; fn main() effects [] {g.point field.get g.Point x drop}".into(),imports:[("geometry".into(),"b".into())].into()},
        ModuleSource {id:"b".into(),name:"geometry".into(),text:"module geometry; pub record Point {pub x i64,y i64} pub fn point()->Point effects [] {2 3 record.new Point}".into(),imports:Default::default()},
    ];
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    let good = analyze_package("a", &sources, &limits, &RecoveryLimits::default());
    assert!(good.semantic_checked);
    assert!(!good.has_errors(), "{good:?}");
    assert_eq!(good.sources.len(), 2);
    sources[0].text = sources[0].text.replace("Point x", "Point y");
    let strict = khan::modules::compile_package("a", &sources, &limits).unwrap_err();
    let bad = analyze_package("a", &sources, &limits, &RecoveryLimits::default());
    assert!(bad.semantic_checked);
    assert!(!bad.truncated);
    let row = bad.sources.iter().find(|s| s.source_id == "a").unwrap();
    assert_eq!(row.report.diagnostics.len(), 1);
    assert_eq!(row.report.diagnostics[0].diagnostic, strict.diagnostic);
    assert!(row.report.diagnostics[0].fixits.is_empty());
    let limited = analyze_package(
        "a",
        &sources,
        &limits,
        &RecoveryLimits {
            max_work: 1,
            ..Default::default()
        },
    );
    assert!(limited.truncated);
    assert!(!limited.semantic_checked);
    assert!(limited.work <= 1);
}

#[test]
fn package_semantic_front_door_runs_once_and_preserves_actual_errors() {
    use khan::{
        diagnostics::analyze_package_with_checker,
        modules::{ModuleLimits, ModuleSource},
    };
    use std::cell::Cell;
    let mut source = ModuleSource {id:"app".into(), name:"app".into(), text:"module app; record Box {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Box drop}".into(), imports:Default::default()};
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    for valid in [true, false] {
        if !valid {
            source.text = source.text.replace("Box drop", "Box dup drop drop");
        }
        let calls = Cell::new(0);
        let expected = khan::modules::compile_package("app", &[source.clone()], &limits).err();
        let report = analyze_package_with_checker(
            "app",
            &[source.clone()],
            &limits,
            &RecoveryLimits::default(),
            || {
                calls.set(calls.get() + 1);
                khan::modules::compile_package("app", &[source.clone()], &limits).map(|_| ())
            },
        );
        assert_eq!(calls.get(), 1);
        assert!(report.semantic_checked);
        assert_eq!(report.has_errors(), !valid);
        if let Some(expected) = expected {
            assert_eq!(
                report.sources[0].report.diagnostics[0].diagnostic,
                expected.diagnostic
            );
        }
    }
}

#[test]
fn package_semantic_front_door_is_not_called_after_budget_or_syntax_failure() {
    use khan::{
        diagnostics::analyze_package_with_checker,
        modules::{ModuleLimits, ModuleSource},
    };
    use std::cell::Cell;
    let calls = Cell::new(0);
    let source = ModuleSource {
        id: "app".into(),
        name: "app".into(),
        text: "module app; fn main() effects [] {}".into(),
        imports: Default::default(),
    };
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    let report = analyze_package_with_checker(
        "app",
        &[source],
        &limits,
        &RecoveryLimits {
            max_work: 1,
            ..Default::default()
        },
        || {
            calls.set(calls.get() + 1);
            Ok(())
        },
    );
    assert!(report.truncated);
    assert!(!report.semantic_checked);
    assert_eq!(calls.get(), 0);
    let source = ModuleSource {
        id: "app".into(),
        name: "app".into(),
        text: "module app; fn broken()->i99{}".into(),
        imports: Default::default(),
    };
    let report = analyze_package_with_checker(
        "app",
        &[source],
        &ModuleLimits::default(),
        &RecoveryLimits::default(),
        || {
            calls.set(calls.get() + 1);
            Ok(())
        },
    );
    assert!(report.has_errors());
    assert!(!report.semantic_checked);
    assert_eq!(calls.get(), 0);
}
