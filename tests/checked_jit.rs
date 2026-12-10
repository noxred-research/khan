use khan::{
    compile,
    eval::{RunLimits, Value},
    jit::ScalarJit,
};

#[test]
fn actual_orc_uniform_abi_returns_all_scalar_bits_and_multiple_values() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let program =
        compile("fn mix(a i32,b i64,c bool,d f32,e f64)->(i32,i64,bool,f32,f64){a b c d e}")
            .unwrap();
    let function = jit.compile(&program, "mix").unwrap();
    let arguments = [
        Value::I32(-7),
        Value::I64(i64::MIN),
        Value::Bool(true),
        Value::F32(-0.0),
        Value::F64(f64::from_bits(1)),
    ];
    let result = function.run(&arguments, &RunLimits::default()).unwrap();
    assert_eq!(&result.values[..3], &arguments[..3]);
    assert!(matches!(result.values[3],Value::F32(v) if v.to_bits()==(-0.0f32).to_bits()));
    assert!(matches!(result.values[4],Value::F64(v) if v.to_bits()==1));
    assert_eq!(result.live_buffer_bytes, 0);
}

#[test]
fn native_errors_return_and_next_actual_call_succeeds() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let bad = jit
        .compile(
            &compile("fn divide(a i64,b i64)->i64{a b /}").unwrap(),
            "divide",
        )
        .unwrap();
    let failure = bad
        .run(&[Value::I64(7), Value::I64(0)], &RunLimits::default())
        .unwrap_err();
    assert_eq!(failure.diagnostic.code, "R001");
    assert_eq!(failure.live_buffer_bytes, 0);
    assert_eq!(
        bad.run(&[Value::I64(84), Value::I64(2)], &RunLimits::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
}

#[test]
fn actual_buffers_are_invocation_local_and_cleaned_after_trap() {
    use khan::{check::LanguageProfile, compile_with_profile};
    let program=compile_with_profile("fn main() effects [allocation host-io trap]{2 buffer.new let b b 0 17 buffer.set b 0 buffer.get println trap}",&Default::default(),LanguageProfile::RowEffectsExperiment0).unwrap();
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let function = jit.compile(&program, "main").unwrap();
    for _ in 0..2 {
        let failure = function.run(&[], &RunLimits::default()).unwrap_err();
        assert_eq!(failure.diagnostic.code, "R012");
        assert_eq!(failure.output, "17\n");
        assert_eq!(failure.live_buffer_bytes, 0);
        assert_eq!(failure.released_bytes, [16]);
    }
}

#[test]
fn package_entry_guards_localize_root_after_an_unrelated_library() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let library = format!(
        "module library; {} fn helper(){{}}",
        "# padding\n".repeat(40)
    );
    let root = "module root; pub fn answer()->i64{42} fn hidden()->i64{7} fn main(){}";
    let sources = [
        ModuleSource {
            id: "a-library".into(),
            name: "library".into(),
            text: library,
            imports: Default::default(),
        },
        ModuleSource {
            id: "z-root".into(),
            name: "root".into(),
            text: root.into(),
            imports: Default::default(),
        },
    ];
    let package = compile_package("z-root", &sources, &ModuleLimits::default()).unwrap();
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    assert!(jit.compile_package(&package, "hidden").is_err());
    assert!(jit.compile(package.program(), "answer").is_err());
    let function = jit.compile_package(&package, "answer").unwrap();
    let limits = RunLimits {
        max_call_depth: 0,
        ..Default::default()
    };
    let failure = function.run(&[], &limits).unwrap_err();
    assert_eq!(failure.diagnostic.code, "R101");
    assert_eq!(failure.source_id.as_deref(), Some("z-root"));
    assert_eq!(
        failure.diagnostic.span,
        package
            .symbols()
            .iter()
            .find(|s| s.name == "answer" && s.source_id == "z-root")
            .unwrap()
            .span
    );
}

#[test]
fn actual_native_branches_loop_phis_and_calls_agree_with_reference() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (source, name, args) in [
        (
            "fn choose(flag bool,x i64)->i64{flag if{x 2 *}else{x 3 +}}",
            "choose",
            vec![Value::Bool(true), Value::I64(21)],
        ),
        (
            "fn sum(n i64)->i64{0 0 while{dup n <}{dup rot + swap 1 +}drop}",
            "sum",
            vec![Value::I64(5)],
        ),
        (
            "fn countdown(n i64)->i64{n 0 == if{42}else{n 1 - countdown}}",
            "countdown",
            vec![Value::I64(5)],
        ),
    ] {
        let checked = compile(source).unwrap();
        let expected =
            khan::eval::execute(&checked, name, args.clone(), &Default::default()).unwrap();
        let actual = jit
            .compile(&checked, name)
            .unwrap()
            .run(&args, &Default::default())
            .unwrap();
        assert_eq!(actual.values, expected.values);
        assert_eq!(actual.output, expected.output);
    }
}

#[test]
fn actual_native_guards_preserve_codes_and_remain_callable_after_failure() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    for (source, args, code) in [
        (
            "fn bad(a i64,b i64)->i64{a b /}",
            vec![Value::I64(i64::MIN), Value::I64(-1)],
            "R002",
        ),
        (
            "fn bad(a i32,b i32)->i32{a b %}",
            vec![Value::I32(1), Value::I32(0)],
            "R001",
        ),
        (
            "fn bad(a i32,b i32)->i32{a b <<}",
            vec![Value::I32(1), Value::I32(-1)],
            "R003",
        ),
        (
            "fn bad(a i64,b i64)->i64{a b >>}",
            vec![Value::I64(1), Value::I64(64)],
            "R003",
        ),
        (
            "fn bad(x f64)->i64{x i64.cast}",
            vec![Value::F64(f64::NAN)],
            "R004",
        ),
        (
            "fn bad(x i64)->i32{x i32.cast}",
            vec![Value::I64(i64::MAX)],
            "R004",
        ),
    ] {
        let checked = compile(source).unwrap();
        let function = jit.compile(&checked, "bad").unwrap();
        for _ in 0..2 {
            let failure = function.run(&args, &Default::default()).unwrap_err();
            assert_eq!(failure.diagnostic.code, code);
            assert_eq!(failure.live_buffer_bytes, 0);
        }
    }
    let converted = jit
        .compile(
            &compile("fn convert(x f64)->i32{x i32.cast}").unwrap(),
            "convert",
        )
        .unwrap();
    assert_eq!(
        converted
            .run(&[Value::F64(-2147483648.9)], &Default::default())
            .unwrap()
            .values,
        [Value::I32(i32::MIN)]
    );
}

#[test]
fn complete_owned_buffer_example_executes_through_actual_native_callbacks() {
    let checked = compile(include_str!("../examples/buffers.kh")).unwrap();
    let expected = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let function = jit.compile(&checked, "main").unwrap();
    for _ in 0..2 {
        let result = function.run(&[], &Default::default()).unwrap();
        assert_eq!(result.output, expected.output);
        assert_eq!(result.live_buffer_handles, 0);
        assert_eq!(result.released_bytes, [32]);
    }
}

#[test]
fn actual_generics_and_inferred_source_entries_use_shared_generation_code() {
    use khan::{check::LanguageProfile, compile_with_profile};
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let checked = compile_with_profile(
        "word twice infer{dup +} fn main()->i64 effects []{21 twice}",
        &Default::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert_eq!(
        jit.compile(&checked, "twice")
            .unwrap()
            .run(&[Value::I64(21)], &Default::default())
            .unwrap()
            .values,
        [Value::I64(42)]
    );
    let checked=compile_with_profile("word double generic[T] where[T Numeric][T -- T] effects []{dup +} fn answer(x i32)->i32 effects []{x generic.call double[i32]}",&Default::default(),LanguageProfile::AnnotatedGenericsExperiment0).unwrap();
    let generation = jit.compile_generation(&checked).unwrap();
    assert_eq!(
        generation
            .function("answer")
            .unwrap()
            .run(&[Value::I32(21)], &Default::default())
            .unwrap()
            .values,
        [Value::I32(42)]
    );
    for instance in checked.generics().unwrap().instances() {
        assert!(generation.function(instance.symbol()).is_err());
        assert!(jit.compile(&checked, instance.symbol()).is_err());
    }
}

#[test]
fn native_loop_and_recursion_stop_at_explicit_limits() {
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let looped = jit
        .compile(&compile("fn forever(){while{true}{}}").unwrap(), "forever")
        .unwrap();
    assert_eq!(
        looped
            .run(
                &[],
                &RunLimits {
                    max_steps: 20,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .diagnostic
            .code,
        "R100"
    );
    let recursive = jit
        .compile(&compile("fn recursive(){recursive}").unwrap(), "recursive")
        .unwrap();
    assert_eq!(
        recursive
            .run(
                &[],
                &RunLimits {
                    max_call_depth: 4,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .diagnostic
            .code,
        "R101"
    );
}

#[test]
fn native_non_send_writer_stays_on_callers_thread_and_failures_stop_effects() {
    use std::{cell::RefCell, io, rc::Rc};
    struct Writer {
        bytes: Rc<RefCell<Vec<u8>>>,
        thread: std::thread::ThreadId,
        left: usize,
    }
    impl io::Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert_eq!(std::thread::current().id(), self.thread);
            if self.left == 0 {
                return Err(io::Error::other("fault"));
            }
            let count = bytes.len().min(self.left);
            self.bytes.borrow_mut().extend_from_slice(&bytes[..count]);
            self.left -= count;
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let jit = ScalarJit::load_pinned_local_llvm().unwrap();
    let function = jit
        .compile(
            &compile("fn main(){17 println 99 println}").unwrap(),
            "main",
        )
        .unwrap();
    let bytes = Rc::new(RefCell::new(Vec::new()));
    let mut writer = Writer {
        bytes: bytes.clone(),
        thread: std::thread::current().id(),
        left: 2,
    };
    let failure = function
        .run_with_writer(&[], &Default::default(), &mut writer)
        .unwrap_err();
    assert_eq!(failure.diagnostic.code, "R104");
    assert_eq!(&*bytes.borrow(), b"17");
    assert!(failure.output.is_empty());
    let result = function.run(&[], &Default::default()).unwrap();
    assert_eq!(result.output, "17\n99\n");
}
