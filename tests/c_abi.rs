use khan::{
    c_abi::{Export, generate},
    compile,
};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

fn export(function: &str, symbol: &str) -> Export {
    Export {
        function: function.into(),
        symbol: symbol.into(),
    }
}

#[test]
fn selected_scalar_exports_have_matching_c_declarations_and_private_implementations() {
    let checked = compile("fn square(x i64)->i64{x x *} fn hidden()->i64{9}").unwrap();
    let generated = generate(&checked, &[export("square", "api_square")]).unwrap();
    assert!(
        generated
            .header()
            .contains("int64_t api_square(int64_t k_arg0);")
    );
    assert!(!generated.header().contains("hidden"));
    assert!(
        generated
            .llvm_ir()
            .contains("define internal i64 @khan_737175617265")
    );
    assert!(
        generated
            .llvm_ir()
            .contains("define i64 @api_square(i64 %arg0)")
    );
    assert_eq!(generated.interfaces().len(), 1);
}

fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/c-abi-tests/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
fn runtime() -> &'static PathBuf {
    static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let path = directory().join("libkhan_runtime.a");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let result = Command::new("rustc")
            .arg(root.join("runtime/native.rs"))
            .args([
                "--crate-type=staticlib",
                "--edition=2024",
                "-C",
                "panic=abort",
                "-O",
                "-o",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        path
    })
}
fn caller(source: &str, exports: &[Export], body: &str) -> Output {
    foreign_caller(source, exports, body, false)
}
fn foreign_caller(source: &str, exports: &[Export], body: &str, cpp: bool) -> Output {
    let artifact = generate(&compile(source).unwrap(), exports).unwrap();
    let dir = directory();
    fs::write(dir.join("exports.h"), artifact.header()).unwrap();
    fs::write(dir.join("library.ll"), artifact.llvm_ir()).unwrap();
    let caller_path = dir.join(if cpp { "caller.cpp" } else { "caller.c" });
    fs::write(&caller_path,format!("#include \"exports.h\"\n#include \"exports.h\"\n#include <assert.h>\n#include <stdio.h>\nint main(void){{{body}}}\n")).unwrap();
    let assemble = Command::new("llvm-as")
        .arg(dir.join("library.ll"))
        .arg("-o")
        .arg(dir.join("library.bc"))
        .output()
        .unwrap();
    assert!(
        assemble.status.success(),
        "{}",
        String::from_utf8_lossy(&assemble.stderr)
    );
    let built = Command::new(if cpp { "clang++" } else { "clang" })
        .args([
            if cpp { "-std=c++17" } else { "-std=c11" },
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O2",
            "-Wno-override-module",
        ])
        .arg(caller_path)
        .arg(dir.join("library.ll"))
        .arg(runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(dir.join("caller"))
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Command::new(dir.join("caller")).output().unwrap()
}

#[test]
fn actual_c_caller_exchanges_fixed_scalars_booleans_and_multiple_results() {
    let source = "fn square(x i64)->i64{x x *} fn both(a bool,b bool)->bool{a b and} fn mix(a i32,b i64,c f32,d f64)->(i32,i64,f32,f64,bool){a b c d true}";
    let actual = caller(
        source,
        &[
            export("square", "api_square"),
            export("both", "api_both"),
            export("mix", "api_mix"),
        ],
        "assert(api_square(-9)==81);assert(api_both(7,3)==1);assert(api_both(7,0)==0);int32_t a=0;int64_t b=0;float c=0;double d=0;uint32_t flag=0;api_mix(INT32_MIN,INT64_MAX,1.25f,-2.5,&a,&b,&c,&d,&flag);assert(a==INT32_MIN&&b==INT64_MAX&&c==1.25f&&d==-2.5&&flag==1);puts(\"c-abi-ok\");return 0;",
    );
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"c-abi-ok\n");
}

#[test]
fn null_output_rejects_before_khan_side_effects() {
    for body in [
        "uint32_t flag=0;api_pair(NULL,&flag);return 0;",
        "int64_t value=0;api_pair(&value,NULL);return 0;",
    ] {
        let actual = caller(
            "fn pair()->(i64,bool){99 println 7 true}",
            &[export("pair", "api_pair")],
            body,
        );
        assert!(!actual.status.success());
        assert!(actual.stdout.is_empty());
        assert_eq!(
            actual.stderr, b"R107: null C ABI output pointer\n",
            "{actual:?}"
        );
    }
}

#[test]
fn actual_cpp_caller_uses_c_linkage_and_internal_buffer_ownership() {
    let source = "fn identity(take b Buffer<i64>)->Buffer<i64>{b} fn value()->i64{2097152 buffer.new let b b 0 42 buffer.set b identity let owned owned 0 buffer.get} fn idle(){}";
    let actual = foreign_caller(
        source,
        &[export("value", "api_value"), export("idle", "api_idle")],
        "api_idle();for(int i=0;i<8;++i){assert(api_value()==42);}return 0;",
        true,
    );
    assert!(actual.status.success(), "{actual:?}");
    assert!(actual.stdout.is_empty());
    assert!(actual.stderr.is_empty());
}

#[test]
fn source_failure_terminates_c_caller_and_preserves_prior_output() {
    let actual = caller(
        "fn fail(x i64)->i64{77 println 1 x /}",
        &[export("fail", "api_fail")],
        "api_fail(0);puts(\"unreachable\");return 0;",
    );
    assert!(!actual.status.success());
    assert_eq!(actual.stdout, b"77\n");
    assert_eq!(actual.stderr, b"R001: division or remainder by zero\n");
}

#[test]
fn export_selection_rejects_invalid_names_collisions_and_resource_interfaces() {
    let checked = compile("fn value()->i64{7}").unwrap();
    for symbol in [
        "",
        "a\n}",
        "a-b",
        "_reserved",
        "a__b",
        "class",
        "int",
        "constexpr",
        "main",
        "malloc",
        "khan_fail",
        "khan_print_i64",
        "khan_buffer_get",
        "khan_76616c7565",
    ] {
        assert_eq!(
            generate(&checked, &[export("value", symbol)])
                .unwrap_err()
                .code,
            "C002",
            "{symbol:?}"
        );
    }
    assert_eq!(generate(&checked, &[]).unwrap_err().code, "C001");
    assert_eq!(
        generate(&checked, &[export("missing", "api_value")])
            .unwrap_err()
            .code,
        "C001"
    );
    assert_eq!(
        generate(
            &checked,
            &[export("value", "api_value"), export("value", "api_value")]
        )
        .unwrap_err()
        .code,
        "C001"
    );
    // Buffers cross as copied pointer/length pairs (tests/c_abi_arrays.rs);
    // a mutable foreign borrow is still refused.
    assert_eq!(
        generate(
            &compile("fn value(inout b Buffer<i64>)->i64{b buffer.len}").unwrap(),
            &[export("value", "api_value")]
        )
        .unwrap_err()
        .code,
        "C003"
    );
}

#[test]
fn generated_header_standard_names_cannot_be_export_aliases() {
    let checked = compile("fn value()->i64{7}").unwrap();
    for symbol in [
        "uint32_t",
        "int_fast64_t",
        "intmax_t",
        "intptr_t",
        "CHAR_BIT",
        "INT64_MAX",
        "UINT32_C",
        "FLT_MANT_DIG",
        "DBL_MAX_EXP",
        "WCHAR_MIN",
        "SIG_ATOMIC_MAX",
    ] {
        assert_eq!(
            generate(&checked, &[export("value", symbol)])
                .unwrap_err()
                .code,
            "C002",
            "{symbol}"
        );
    }
}

#[test]
fn header_and_llvm_are_deterministic_and_export_budgets_are_enforced() {
    let checked = compile("fn value()->i64{7}").unwrap();
    let forward = generate(
        &checked,
        &[export("value", "api_a"), export("value", "api_b")],
    )
    .unwrap();
    let reverse = generate(
        &checked,
        &[export("value", "api_b"), export("value", "api_a")],
    )
    .unwrap();
    assert_eq!(forward.header(), reverse.header());
    assert_eq!(forward.llvm_ir(), reverse.llvm_ir());
    assert_eq!(
        generate(
            &checked,
            &(0..129)
                .map(|i| export("value", &format!("api_{i}")))
                .collect::<Vec<_>>()
        )
        .unwrap_err()
        .code,
        "C004"
    );
    assert_eq!(
        generate(&checked, &[export("value", &"a".repeat(129))])
            .unwrap_err()
            .code,
        "C002"
    );
    let params = (0..65)
        .map(|i| format!("x{i} i64"))
        .collect::<Vec<_>>()
        .join(",");
    let args = compile(&format!("fn value({params}){{}}")).unwrap();
    assert_eq!(
        generate(&args, &[export("value", "api_value")])
            .unwrap_err()
            .code,
        "C004"
    );
    let returns = compile(&format!(
        "fn value()->({}){{{}}}",
        vec!["i64"; 17].join(","),
        vec!["1"; 17].join(" ")
    ))
    .unwrap();
    assert_eq!(
        generate(&returns, &[export("value", "api_value")])
            .unwrap_err()
            .code,
        "C004"
    );
}
