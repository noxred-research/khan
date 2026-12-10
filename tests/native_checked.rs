//! Checked LLVM uses the production scalar emitter with a recoverable context ABI.
use khan::{compile, native::emit_checked_llvm};
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

fn verified(source: &str, entry: &str) -> String {
    let program = if source.contains(" effects ") {
        khan::compile_with_profile(
            source,
            &khan::Limits::default(),
            khan::check::LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap()
    } else {
        compile(source).unwrap()
    };
    let ir = emit_checked_llvm(&program, entry).unwrap();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/native-checked/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("checked.ll");
    fs::write(&path, &ir).unwrap();
    let checked = Command::new("llvm-as")
        .arg(&path)
        .args(["-o", "/dev/null"])
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}\n{ir}",
        String::from_utf8_lossy(&checked.stderr)
    );
    ir
}

#[test]
fn checked_emission_has_recoverable_guards_and_uniform_scalar_entry() {
    let ir = verified(
        "fn divide(x i64, y i64) -> i64 { x y / } fn main(x i64) -> (i64, bool, f32, f64, i32) { x 2 divide true 1.5f32 2.5f64 7i32 }",
        "main",
    );
    assert!(ir.contains("define i32 @khan_jit_entry(ptr %ctx, ptr %inputs, ptr %outputs)"));
    assert!(ir.contains("@khan_jit_fail(ptr %ctx, i32 1"));
    assert!(ir.contains("@khan_jit_fail(ptr %ctx, i32 2"));
    assert!(ir.contains("@khan_jit_status(ptr %ctx)"));
    assert!(ir.contains("@khan_jit_enter(ptr %ctx"));
    assert!(ir.contains("@khan_jit_leave(ptr %ctx)"));
    assert!(!ir.contains("unreachable"));
    assert!(!ir.contains("noreturn"));
    assert!(!ir.contains("@khan_fail("));
    assert!(ir.contains("ret i64 zeroinitializer"));
}

#[test]
fn checked_cfg_resources_casts_and_traps_verify_without_ambient_symbols() {
    for source in [
        "fn main() -> i64 { 0 while { dup 7 < } { 1 + } dup 7 == if { 2 + } else { 3 + } }",
        "fn main() -> i64 { 2 buffer.new let b b buffer.len b 0 buffer.get + b buffer.drop }",
        "fn main() -> i64 { 1.5f32 i64.cast 2.5f64 i32.cast i64.cast + 3.5f64 f32.cast drop }",
        "fn main() -> i64 effects [host-io trap] { 17 println trap }",
    ] {
        let ir = verified(source, "main");
        assert!(!ir.contains("@llvm.trunc"));
        assert!(!ir.contains("@llvm.fabs"));
        assert!(!ir.contains("unreachable"));
    }
}

fn execute(source: &str, inputs: &[u64], outputs: usize, fuel: usize, depth: usize) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/native-checked/run-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let ir = verified(source, "main");
    fs::write(dir.join("checked.ll"), ir).unwrap();
    let input_values = inputs
        .iter()
        .map(|v| format!("UINT64_C({v})"))
        .collect::<Vec<_>>()
        .join(",");
    let c = format!(
        r#"
#include <stdint.h>
#include <stdio.h>
#include <math.h>
typedef struct {{ int32_t status; uint32_t start,end; unsigned fuel,depth,max_depth; }} Context;
int32_t khan_jit_status(Context *c) {{ return c->status; }}
void khan_jit_fail(Context *c,int32_t code,uint32_t start,uint32_t end) {{ if(!c->status) {{c->status=code;c->start=start;c->end=end;}} }}
int32_t khan_jit_tick(Context *c,uint32_t start,uint32_t end) {{ if(!c->status) {{c->start=start;c->end=end;if(!c->fuel) khan_jit_fail(c,100,start,end);else c->fuel--;}} return c->status; }}
int32_t khan_jit_enter(Context *c,uint32_t start,uint32_t end) {{ if(!c->status) {{if(c->depth==c->max_depth) khan_jit_fail(c,101,start,end);else c->depth++;}} return c->status; }}
void khan_jit_leave(Context *c) {{ if(c->depth) c->depth--; else khan_jit_fail(c,199,0,0); }}
void khan_jit_print_i64(Context*c,int64_t x,uint8_t n) {{ if(x==-7){{khan_jit_fail(c,107,c->start,c->end);return;}} printf("print:%lld%s",(long long)x,n?"\n":""); }}
void khan_jit_print_i32(Context*c,int32_t x,uint8_t n) {{ printf("print:%d%s",x,n?"\n":""); }}
void khan_jit_print_bool(Context*c,uint8_t x,uint8_t n) {{ printf("print:%s%s",x?"true":"false",n?"\n":""); }}
void khan_jit_print_f32(Context*c,float x,uint8_t n) {{ printf("print:%g%s",(double)x,n?"\n":""); }}
void khan_jit_print_f64(Context*c,double x,uint8_t n) {{ printf("print:%g%s",x,n?"\n":""); }}
int64_t cast_i64(Context*c,double x) {{ double t=trunc(x);if(!(t>=-9223372036854775808.0 && t<9223372036854775808.0)){{khan_jit_fail(c,4,c->start,c->end);return 0;}}return (int64_t)t;}}
int32_t cast_i32(Context*c,double x) {{ double t=trunc(x);if(!(t>=-2147483648.0 && t<2147483648.0)){{khan_jit_fail(c,4,c->start,c->end);return 0;}}return (int32_t)t;}}
int64_t khan_jit_cast_f32_i64(Context*c,float x){{return cast_i64(c,x);}}
int32_t khan_jit_cast_f32_i32(Context*c,float x){{return cast_i32(c,x);}}
int64_t khan_jit_cast_f64_i64(Context*c,double x){{return cast_i64(c,x);}}
int32_t khan_jit_cast_f64_i32(Context*c,double x){{return cast_i32(c,x);}}
int32_t khan_jit_entry(Context*,const uint64_t*,uint64_t*);
int main(void) {{ Context c={{0,0,0,{fuel},0,{depth}}};uint64_t inputs[{input_count}]={{{input_values}}};uint64_t outputs[{output_count}];for(unsigned i=0;i<{outputs};i++) outputs[i]=UINT64_C(999); int32_t status=khan_jit_entry(&c,inputs,outputs);printf("status:%d depth:%u span:%u..%u\n",status,c.depth,c.start,c.end);for(unsigned i=0;i<{outputs};i++)printf("%llu\n",(unsigned long long)outputs[i]);return 0;}}
"#,
        input_count = inputs.len().max(1),
        output_count = outputs.max(1)
    );
    fs::write(dir.join("shim.c"), c).unwrap();
    let exe = dir.join("run");
    let built = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(dir.join("checked.ll"))
        .arg(dir.join("shim.c"))
        .args(["-lm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let result = Command::new(exe).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn checked_execution_marshals_all_scalars_multiple_results_and_loop_phis() {
    let source = "fn pair(x i64) -> (i64, bool) { x true } fn main(x i64, b bool, f f32, d f64, i i32) -> (i64, bool, f32, f64, i32) { x while { dup 7 < } { 1 + } pair drop b f d i }";
    let result = execute(
        source,
        &[
            0,
            1,
            1.5f32.to_bits() as u64,
            2.5f64.to_bits(),
            (-7i32) as u32 as u64,
        ],
        5,
        1000,
        16,
    );
    assert!(result.contains("status:0 depth:0"), "{result}");
    assert!(
        result.ends_with(&format!(
            "7\n1\n{}\n{}\n{}\n",
            1.5f32.to_bits(),
            2.5f64.to_bits(),
            (-7i32) as u32
        )),
        "{result}"
    );
}

#[test]
fn checked_failures_return_preserve_results_and_unwind_depth() {
    let cases = [
        (
            "fn divide(x i64) -> i64 { x 0 / } fn main() -> i64 { 7 println 2 divide }",
            1,
            100,
            16,
        ),
        ("fn main() -> i64 { -9223372036854775808 -1 / }", 2, 100, 16),
        ("fn main() -> i64 { 1 64 << }", 3, 100, 16),
        (
            "fn main() -> i64 { 9223372036854775808.0 i64.cast }",
            4,
            100,
            16,
        ),
        (
            "fn main() -> i64 effects [host-io trap] { 17 println trap }",
            12,
            100,
            16,
        ),
        ("fn main() -> i64 { 0 while { true } { 1 + } }", 100, 20, 16),
        (
            "fn main() -> i64 { -7 println 42 println 42 }",
            107,
            100,
            16,
        ),
        (
            "fn recurse() -> i64 { recurse } fn main() -> i64 { recurse }",
            101,
            1000,
            3,
        ),
    ];
    for (source, code, fuel, depth) in cases {
        let result = execute(source, &[], 1, fuel, depth);
        assert!(
            result.contains(&format!("status:{code} depth:0")),
            "{source}: {result}"
        );
        assert!(result.ends_with("999\n"), "{result}");
        if code == 1 {
            assert!(result.starts_with("print:7\n"), "{result}");
            let at = source.find(" / ").unwrap() + 1;
            assert!(
                result.contains(&format!("span:{at}..{}", at + 1)),
                "{result}"
            );
        }
    }
    assert!(execute("fn main() -> i64 { 40 2 + }", &[], 1, 100, 16).ends_with("42\n"));
}

#[test]
fn checked_emission_rejects_large_frames_and_resource_entry_before_codegen() {
    let source = format!("fn main() {{ {} }}", "1 drop ".repeat(257));
    let error = emit_checked_llvm(&compile(&source).unwrap(), "main").unwrap_err();
    assert!(error.message.contains("SSA"), "{error}");
    let source = (0..129)
        .map(|n| format!("fn leaf_{n}() {{}} "))
        .collect::<String>();
    let error = emit_checked_llvm(&compile(&source).unwrap(), "leaf_0").unwrap_err();
    assert!(error.message.contains("allowance"), "{error}");
    let error = emit_checked_llvm(
        &compile("fn main() -> Buffer<i64> { 1 buffer.new }").unwrap(),
        "main",
    )
    .unwrap_err();
    assert!(error.message.contains("scalar parameters"), "{error}");
}

#[test]
fn checked_entry_authority_uses_actual_generic_catalog_and_allows_private_inference() {
    let source = "word identity generic [T] where [T Copy] [T -- T] effects [] { } word answer infer { 42 generic.call identity [i64] } fn __kg_instance_lookalike() -> i64 effects [] { 7 }";
    let checked = khan::compile_with_profile(
        source,
        &khan::Limits::default(),
        khan::check::LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    assert!(emit_checked_llvm(&checked, "answer").is_ok());
    assert!(emit_checked_llvm(&checked, "__kg_instance_lookalike").is_ok());
    let symbol = checked.generics().unwrap().instances()[0].symbol();
    let error = emit_checked_llvm(&checked, symbol).unwrap_err();
    assert!(error.message.contains("original standalone"), "{error}");
}

#[test]
fn checked_maximum_aggregate_has_only_explicit_callback_relocations() {
    let outputs = vec!["i64"; 32].join(",");
    let source = format!("fn main() -> ({outputs}) {{ {} }}", "42 ".repeat(32));
    let ir = verified(&source, "main");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/native-checked/relocations-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("module.ll"), ir).unwrap();
    for optimization in ["-O0", "-O2"] {
        let object = dir.join(format!("module{optimization}.o"));
        let built = Command::new("clang")
            .args([optimization, "-Wno-override-module", "-c"])
            .arg(dir.join("module.ll"))
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let symbols = Command::new("llvm-nm")
            .arg("--undefined-only")
            .arg(object)
            .output()
            .unwrap();
        assert!(symbols.status.success());
        let undefined = String::from_utf8(symbols.stdout).unwrap();
        for line in undefined.lines() {
            let symbol = line.split_whitespace().last().unwrap();
            assert!(
                matches!(
                    symbol,
                    "khan_jit_status" | "khan_jit_tick" | "khan_jit_enter" | "khan_jit_leave"
                ),
                "unexpected compiler runtime dependency: {symbol}\n{undefined}"
            );
        }
    }
    let result = execute(&source, &[], 32, 1000, 16);
    assert!(result.contains("status:0 depth:0"), "{result}");
    assert!(result.ends_with(&"42\n".repeat(32)), "{result}");
}

#[test]
fn checked_emission_rejects_unused_foreign_declarations_before_codegen() {
    let checked = compile("extern c fn foreign_value() -> i64; fn answer() -> i64 { 42 }").unwrap();
    let error = emit_checked_llvm(&checked, "answer").unwrap_err();
    assert!(error.message.contains("foreign declarations"), "{error}");
}

#[test]
fn runtime_u8_arguments_match_rust_c_abi_attributes_at_declarations_and_calls() {
    let source = "fn main() { true println 7 println 1 buffer.new buffer.drop }";
    let checked = compile(source).unwrap();
    for ir in [
        emit_checked_llvm(&checked, "main").unwrap(),
        khan::native::emit_llvm(&checked, Some("main")).unwrap(),
    ] {
        for line in ir.lines().filter(|line| {
            line.contains("@khan_") && (line.contains("print_") || line.contains("buffer_drop"))
        }) {
            assert_eq!(
                line.matches("i8 zeroext").count(),
                line.matches("i8").count(),
                "u8 ABI attribute missing: {line}"
            );
        }
        assert!(ir.contains("i8 zeroext 1"));
        assert!(ir.contains("i8 zeroext 0"));
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/native-checked/u8-abi-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("probe.rs"), "#[unsafe(no_mangle)] pub extern \"C\" fn abi_probe(value:u8,newline:u8)->u8 { value ^ newline }").unwrap();
    let result = Command::new("rustc")
        .arg(dir.join("probe.rs"))
        .args(["--crate-type=lib", "--edition=2024", "--emit=llvm-ir", "-o"])
        .arg(dir.join("probe.ll"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let probe = fs::read_to_string(dir.join("probe.ll")).unwrap();
    let definition = probe
        .lines()
        .find(|line| line.starts_with("define") && line.contains("@abi_probe"))
        .unwrap();
    assert_eq!(definition.matches("i8 zeroext").count(), 2, "{definition}");
}

#[test]
fn checked_codegen_reserves_expansion_for_zero_result_calls_before_rendering() {
    let large = format!("fn noop() {{}} fn main() {{ {} }}", "noop ".repeat(4000));
    let checked = compile(&large).unwrap();
    let lowered = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        lowered.program().functions[1].blocks[0].instructions.len(),
        4000
    );
    assert!(lowered.program().functions[1].blocks[0].instructions.iter().all(|i| matches!(&i.kind,khan::kir::InstructionKind::Call{outputs,..} if outputs.is_empty())));
    let error = match emit_checked_llvm(&checked, "main") {
        Err(error) => error,
        Ok(ir) => panic!(
            "expected reservation rejection, emitted {} LLVM bytes",
            ir.len()
        ),
    };
    assert!(error.message.contains("expansion reservation"), "{error}");
    let small = format!("fn noop() {{}} fn main() {{ {} }}", "noop ".repeat(256));
    verified(&small, "main");
}
