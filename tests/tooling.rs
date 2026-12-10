use khan::tooling::{
    DocExpectation, DocStatus, SourceTest, create_project, extract_doc_examples, format_source,
    format_source_with_profile, profile_from_name, run_doc_examples, run_doc_page,
    run_test_sources, validate_manifest,
};
use khan::{
    compile,
    eval::{RunLimits, execute},
    lexer::lex,
    source::Limits,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
fn temporary() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!(
        "khan-tooling-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&p).unwrap();
    p
}
#[test]
fn formatter_preserves_comments_tokens_behavior_and_is_idempotent() {
    let source = "# heading\nfn main(){1_000 # number\n2 + println true if{# inside\n7 println}else{8 println}} # trailing\n";
    let formatted = format_source(source).unwrap();
    for comment in ["# heading", "# number", "# inside", "# trailing"] {
        assert!(formatted.contains(comment));
    }
    let tokens = |s: &str| {
        lex(s, &Limits::default())
            .unwrap()
            .into_iter()
            .map(|t| t.kind)
            .collect::<Vec<_>>()
    };
    assert_eq!(tokens(source), tokens(&formatted));
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    let output = |s: &str| {
        execute(&compile(s).unwrap(), "main", vec![], &RunLimits::default())
            .unwrap()
            .output
    };
    assert_eq!(output(source), output(&formatted));
}
#[test]
fn formatter_rejects_invalid_source_before_producing_output() {
    assert!(format_source("fn main(){1 true + drop}").is_err());
}
#[test]
fn formatter_explicit_profiles_preserve_source_and_execution() {
    use khan::check::LanguageProfile;
    for (profile, source) in [
        (
            LanguageProfile::RowEffectsExperiment0,
            "# 😀 spelling\nword square infer {dup *} fn main() effects [host-io trap]{4 square println}",
        ),
        (
            LanguageProfile::AnnotatedGenericsExperiment0,
            "# 😀 spelling\nword id generic [T] where [T Copy] [T -- T] effects []{} fn main() effects [host-io trap]{1_000 generic.call id [i64] println}",
        ),
    ] {
        let limits = Limits::default();
        assert!(format_source(source).is_err());
        let formatted = format_source_with_profile(source, &limits, profile).unwrap();
        assert!(formatted.contains("# 😀 spelling"));
        if source.contains("1_000") {
            assert!(formatted.contains("1_000"));
        }
        assert_eq!(
            format_source_with_profile(&formatted, &limits, profile).unwrap(),
            formatted
        );
        let output = |text: &str| {
            let program = khan::compile_with_profile(text, &limits, profile).unwrap();
            execute(&program, "main", vec![], &RunLimits::default())
                .unwrap()
                .output
        };
        assert_eq!(output(source), output(&formatted));
    }
}
#[test]
fn formatter_bounds_growth_and_rejects_unimplemented_profiles() {
    use khan::check::LanguageProfile;
    let source = "fn main(){}";
    let limits = Limits {
        max_source_bytes: source.len(),
        ..Limits::default()
    };
    assert_eq!(
        format_source_with_profile(source, &limits, LanguageProfile::Legacy)
            .unwrap_err()
            .code,
        "T001"
    );
    assert_eq!(
        format_source_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::TextVariantsExperiment0
        )
        .unwrap_err()
        .code,
        "T004"
    );
    assert!(
        format_source_with_profile(
            "fn main() effects []{1 println}",
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0
        )
        .is_err()
    );
}
#[test]
fn manifest_is_strict_private_and_path_bounded() {
    let valid = "schema_version = 1\nname = \"example\"\nversion = \"0.1.0\"\nentry = \"src/main.kh\"\npublish = false\n";
    assert_eq!(validate_manifest(valid).unwrap().name, "example");
    for invalid in [
        valid.replace("publish = false", "publish = true"),
        valid.replace("src/main.kh", "../secret"),
        format!("{valid}name = \"twice\"\n"),
        format!("{valid}dependencies = \"network\"\n"),
        valid.replace("0.1.0", "latest"),
    ] {
        assert!(validate_manifest(&invalid).is_err(), "{invalid}");
    }
}
#[test]
fn project_creation_is_new_private_compilable_and_preserves_existing_files() {
    let root = temporary();
    let project = root.join("demo");
    create_project(&project, "demo").unwrap();
    let manifest = fs::read_to_string(project.join("Khan.toml")).unwrap();
    assert!(!validate_manifest(&manifest).unwrap().publish);
    compile(&fs::read_to_string(project.join("src/main.kh")).unwrap()).unwrap();
    fs::write(project.join("sentinel"), "keep").unwrap();
    assert!(create_project(&project, "demo").is_err());
    assert_eq!(
        fs::read_to_string(project.join("sentinel")).unwrap(),
        "keep"
    );
    assert!(create_project(&root.join("bad"), "../bad").is_err());
    assert!(!root.join("bad").exists());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn source_suite_runs_real_compile_and_execution_with_expected_output() {
    let cases = vec![
        SourceTest {
            name: "pass".into(),
            source: "fn main(){42 println}".into(),
            expected_output: "42\n".into(),
        },
        SourceTest {
            name: "wrong".into(),
            source: "fn main(){1 println}".into(),
            expected_output: "2\n".into(),
        },
        SourceTest {
            name: "invalid".into(),
            source: "fn main(){true 1 +}".into(),
            expected_output: String::new(),
        },
        SourceTest {
            name: "trap".into(),
            source: "fn main(){1 0 / drop}".into(),
            expected_output: String::new(),
        },
    ];
    let result = run_test_sources(&cases, &RunLimits::default());
    assert_eq!(result.len(), 4);
    assert!(result[0].passed);
    assert!(result[1..].iter().all(|x| !x.passed));
    assert_eq!(result[1].diagnostic.as_ref().unwrap().code, "T100");
    assert_eq!(result[3].diagnostic.as_ref().unwrap().code, "R001");
}
#[test]
fn documentation_examples_require_expected_output_and_execute_real_source() {
    let markdown = "# Examples\n\n```khan\nfn main() { 42 println }\n```\n\n```output\n42\n```\n";
    let examples = extract_doc_examples(markdown).unwrap();
    assert_eq!(examples.len(), 1);
    assert_eq!(examples[0].line, 3);
    assert_eq!(
        examples[0].expectation,
        DocExpectation::Output("42\n".into())
    );
    assert_eq!(
        run_doc_examples(&examples, &RunLimits::default())[0].status,
        DocStatus::Passed
    );
    assert!(extract_doc_examples("```khan\nfn main() {}\n```\n").is_err());
    assert!(extract_doc_examples("```khan\nfn main() {}\n").is_err());
}
#[test]
fn wrong_documentation_output_still_fails_with_the_real_actual_output() {
    let markdown = "```khan\nfn main() { 42 println }\n```\n\n```output\n43\n```\n";
    let results = run_doc_examples(
        &extract_doc_examples(markdown).unwrap(),
        &RunLimits::default(),
    );
    assert_eq!(results[0].status, DocStatus::Failed);
    assert_eq!(results[0].diagnostic.as_ref().unwrap().code, "T100");
    assert_eq!(results[0].actual_output.as_deref(), Some("42\n"));
    let trap = "```khan\nfn main() { 1 0 / drop }\n```\n\n```output\n```\n";
    let results = run_doc_examples(&extract_doc_examples(trap).unwrap(), &RunLimits::default());
    assert_eq!(results[0].status, DocStatus::Failed);
    assert_eq!(results[0].diagnostic.as_ref().unwrap().code, "R001");
}
#[test]
fn doc_extraction_ignores_examples_displayed_inside_other_fences() {
    let displayed = "````markdown\n```khan\nfn main() {}\n```\n````\n";
    assert!(extract_doc_examples(displayed).unwrap().is_empty());
    assert!(
        extract_doc_examples("```khanx\nnot khan\n```\n")
            .unwrap()
            .is_empty()
    );
}
#[test]
fn declared_modes_profiles_and_reasons_are_executed_or_reported() {
    let markdown = concat!(
        "```khan check\nfn square(x i64) -> i64 { x x * }\n```\n\n",
        "```khan nonexec reason=\"needs a two-file package\"\nmodule app;\n```\n\n",
        "```khan profile=returned-loans-experiment-0\n",
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }\n",
        "fn main() effects [allocation trap host-io] {\n    1 buffer.new let b\n    b 0 7 buffer.set\n",
        "    b view let v\n    v 0 buffer.get println\n    v drop\n}\n```\n\n```output\n7\n```\n",
    );
    let examples = extract_doc_examples(markdown).unwrap();
    assert_eq!(examples.len(), 3);
    assert_eq!(examples[0].expectation, DocExpectation::Check);
    assert_eq!(
        examples[1].expectation,
        DocExpectation::NotExecuted("needs a two-file package".into())
    );
    assert_eq!(examples[2].profile.name(), "returned-loans-experiment-0");
    let results = run_doc_examples(&examples, &RunLimits::default());
    assert_eq!(results[0].status, DocStatus::Passed);
    assert_eq!(results[0].mode, "check");
    assert_eq!(
        results[1].status,
        DocStatus::NotExecuted("needs a two-file package".into())
    );
    assert_eq!(results[2].status, DocStatus::Passed);
    assert_eq!(results[2].mode, "run");
    // The same source is rejected under the legacy profile: the declared profile is really applied.
    let legacy = markdown.replace(" profile=returned-loans-experiment-0", "");
    let results = run_doc_examples(
        &extract_doc_examples(&legacy).unwrap(),
        &RunLimits::default(),
    );
    assert_eq!(results[2].status, DocStatus::Failed);
    assert_eq!(results[2].diagnostic.as_ref().unwrap().code, "RL002");
    // A check example that does not compile fails instead of being skipped.
    let broken = "```khan check\nfn broken( {\n```\n";
    let results = run_doc_examples(
        &extract_doc_examples(broken).unwrap(),
        &RunLimits::default(),
    );
    assert_eq!(results[0].status, DocStatus::Failed);
}
#[test]
fn malformed_fence_declarations_are_rejected_not_skipped() {
    for bad in [
        "```khan nonexec\nfn main() {}\n```\n",
        "```khan nonexec reason=\"\"\nfn main() {}\n```\n",
        "```khan check reason=\"x\"\nfn main() {}\n```\n",
        "```khan nonexec profile=legacy reason=\"x\"\nfn main() {}\n```\n",
        "```khan check run\nfn main() {}\n```\n",
        "```khan profile=no-such-profile check\nfn main() {}\n```\n",
        "```khan profile=legacy profile=legacy check\nfn main() {}\n```\n",
        "```khan skip\nfn main() {}\n```\n",
        "```khan nonexec reason=\"open\nfn main() {}\n```\n",
        "```khan check\nfn main() {}\n```\n\n```output\n```\n",
        "```khan nonexec reason=\"x\"\nfn main() {}\n```\n```output\n```\n",
    ] {
        let error = extract_doc_examples(bad).expect_err(bad);
        assert_eq!(error.code, "T020", "{bad}");
    }
}
#[test]
fn doc_page_report_counts_every_declared_example_and_fails_on_any_failure() {
    let markdown = concat!(
        "```khan\nfn main() { 42 println }\n```\n\n```output\n42\n```\n\n",
        "```khan check\nfn f() {}\n```\n\n",
        "```khan nonexec reason=\"fragment\"\nfn\n```\n",
    );
    let report = run_doc_page(markdown, &RunLimits::default()).unwrap();
    assert!(report.failure.is_none());
    assert!(
        report
            .stdout
            .contains("PASS doc-example-1 line 1 profile=legacy")
    );
    assert!(
        report
            .stdout
            .contains("CHECKED doc-example-2 line 9 profile=legacy")
    );
    assert!(
        report
            .stdout
            .contains("NOT-EXECUTED doc-example-3 line 13 profile=legacy: fragment")
    );
    assert!(report.stdout.ends_with(
        "doc examples: declared=3 run-passed=1 check-passed=1 not-executed=1 failed=0\n"
    ));
    let failing = markdown.replace("\n42\n```\n\n```khan check", "\n41\n```\n\n```khan check");
    let report = run_doc_page(&failing, &RunLimits::default()).unwrap();
    assert_eq!(report.failure.as_deref(), Some("1/3 doc examples failed"));
    assert!(report.stderr.starts_with("FAIL doc-example-1 line 1"));
    assert!(report.stdout.contains("failed=1"));
    assert_eq!(
        run_doc_page("# no examples\n", &RunLimits::default())
            .unwrap_err()
            .code,
        "T020"
    );
}
#[test]
fn every_language_profile_name_round_trips() {
    for name in [
        "legacy",
        "row-effects-experiment-0",
        "annotated-generics-experiment-0",
        "data-types-experiment-0",
        "text-bytes-experiment-0",
        "active-variants-reference-v1",
        "text-variants-experiment-0",
        "text-views-experiment-0",
        "text-views-variants-experiment-0",
        "returned-loans-experiment-0",
        "shared-ownership-experiment-0",
        "cpu-concurrency-experiment-0",
    ] {
        assert_eq!(profile_from_name(name).unwrap().name(), name);
    }
    assert!(profile_from_name("Legacy").is_none());
}
