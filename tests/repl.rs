use khan::repl::{Repl, ReplLimits, Scalar, StopReason, serve};
use std::io::Cursor;

#[test]
fn raw_diagnostic_spans_refer_to_original_chunks_after_recomposition() {
    let mut repl = Repl::new(ReplLimits::default()).unwrap();
    let source = "fn value()->i64{40}\nfn answer()->i64{value 2 +}\nfn trap(){1 0 / drop}";
    repl.submit("original.kh", source).unwrap();
    repl.submit("replacement.kh", "fn value()->i64{123456789}")
        .unwrap();
    let trap = repl.run("trap", vec![], &mut Vec::new()).unwrap_err();
    let slash = source.find('/').unwrap();
    assert_eq!(trap.source_name, "original.kh");
    assert_eq!(
        trap.diagnostic.span,
        khan::source::Span::new(slash, slash + 1)
    );
    let error = repl
        .submit("invalid-edit.kh", "fn value()->bool{true}")
        .unwrap_err();
    let plus = source.find('+').unwrap();
    assert_eq!(error.source_name, "original.kh");
    assert_eq!(
        error.diagnostic.span,
        khan::source::Span::new(plus, plus + 1)
    );
    let invalid = "fn untouched(){}\nfn bad(){1 true + drop}";
    let error = repl.submit("invalid-chunk.kh", invalid).unwrap_err();
    let plus = invalid.find('+').unwrap();
    assert_eq!(error.source_name, "invalid-chunk.kh");
    assert_eq!(
        error.diagnostic.span,
        khan::source::Span::new(plus, plus + 1)
    );
}

#[test]
fn transactional_redefinition_rechecks_retained_callers_and_preserves_origins() {
    let mut repl = Repl::new(ReplLimits::default()).unwrap();
    assert_eq!(
        repl.submit(
            "math.kh",
            "fn value()->i64{40}\nfn answer()->i64{value 2 +}"
        )
        .unwrap(),
        1
    );
    let mut output = Vec::new();
    assert_eq!(
        repl.run("answer", vec![], &mut output).unwrap().values,
        vec![Scalar::I64(42)]
    );
    let error = repl
        .submit("edit.kh", "fn value()->bool{true}")
        .unwrap_err();
    assert_eq!(error.source_name, "math.kh");
    assert_eq!(error.line, 2);
    assert_eq!(repl.generation(), Some(1));
    assert_eq!(
        repl.run("answer", vec![], &mut output).unwrap().values,
        vec![Scalar::I64(42)]
    );
    assert_eq!(repl.submit("edit.kh", "fn value()->i64{5}").unwrap(), 2);
    assert_eq!(
        repl.run("answer", vec![], &mut output).unwrap().values,
        vec![Scalar::I64(7)]
    );
    assert!(repl.submit("duplicate.kh", "fn f(){} fn f(){}").is_err());
    assert_eq!(repl.generation(), Some(2));
}

#[test]
fn streaming_traps_keep_actual_prior_output_and_later_invocations_are_fresh() {
    let mut limits = ReplLimits::default();
    limits.runtime.max_heap_bytes = 16;
    let mut repl = Repl::new(limits).unwrap();
    repl.submit(
        "buffer.kh",
        "fn fresh()->i64{2 buffer.new let b b buffer.len}\nfn trap(){17 println 1 0 / drop}",
    )
    .unwrap();
    let mut output = Vec::new();
    for _ in 0..3 {
        assert_eq!(
            repl.run("fresh", vec![], &mut output).unwrap().values,
            vec![Scalar::I64(2)]
        );
    }
    assert_eq!(
        repl.run("trap", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "R001"
    );
    assert_eq!(output, b"17\n");
    assert_eq!(
        repl.run("fresh", vec![], &mut output).unwrap().values,
        vec![Scalar::I64(2)]
    );
}

#[test]
fn buffer_interfaces_and_foreign_calls_reject_before_effects() {
    let mut repl = Repl::new(ReplLimits::default()).unwrap();
    repl.submit("effects.kh","extern c fn foreign()->i64; fn foreign_run(){91 println unsafe.call foreign drop}\nfn make()->Buffer<i64>{92 println 1 buffer.new}").unwrap();
    let mut output = Vec::new();
    assert_eq!(
        repl.run("foreign_run", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "F004"
    );
    assert_eq!(
        repl.run("make", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "Q101"
    );
    assert!(output.is_empty());
}

#[test]
fn fuel_and_reset_do_not_replenish_session_budgets() {
    let mut limits = ReplLimits::default();
    limits.runtime.max_steps = 20;
    limits.max_session_steps = 40;
    let mut repl = Repl::new(limits).unwrap();
    repl.submit("loop.kh", "fn forever(){while{true}{}}")
        .unwrap();
    let mut output = Vec::new();
    assert_eq!(
        repl.run("forever", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "R100"
    );
    repl.reset().unwrap();
    repl.submit("loop.kh", "fn forever(){while{true}{}}")
        .unwrap();
    assert_eq!(
        repl.run("forever", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "R100"
    );
    assert_eq!(
        repl.run("forever", vec![], &mut output)
            .unwrap_err()
            .diagnostic
            .code,
        "Q100"
    );
    assert_eq!(repl.stats().charged_steps, 40);
}

#[test]
fn actual_interactive_stream_handles_multiline_commits_typed_args_and_recovery() {
    let input=b"fn add(x i32,y i32)->i32{\nx y +\n}\n:commit\n:run add 2i32 3i32\nfn add(x i32,y i32)->i32{true}\n:commit\n:run add 4i32 5i32\n:unknown\n:show\n:quit\n";
    let mut output = Vec::new();
    let report = serve(&mut Cursor::new(input), &mut output, ReplLimits::default()).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("=> 5i32\n"));
    assert!(output.contains("=> 9i32\n"));
    assert!(output.contains("E0206"));
    assert!(output.contains("Q101"));
    assert!(output.contains("x y +"));
    assert_eq!(report.stop, StopReason::Quit);
    assert_eq!(report.stats.generations, 1);
    assert_eq!(report.diagnostics, 2);
}

#[test]
fn eof_never_commits_pending_source_and_invalid_utf8_is_diagnosed() {
    let mut output = Vec::new();
    let report = serve(
        &mut Cursor::new(b"fn main(){}\n"),
        &mut output,
        ReplLimits::default(),
    )
    .unwrap();
    assert_eq!(report.stop, StopReason::Eof);
    assert_eq!(report.stats.generations, 0);
    assert!(String::from_utf8(output).unwrap().contains("Q102"));
    let mut output = Vec::new();
    let report = serve(
        &mut Cursor::new([0xff, b'\n']),
        &mut output,
        ReplLimits::default(),
    )
    .unwrap();
    assert_eq!(report.stats.generations, 0);
    assert!(String::from_utf8(output).unwrap().contains("Q102"));
}

#[test]
fn input_output_and_attempt_caps_are_enforced_without_replacing_good_source() {
    let limits = ReplLimits {
        max_generations: 1,
        max_commands: 3,
        ..ReplLimits::default()
    };
    let mut repl = Repl::new(limits).unwrap();
    repl.submit("ok.kh", "fn f(){}").unwrap();
    assert!(repl.submit("bad.kh", "wrong").is_err());
    assert!(repl.submit("again.kh", "fn g(){}").is_err());
    assert!(repl.reset().is_err());
    assert_eq!(repl.generation(), Some(1));
    let limits = ReplLimits {
        max_session_output_bytes: 8,
        ..ReplLimits::default()
    };
    let mut repl = Repl::new(limits).unwrap();
    repl.submit("out.kh", "fn f(){123456 println 9999 println}")
        .unwrap();
    let mut output = Vec::new();
    assert!(repl.run("f", vec![], &mut output).is_err());
    assert_eq!(output, b"123456\n");
    assert_eq!(repl.generation(), Some(1));
    let limits = ReplLimits {
        max_line_bytes: 8,
        ..ReplLimits::default()
    };
    let mut output = Vec::new();
    let report = serve(
        &mut Cursor::new(b"123456789012345\n:quit\n"),
        &mut output,
        limits,
    )
    .unwrap();
    assert!(String::from_utf8(output).unwrap().contains("Q100"));
    assert_eq!(report.stats.generations, 0);
}

#[test]
fn argument_literals_use_real_grammar_and_never_execute_words() {
    let input=b"fn identity(x i64)->i64{x}\n:commit\n:run identity 1_024i64\n:run identity identity\n:run identity 1}#\n:quit\n";
    let mut output = Vec::new();
    let report = serve(&mut Cursor::new(input), &mut output, ReplLimits::default()).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("=> 1024i64\n"));
    assert!(output.contains("Q101"));
    assert!(!output.contains("=> 1i64\n"));
    assert_eq!(report.diagnostics, 2);
}

#[test]
fn writer_failure_keeps_streamed_prefix_and_last_checked_generation() {
    struct PartialWriter(Vec<u8>);
    impl std::io::Write for PartialWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.len() == 3 {
                return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
            }
            let count = bytes.len().min(3 - self.0.len());
            self.0.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut repl = Repl::new(ReplLimits::default()).unwrap();
    repl.submit("output.kh", "fn f(){1234 println}").unwrap();
    let mut writer = PartialWriter(Vec::new());
    let error = repl.run("f", vec![], &mut writer).unwrap_err();
    assert_eq!(error.diagnostic.code, "R104");
    assert_eq!(writer.0, b"123");
    assert_eq!(repl.generation(), Some(1));
    let mut recovered = Vec::new();
    repl.run("f", vec![], &mut recovered).unwrap();
    assert_eq!(recovered, b"1234\n");
}

#[test]
fn session_input_and_generation_caps_cannot_be_replenished_by_reset() {
    let limits = ReplLimits {
        max_session_input_bytes: 24,
        ..ReplLimits::default()
    };
    let mut repl = Repl::new(limits).unwrap();
    repl.submit("one.kh", "fn f(){}").unwrap();
    repl.reset().unwrap();
    repl.submit("two.kh", "fn f(){}").unwrap();
    repl.reset().unwrap();
    assert!(repl.submit("three.kh", "fn longer(){}").is_err());
    assert_eq!(repl.stats().generations, 2);
    let mut invalid = ReplLimits::default();
    invalid.runtime.max_heap_bytes = usize::MAX;
    assert!(Repl::new(invalid).is_err());
}
