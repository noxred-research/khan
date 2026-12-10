use khan::{
    compile,
    kir::{self, InstructionKind},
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

fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/c-import-tests/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}
fn runtime() -> &'static PathBuf {
    static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let path = directory().join("libkhan_runtime.a");
        let result = Command::new("rustc")
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/native.rs"))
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
fn linked(source: &str, exports: &[(&str, &str)], foreign: &str, run: bool) -> Output {
    let program = compile(source).unwrap();
    let ir = kir::lower(&program).unwrap();
    let selected = exports
        .iter()
        .map(|(function, symbol)| khan::c_abi::Export {
            function: (*function).into(),
            symbol: (*symbol).into(),
        })
        .collect::<Vec<_>>();
    let artifact = khan::c_abi::generate(&program, &selected).unwrap();
    let dir = directory();
    fs::write(dir.join("api.h"), artifact.header()).unwrap();
    fs::write(
        dir.join("imports.h"),
        khan::c_abi::imports_header(&ir).unwrap(),
    )
    .unwrap();
    fs::write(dir.join("library.ll"), artifact.llvm_ir()).unwrap();
    fs::write(dir.join("foreign.c"),format!("#include \"imports.h\"\n#include \"api.h\"\n#include <assert.h>\n#include <stdio.h>\n{foreign}\n")).unwrap();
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
    let built = Command::new("clang")
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O2",
            "-Wno-override-module",
        ])
        .arg(dir.join("foreign.c"))
        .arg(dir.join("library.ll"))
        .arg(runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(dir.join("caller"))
        .output()
        .unwrap();
    if !run {
        return built;
    }
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Command::new(dir.join("caller")).output().unwrap()
}

#[test]
fn explicit_unsafe_import_calls_lower_to_foreign_effects() {
    let program = compile(
        "extern c fn foreign_add(x i64,y i64)->i64; fn main()->i64{20 22 unsafe.call foreign_add}",
    )
    .unwrap();
    let ir = kir::lower(&program).unwrap();
    assert_eq!(ir.program().functions.len(), 1);
    assert!(ir.program().functions[0].blocks.iter().flat_map(|b| &b.instructions).any(|i| matches!(&i.kind,InstructionKind::ForeignCall{callee,..} if callee=="foreign_add")));
    assert!(
        compile("extern c fn foreign_add(x i64,y i64)->i64; fn main()->i64{20 22 foreign_add}")
            .is_err()
    );
}

#[test]
fn import_declarations_are_scalar_only_and_unsafe_calls_are_exactly_typed() {
    for source in [
        "extern c fn foreign_bad(in x Buffer<i64>); fn main(){}",
        "extern c fn foreign_bad()->Buffer<i64>; fn main(){}",
        "extern c fn foreign_bad()->i64{1} fn main(){}",
        "extern c fn foreign_add(x i64)->i64; fn main()->i64{true unsafe.call foreign_add}",
        "fn local()->i64{1} fn main()->i64{unsafe.call local}",
        "extern c fn foreign_add(x i64)->i64; extern c fn foreign_add(x f32)->f32; fn main(){}",
        "extern c fn khan_fail(x i32); fn main(){}",
    ] {
        assert!(compile(source).is_err(), "accepted {source}");
    }
}

#[test]
fn reference_constants_and_mlir_reject_foreign_effects_before_any_execution() {
    let checked=compile("extern c fn foreign_value()->i64; fn main()->i64{99 println unsafe.call foreign_value} fn pure()->i64{7}").unwrap();
    let mut output = Vec::new();
    assert!(
        khan::eval::execute_with_writer(&checked, "main", vec![], &Default::default(), &mut output)
            .is_err()
    );
    assert!(output.is_empty());
    assert!(khan::mlir::emit(&kir::lower(&checked).unwrap()).is_err());
    let no_print=compile("extern c fn foreign_value()->i64; fn main()->i64{false if{unsafe.call foreign_value}else{7}}").unwrap();
    assert!(khan::const_eval::evaluate(&no_print, "main", vec![], &Default::default()).is_err());
    assert_eq!(
        khan::const_eval::evaluate(&checked, "pure", vec![], &Default::default())
            .unwrap()
            .values,
        vec![khan::eval::Value::I64(7)]
    );
}

#[test]
fn actual_c_calls_exported_khan_which_calls_scalar_and_multiresult_c_imports() {
    let source = "extern c fn foreign_mix(a i32,b i64,c f32,d f64,e bool)->(i32,i64,f32,f64,bool); extern c fn foreign_add(a i64,b i64)->i64; extern c fn foreign_flag()->bool; extern c fn foreign_ping(); fn bridge(a i32,b i64,c f32,d f64,e bool)->(i32,i64,f32,f64,bool){a b c d e unsafe.call foreign_mix} fn sum()->i64{20 22 unsafe.call foreign_add} fn flag()->bool{unsafe.call foreign_flag} fn ping(){unsafe.call foreign_ping}";
    let actual = linked(
        source,
        &[
            ("bridge", "api_bridge"),
            ("sum", "api_sum"),
            ("flag", "api_flag"),
            ("ping", "api_ping"),
        ],
        r#"
static int count=0;
void foreign_mix(int32_t a,int64_t b,float c,double d,uint32_t e,int32_t *x,int64_t *y,float *z,double *w,uint32_t *flag){assert(e==1);*x=a;*y=b;*z=c;*w=d;*flag=17;}
int64_t foreign_add(int64_t a,int64_t b){return a+b;}
uint32_t foreign_flag(void){return UINT32_MAX;}
void foreign_ping(void){++count;}
int main(void){int32_t a=0;int64_t b=0;float c=0;double d=0;uint32_t flag=0;api_bridge(INT32_MIN,INT64_MAX,1.25f,-2.5,7,&a,&b,&c,&d,&flag);assert(a==INT32_MIN&&b==INT64_MAX&&c==1.25f&&d==-2.5&&flag==1);assert(api_sum()==42&&api_flag()==1);api_ping();assert(count==1);puts("bidirectional-ok");return 0;}
"#,
        true,
    );
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"bidirectional-ok\n");
}

#[test]
fn foreign_multiresult_slots_are_reused_inside_native_loops() {
    let source = "extern c fn foreign_pair()->(i64,bool); fn repeat()->i64{0 while{dup 1000000 <}{unsafe.call foreign_pair drop drop 1 +}}";
    let actual = linked(
        source,
        &[("repeat", "api_repeat")],
        "static int64_t count=0; void foreign_pair(int64_t *value,uint32_t *flag){assert(*value==0&&*flag==0);*value=++count;*flag=9;} int main(void){assert(api_repeat()==1000000&&count==1000000);return 0;}",
        true,
    );
    assert!(actual.status.success(), "{actual:?}");
}

#[test]
fn actual_c_compiler_rejects_implementation_prototype_mismatch() {
    let source =
        "extern c fn foreign_value(x i64)->i64; fn bridge()->i64{1 unsafe.call foreign_value}";
    let built = linked(
        source,
        &[("bridge", "api_bridge")],
        "float foreign_value(float x){return x;} int main(void){return 0;}",
        false,
    );
    assert!(!built.status.success());
    assert!(String::from_utf8_lossy(&built.stderr).contains("conflicting types"));
}

#[test]
fn export_alias_cannot_interpose_its_own_import() {
    let program =
        compile("extern c fn foreign_value()->i64; fn bridge()->i64{unsafe.call foreign_value}")
            .unwrap();
    assert_eq!(
        khan::c_abi::generate(
            &program,
            &[khan::c_abi::Export {
                function: "bridge".into(),
                symbol: "foreign_value".into()
            }]
        )
        .unwrap_err()
        .code,
        "C002"
    );
}

#[test]
fn constructed_ir_rechecks_foreign_prototypes_symbols_and_resources() {
    let source = "extern c fn foreign_i()->i64; extern c fn foreign_f()->f32; fn a()->i64{unsafe.call foreign_i} fn b()->f32{unsafe.call foreign_f}";
    let base = kir::lower(&compile(source).unwrap())
        .unwrap()
        .into_program();
    let mut conflict = base.clone();
    for instruction in conflict.functions[1]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
    {
        if let InstructionKind::ForeignCall { callee, .. } = &mut instruction.kind {
            *callee = "foreign_i".into();
        }
    }
    assert_eq!(
        kir::verify(conflict, &Default::default()).unwrap_err().code,
        "F003"
    );
    for (name, code) in [
        ("khan_fail", "F001"),
        ("a", "F003"),
        ("khan_61", "F003"),
        ("bad\nname", "F001"),
    ] {
        let mut program = base.clone();
        for instruction in program.functions[0]
            .blocks
            .iter_mut()
            .flat_map(|b| &mut b.instructions)
        {
            if let InstructionKind::ForeignCall { callee, .. } = &mut instruction.kind {
                *callee = name.into();
            }
        }
        assert_eq!(
            kir::verify(program, &Default::default()).unwrap_err().code,
            code,
            "{name}"
        );
    }
    let mut resource =
        kir::lower(&compile("fn main(){1 buffer.new let b b buffer.len drop}").unwrap())
            .unwrap()
            .into_program();
    for instruction in resource.functions[0]
        .blocks
        .iter_mut()
        .flat_map(|b| &mut b.instructions)
    {
        if let InstructionKind::BufferLen { output, buffer } = instruction.kind {
            instruction.kind = InstructionKind::ForeignCall {
                callee: "foreign_buffer".into(),
                arguments: vec![buffer],
                outputs: vec![output],
            };
        }
    }
    assert_eq!(
        kir::verify(resource, &Default::default()).unwrap_err().code,
        "F001"
    );
}

#[test]
fn constructed_ast_cannot_make_foreign_calls_implicit() {
    let mut program =
        compile("extern c fn foreign_value()->i64; fn main()->i64{unsafe.call foreign_value}")
            .unwrap()
            .into_program();
    program.functions[1].body[0].kind = khan::ast::NodeKind::Word("foreign_value".into());
    assert_eq!(
        khan::check::check(program, &Default::default())
            .unwrap_err()
            .code,
        "F002"
    );
    let program=compile("extern c fn foreign_value()->i64; fn leaf()->i64{unsafe.call foreign_value} fn main()->i64{17 println leaf}").unwrap();
    let mut output = Vec::new();
    assert_eq!(
        khan::eval::execute_with_writer(&program, "main", vec![], &Default::default(), &mut output)
            .unwrap_err()
            .code,
        "F004"
    );
    assert!(output.is_empty());
    assert_eq!(
        khan::eval::execute(&program, "foreign_value", vec![], &Default::default())
            .unwrap_err()
            .code,
        "F004"
    );
}

#[test]
fn import_body_failure_keeps_prior_output_without_unwinding_foreign_frames() {
    let source = "extern c fn foreign_value()->i64; fn bridge()->i64{17 println unsafe.call foreign_value 0 /}";
    let actual = linked(
        source,
        &[("bridge", "api_bridge")],
        "int64_t foreign_value(void){return 42;} int main(void){api_bridge();puts(\"unreachable\");return 0;}",
        true,
    );
    assert!(!actual.status.success());
    assert_eq!(actual.stdout, b"17\n");
    assert_eq!(actual.stderr, b"R001: division or remainder by zero\n");
}
