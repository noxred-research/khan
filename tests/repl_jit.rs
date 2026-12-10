use khan::{
    check::LanguageProfile,
    eval::{RunLimits, Value},
    repl::{ExecutionBackend, Repl, ReplLimits, Scalar, serve_with_backend},
};
use std::io::Cursor;

fn native(limits: ReplLimits, profile: LanguageProfile) -> Repl {
    Repl::with_backend(limits, profile, ExecutionBackend::ExperimentalLlvmOrc).unwrap()
}

#[test]
fn native_generation_replacement_and_reset_keep_retained_code_owned() {
    let mut repl = native(ReplLimits::default(), LanguageProfile::Legacy);
    assert_eq!(repl.backend(), ExecutionBackend::ExperimentalLlvmOrc);
    repl.submit("old.kh", "fn answer()->i64{42}").unwrap();
    let old = repl.native_handle("answer").unwrap();
    repl.submit("new.kh", "fn answer()->i64{7}").unwrap();
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(7)]
    );
    assert_eq!(
        old.run(&[], &RunLimits::default()).unwrap().values,
        [Value::I64(42)]
    );
    repl.reset().unwrap();
    assert_eq!(
        old.run(&[], &RunLimits::default()).unwrap().values,
        [Value::I64(42)]
    );
    assert_eq!(repl.backend(), ExecutionBackend::ExperimentalLlvmOrc);
    assert_eq!(
        Repl::new(ReplLimits::default()).unwrap().backend(),
        ExecutionBackend::Reference
    );
}

#[test]
fn native_stream_runs_typed_arguments_and_recovers_after_runtime_trap() {
    let input = b"fn add(a i32,b i32)->i32{a b +}\nfn bad(){17 println 1 0 / drop}\n:commit\n:run add 20i32 22i32\n:run bad\n:run add 3i32 4i32\n:quit\n";
    let mut output = Vec::new();
    let report = serve_with_backend(
        &mut Cursor::new(input),
        &mut output,
        ReplLimits::default(),
        LanguageProfile::Legacy,
        ExecutionBackend::ExperimentalLlvmOrc,
    )
    .unwrap();
    assert_eq!(report.diagnostics, 1);
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("=> 42i32"));
    assert!(output.contains("17\n<repl-input>:2:"), "{output}");
    assert!(output.contains("R001"));
    assert!(output.contains("=> 7i32"));
}

#[test]
fn all_native_entries_commit_together_and_foreign_edits_roll_back_source_and_code() {
    let mut repl = native(ReplLimits::default(), LanguageProfile::Legacy);
    repl.submit("good.kh", "fn answer()->i64{42}\nfn helper()->i64{7}")
        .unwrap();
    assert_eq!(
        repl.live_native_generations(),
        1,
        "one engine owns the whole source candidate"
    );
    let saved = repl.checked_program().unwrap().clone();
    let source = repl.source().unwrap().to_owned();
    let error = repl
        .submit(
            "unsupported.kh",
            "extern c fn foreign()->i64; fn answer()->i64{unsafe.call foreign}",
        )
        .unwrap_err();
    assert_eq!(error.source_name, "unsupported.kh");
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.source(), Some(source.as_str()));
    assert_eq!(repl.generation(), Some(1));
    assert_eq!(repl.live_native_generations(), 1);
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(42)]
    );
    assert_eq!(
        repl.run("helper", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(7)]
    );
}

#[test]
fn unused_native_metadata_failure_and_resource_boundaries_do_not_replace_good_code() {
    let mut repl = native(ReplLimits::default(), LanguageProfile::Legacy);
    repl.submit("good.kh", "fn answer()->i64{42}").unwrap();
    let saved = repl.checked_program().unwrap().clone();
    let overlong = "x".repeat(129);
    let failure = repl
        .submit("unused.kh", &format!("fn {overlong}(){{}}"))
        .unwrap_err();
    assert!(
        failure.diagnostic.message.contains("allowance"),
        "{failure}"
    );
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.live_native_generations(), 1);
    assert_eq!(
        repl.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(42)]
    );
    repl.submit("resources.kh", "fn make()->Buffer<i64>{1 buffer.new}")
        .unwrap();
    assert_eq!(
        repl.run("make", vec![], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "Q101"
    );
    assert!(repl.native_handle("make").is_err());
    assert!(repl.take_native_cleanup_diagnostics().is_empty());
}

#[test]
fn retained_generation_quota_is_not_replenished_by_reset() {
    let mut repl = native(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    );
    let mut retained = Vec::new();
    for value in 0..8 {
        repl.submit(
            "next.kh",
            &format!("fn answer()->i64 effects []{{{value}}}"),
        )
        .unwrap();
        retained.push(repl.native_handle("answer").unwrap());
    }
    let saved = repl.checked_program().unwrap().clone();
    let failed = repl
        .submit("over-quota.kh", "fn answer()->i64 effects []{100}")
        .unwrap_err();
    assert!(
        failed.diagnostic.message.contains("generation limit"),
        "{failed}"
    );
    assert_eq!(repl.checked_program().unwrap(), &saved);
    assert_eq!(repl.generation(), Some(8));
    repl.reset().unwrap();
    assert_eq!(repl.live_native_generations(), 8);
    repl.submit(
        "template-only.kh",
        "word id generic [T] where [T Copy] [T -- T] effects []{dup drop}",
    )
    .unwrap();
    assert_eq!(repl.live_native_generations(), 8);
    let template = repl.checked_program().unwrap().clone();
    let source = repl.source().unwrap().to_owned();
    assert!(
        repl.submit("still-over.kh", "fn answer()->i64 effects []{200}")
            .is_err()
    );
    assert_eq!(repl.checked_program().unwrap(), &template);
    assert_eq!(repl.source(), Some(source.as_str()));
    assert!(repl.native_handle("id").is_err());
    for (value, handle) in retained.iter().enumerate() {
        assert_eq!(
            handle.run(&[], &RunLimits::default()).unwrap().values,
            [Value::I64(value as i64)]
        );
    }
    retained.pop();
    repl.submit("available.kh", "fn answer()->i64 effects []{42}")
        .unwrap();
    assert_eq!(repl.live_native_generations(), 8);
}

#[test]
fn native_profile_templates_and_source_guards_survive_reset() {
    let mut row = native(
        ReplLimits::default(),
        LanguageProfile::RowEffectsExperiment0,
    );
    row.submit(
        "row.kh",
        "word id infer {dup drop}\nfn answer()->i64 effects []{42 id}",
    )
    .unwrap();
    assert_eq!(
        row.run("answer", vec![], &mut Vec::new()).unwrap().values,
        [Scalar::I64(42)]
    );
    row.reset().unwrap();
    assert_eq!(row.profile(), LanguageProfile::RowEffectsExperiment0);

    let mut generic = native(
        ReplLimits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    );
    generic
        .submit(
            "template.kh",
            "word id generic [T] where [T Copy] [T -- T] effects []{dup drop}",
        )
        .unwrap();
    assert_eq!(
        generic.live_native_generations(),
        0,
        "a source-only template needs no native engine"
    );
    assert!(generic.native_handle("id").is_err());
    generic
        .submit(
            "caller.kh",
            "fn answer()->i64 effects []{42 generic.call id [i64]}",
        )
        .unwrap();
    assert_eq!(
        generic
            .run("answer", vec![], &mut Vec::new())
            .unwrap()
            .values,
        [Scalar::I64(42)]
    );
    let symbol = generic
        .checked_program()
        .unwrap()
        .generics()
        .unwrap()
        .instances()[0]
        .symbol()
        .to_owned();
    assert_eq!(
        generic
            .run(&symbol, vec![Scalar::I64(42)], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "Q101"
    );
    assert_eq!(
        generic
            .native_handle(&symbol)
            .err()
            .unwrap()
            .diagnostic
            .code,
        "Q101"
    );
    let saved = generic.checked_program().unwrap().clone();
    assert!(
        generic
            .submit(
                "bad-template.kh",
                "word unused generic [T] where [T Copy] [T -- T] effects []{+}"
            )
            .is_err()
    );
    assert_eq!(generic.checked_program().unwrap(), &saved);
}

#[test]
fn native_buffer_traps_keep_streamed_prefix_and_invocations_have_fresh_heaps() {
    let mut repl = native(
        ReplLimits::default(),
        LanguageProfile::RowEffectsExperiment0,
    );
    let source = "fn bad() effects [allocation host-io trap]{2 buffer.new let b b 0 17 buffer.set b 0 buffer.get println trap}\nfn fresh()->i64 effects [allocation trap]{2 buffer.new let b b buffer.len}";
    repl.submit("buffer.kh", source).unwrap();
    let handle = repl.native_handle("bad").unwrap();
    let mut output = Vec::new();
    for _ in 0..2 {
        let failure = repl.run("bad", vec![], &mut output).unwrap_err();
        assert_eq!(failure.diagnostic.code, "R012");
        assert_eq!(failure.source_name, "buffer.kh");
        let start = source.find(" trap}").unwrap() + 1;
        assert_eq!(failure.diagnostic.span, khan::Span::new(start, start + 4));
        assert_eq!(
            repl.run("fresh", vec![], &mut output).unwrap().values,
            [Scalar::I64(2)]
        );
    }
    assert_eq!(output, b"17\n17\n");
    let failure = handle.run(&[], &RunLimits::default()).unwrap_err();
    assert_eq!(failure.released_bytes, [16]);
    assert_eq!(failure.live_buffer_bytes, 0);
    assert_eq!(failure.live_buffer_handles, 0);
}

#[test]
fn native_loop_fuel_and_recursive_call_depth_return_errors_without_replenishment() {
    let limits = ReplLimits {
        runtime: RunLimits {
            max_steps: 20,
            max_call_depth: 3,
            ..Default::default()
        },
        max_session_steps: 40,
        ..Default::default()
    };
    let mut repl = native(limits, LanguageProfile::Legacy);
    repl.submit("loop.kh", "fn forever(){while{true}{}}")
        .unwrap();
    assert_eq!(
        repl.run("forever", vec![], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "R100"
    );
    repl.reset().unwrap();
    repl.submit("again.kh", "fn forever(){while{true}{}}")
        .unwrap();
    assert_eq!(
        repl.run("forever", vec![], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "R100"
    );
    assert_eq!(repl.stats().charged_steps, 40);
    assert_eq!(
        repl.run("forever", vec![], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "Q100"
    );

    let limits = ReplLimits {
        runtime: RunLimits {
            max_call_depth: 3,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut recursive = native(limits, LanguageProfile::Legacy);
    recursive
        .submit("recursive.kh", "fn recur(){recur}\nfn answer()->i64{42}")
        .unwrap();
    assert_eq!(
        recursive
            .run("recur", vec![], &mut Vec::new())
            .unwrap_err()
            .diagnostic
            .code,
        "R101"
    );
    assert_eq!(
        recursive
            .run("answer", vec![], &mut Vec::new())
            .unwrap()
            .values,
        [Scalar::I64(42)]
    );
}

#[test]
fn native_output_uses_non_send_host_writer_and_io_failure_is_terminal() {
    use std::{
        cell::RefCell,
        io::{self, Write},
        rc::Rc,
    };
    struct LocalWriter(Rc<RefCell<Vec<u8>>>);
    impl Write for LocalWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut repl = native(ReplLimits::default(), LanguageProfile::Legacy);
    repl.submit("print.kh", "fn main(){17 println}").unwrap();
    let output = Rc::new(RefCell::new(Vec::new()));
    repl.run("main", vec![], &mut LocalWriter(output.clone()))
        .unwrap();
    assert_eq!(&*output.borrow(), b"17\n");
    let limits = ReplLimits {
        max_session_output_bytes: 2,
        ..Default::default()
    };
    let mut bounded = native(limits, LanguageProfile::Legacy);
    bounded.submit("print.kh", "fn main(){17 println}").unwrap();
    let failure = bounded
        .run("main", vec![], &mut LocalWriter(output))
        .unwrap_err();
    assert_eq!(failure.diagnostic.code, "R102");
    assert!(!failure.terminal());
    assert!(bounded.stats().charged_steps > 0);
    struct FailedWriter;
    impl Write for FailedWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("injected host I/O failure"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let failure = repl.run("main", vec![], &mut FailedWriter).unwrap_err();
    assert_eq!(failure.diagnostic.code, "R104");
    assert!(failure.terminal());
}
