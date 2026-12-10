use khan::{
    check::LanguageProfile,
    repl::{Repl, ReplLimits, Scalar, serve_with_profile},
};
use std::io::Cursor;

#[test]
fn source_templates_survive_replacement_and_each_generation_has_fresh_provenance() {
    let mut repl = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let template = "word choice generic [T] where [T Copy] [T T -- T] effects []{drop}";
    repl.submit("template.kh", template).unwrap();
    repl.submit(
        "caller.kh",
        "fn answer()->i64 effects []{40 42 generic.call choice [i64]}",
    )
    .unwrap();
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(40)]
    );
    let before = repl.checked_program().unwrap().generics().unwrap().clone();
    let generated = before.instances()[0].symbol().to_owned();
    assert!(repl.run("choice", vec![], &mut Vec::new()).is_err());
    assert!(
        repl.run(
            &generated,
            vec![Scalar::I64(1), Scalar::I64(2)],
            &mut Vec::new()
        )
        .is_err()
    );
    repl.submit(
        "edit.kh",
        "word choice generic [T] where [T Copy] [T T -- T] effects []{swap drop}",
    )
    .unwrap();
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(42)]
    );
    let after = repl.checked_program().unwrap().generics().unwrap();
    assert_ne!(before.source_sha256(), after.source_sha256());
    assert_eq!(after.templates().len(), 1);
    assert_eq!(after.instances().len(), 1);
    assert!(repl.source().unwrap().contains("word choice generic"));
    assert!(!repl.source().unwrap().contains(&generated));
    let saved = repl.checked_program().unwrap().clone();
    let saved_source = repl.source().unwrap().to_owned();
    let error = repl
        .submit(
            "invalid.kh",
            "word choice generic [T] where [T Copy] [T T -- T] effects []{+}",
        )
        .unwrap_err();
    assert_eq!(error.source_name, "invalid.kh");
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.source(), Some(saved_source.as_str()));
    assert_eq!(repl.generation(), Some(3));
    assert_eq!(
        repl.profile(),
        LanguageProfile::AnnotatedGenericsExperiment0
    );
}

#[test]
fn stream_selects_row_profile_but_legacy_stays_the_default() {
    let input = b"word id infer {dup drop}\nfn answer()->i64 effects []{42 id}\n:commit\n:run answer\n:reset\n:quit\n";
    let mut output = Vec::new();
    let report = serve_with_profile(
        &mut Cursor::new(input),
        &mut output,
        ReplLimits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert_eq!(report.stats.generations, 1);
    assert_eq!(report.diagnostics, 0);
    assert!(String::from_utf8(output).unwrap().contains("=> 42i64"));
    let mut legacy = Repl::new(ReplLimits::default()).unwrap();
    assert_eq!(legacy.profile(), LanguageProfile::Legacy);
    assert!(legacy.submit("row.kh", "word id infer {dup drop}").is_err());
}

#[test]
fn failed_compilation_reservations_and_reset_do_not_replenish_cumulative_source_budget() {
    let limits = ReplLimits {
        max_session_generation_bytes: 24,
        ..Default::default()
    };
    let mut repl = Repl::with_profile(limits, LanguageProfile::RowEffectsExperiment0).unwrap();
    repl.submit("one.kh", "fn f(){}").unwrap();
    let saved = repl.checked_program().unwrap().clone();
    assert!(repl.submit("bad.kh", "fn f(){true}").is_err());
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.stats().charged_generation_bytes, 22);
    repl.reset().unwrap();
    let error = repl.submit("two.kh", "fn f(){}").unwrap_err();
    assert_eq!(error.diagnostic.code, "Q100");
    assert!(error.terminal());
    assert!(repl.checked_program().is_none());
    assert_eq!(repl.stats().charged_generation_bytes, 22);
}

#[test]
fn retained_unused_templates_recheck_helpers_and_preserve_original_diagnostic_spans() {
    let mut repl = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    repl.submit("helper.kh", "fn helper()->i64 effects []{1}")
        .unwrap();
    let source = "# original comment\nword unused generic [T] where [T Copy] [T -- T] effects []{helper 1 + drop}\nfn answer()->i64 effects []{42}";
    repl.submit("template.kh", source).unwrap();
    let saved = repl.checked_program().unwrap().clone();
    let err = repl
        .submit("helper-edit.kh", "fn helper()->bool effects []{true}")
        .unwrap_err();
    assert_eq!(err.source_name, "template.kh");
    assert_eq!(err.line, 2);
    let plus = source.find('+').unwrap();
    assert_eq!(err.diagnostic.span, khan::Span::new(plus, plus + 1));
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(42)]
    );
    assert_eq!(
        repl.checked_program()
            .unwrap()
            .generics()
            .unwrap()
            .instances()
            .len(),
        0
    );
}

#[test]
fn generic_call_type_errors_map_to_retained_original_call_chunks() {
    let mut repl = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    repl.submit(
        "template.kh",
        "word choose generic [T] where [T Copy] [T T -- T] effects []{drop}",
    )
    .unwrap();
    let caller = "\nfn answer()->i64 effects []{1 2 generic.call choose [i64]}";
    repl.submit("caller.kh", caller).unwrap();
    let saved = repl.checked_program().unwrap().clone();
    let err = repl
        .submit(
            "edit.kh",
            "word choose generic [T] where [T Copy] [T T -- bool] effects []{drop drop true}",
        )
        .unwrap_err();
    assert_eq!(err.source_name, "caller.kh");
    assert_eq!(err.line, 2);
    assert!(err.diagnostic.span.start < caller.len());
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(1)]
    );
}

#[test]
fn row_generations_validate_dead_owners_without_executing_dead_effects() {
    use khan::effects::Effect;
    let mut repl = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let source = "fn stop() effects [allocation trap]{1 buffer.new let b trap b buffer.len println}\nfn answer()->i64 effects []{42}";
    repl.submit("stop.kh", source).unwrap();
    let saved = repl.checked_program().unwrap().clone();
    assert!(
        !saved.effects().unwrap().functions["stop"]
            .body
            .contains(Effect::HostIo)
    );
    let mut output = Vec::new();
    let err = repl.run("stop", vec![], &mut output).unwrap_err();
    assert_eq!(err.diagnostic.code, "R012");
    assert!(output.is_empty());
    let err = repl.submit("invalid.kh", "fn stop() effects [allocation trap]{1 buffer.new let b b buffer.drop trap b buffer.len drop}").unwrap_err();
    assert_eq!(err.diagnostic.code, "E0300");
    assert!(err.diagnostic.message.contains("O100"), "{err}");
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(
        repl.run("answer", vec![], &mut output).unwrap().values,
        [Scalar::I64(42)]
    );
    assert!(output.is_empty());
}

#[test]
fn profile_reset_cannot_switch_syntax_or_replenish_generation_numbers() {
    let mut row = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    row.submit("row.kh", "fn main() effects []{}").unwrap();
    row.reset().unwrap();
    assert!(
        row.submit(
            "generic.kh",
            "word id generic [T] where [T Copy] [T -- T] effects []{}"
        )
        .is_err()
    );
    assert_eq!(row.profile(), LanguageProfile::RowEffectsExperiment0);
    assert_eq!(
        row.submit("row-again.kh", "fn main() effects []{}")
            .unwrap(),
        2
    );
    assert!(row.checked_program().unwrap().generics().is_none());
}

#[test]
fn generation_size_and_declaration_caps_keep_previous_source_and_certificate() {
    let limits = ReplLimits {
        max_generation_bytes: 28,
        frontend: khan::Limits {
            max_functions: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut repl =
        Repl::with_profile(limits, LanguageProfile::AnnotatedGenericsExperiment0).unwrap();
    repl.submit("one.kh", "fn f() effects []{}").unwrap();
    let saved = repl.checked_program().unwrap().clone();
    let saved_source = repl.source().unwrap().to_owned();
    let charged = repl.stats().charged_generation_bytes;
    assert_eq!(
        repl.submit("size.kh", "fn g() effects []{}")
            .unwrap_err()
            .diagnostic
            .code,
        "Q100"
    );
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.source(), Some(saved_source.as_str()));
    assert_eq!(repl.stats().charged_generation_bytes, charged);
    assert_eq!(
        repl.submit("count.kh", "fn g(){} fn h(){}")
            .unwrap_err()
            .diagnostic
            .code,
        "Q100"
    );
    assert_eq!(repl.checked_program().unwrap(), &saved);
}

#[test]
fn generic_stream_reports_original_physical_lines_and_rejects_argument_execution() {
    let input = b"word id generic [T] where [T Copy] [T -- T] effects []{}\nfn answer()->i64 effects []{42 generic.call id [i64]}\n:commit\nfn answer()->i64 effects []{true generic.call id [i64]}\n:commit\n:run answer\n:run id 42\n:run answer answer\n:quit\n";
    let mut output = Vec::new();
    let report = serve_with_profile(
        &mut Cursor::new(input),
        &mut output,
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("<repl-input>:4:"), "{text}");
    assert!(text.contains("=> 42i64"));
    assert_eq!(report.stats.generations, 1);
    assert_eq!(report.diagnostics, 3);
}

#[test]
fn generic_scalar_arguments_results_and_runtime_spans_use_the_selected_generation() {
    let mut repl = Repl::with_profile(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let original = "# template source\nword duplicate generic [T] where [T Copy] [T -- T T] effects []{dup}\nword divide generic [T] where [T Numeric] [T T -- T] effects [trap]{/}";
    repl.submit("templates.kh", original).unwrap();
    repl.submit("entries.kh", "fn booleans(x bool)->(bool,bool) effects []{x generic.call duplicate [bool]} fn integers(x i32)->(i32,i32) effects []{x generic.call duplicate [i32]} fn broken()->i64 effects [trap]{1 0 generic.call divide [i64]}").unwrap();
    let mut output = Vec::new();
    assert_eq!(
        repl.run("booleans", vec![Scalar::Bool(true)], &mut output)
            .unwrap()
            .values,
        [Scalar::Bool(true), Scalar::Bool(true)]
    );
    assert_eq!(
        repl.run("integers", vec![Scalar::I32(42)], &mut output)
            .unwrap()
            .values,
        [Scalar::I32(42), Scalar::I32(42)]
    );
    assert_eq!(
        repl.run("integers", vec![Scalar::I64(42)], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "Q101"
    );
    let error = repl.run("broken", vec![], &mut output).unwrap_err();
    assert_eq!(error.diagnostic.code, "R001");
    assert_eq!(error.source_name, "templates.kh");
    assert_eq!(error.line, 3);
    let slash = original.find('/').unwrap();
    assert_eq!(error.diagnostic.span, khan::Span::new(slash, slash + 1));
    assert_eq!(
        repl.checked_program()
            .unwrap()
            .generics()
            .unwrap()
            .instances()
            .len(),
        3
    );
    assert!(output.is_empty());
}
