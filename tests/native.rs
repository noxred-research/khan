use khan::{compile, native::emit_llvm};
use std::fs;
use std::process::Command;
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

fn runtime() -> &'static std::path::PathBuf {
    static RUNTIME: OnceLock<std::path::PathBuf> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = root.join("target/native-tests");
        fs::create_dir_all(&path).unwrap();
        let lib = path.join("libkhan_runtime.a");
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
            .arg(&lib)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        lib
    })
}
fn native(source: &str) -> std::process::Output {
    native_ir(&emit_llvm(&compile(source).unwrap(), Some("main")).unwrap())
}
fn native_ir(ir: &str) -> std::process::Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/native-tests/{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("main.ll");
    let exe = dir.join("main");
    fs::write(&ll, ir).unwrap();
    let checked = Command::new("llvm-as")
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("main.bc"))
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let built = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(&ll)
        .arg(runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Command::new(exe).output().unwrap()
}
#[test]
fn native_calls_branches_loops_and_output_match_reference() {
    let source = "fn square(x i64) -> i64 { x x * } word add [i64 i64 -- i64] { + } fn main() { 0 while { dup 5 < } { 1 + } square dup 25 == if { 17 add println } else { drop 99 println } }";
    let result = native(source);
    assert!(result.status.success(), "{:?}", result);
    assert_eq!(result.stdout, b"42\n");
}

#[test]
fn native_boolean_operations_match_reference_truth_tables() {
    let source = "fn main() { true true and println true false and println false true and println false false and println true true or println true false or println false true or println false false or println }";
    let result = native(source);
    assert!(result.status.success());
    assert_eq!(
        result.stdout,
        b"true\nfalse\nfalse\nfalse\ntrue\ntrue\ntrue\nfalse\n"
    );
}
#[test]
fn native_integer_checks_prevent_llvm_undefined_behavior() {
    for (source, code) in [
        ("fn main() { 1 0 / println }", "R001"),
        ("fn main() { -9223372036854775808 -1 / println }", "R002"),
        ("fn main() { 1 64 << println }", "R003"),
        ("fn main() { 2147483648 i32.cast println }", "R004"),
    ] {
        let result = native(source);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(code),
            "{:?}",
            result
        );
    }
    assert_eq!(
        native("fn main() { 9223372036854775807 1 + println }").stdout,
        b"-9223372036854775808\n"
    );
}
#[test]
fn native_scalars_multiple_results_and_output_before_failure() {
    assert_eq!(native("fn pair(x i32) -> (i32, bool) { x true } fn main() { 7i32 pair println println 1.5f32 2.0f32 * println }").stdout,b"true\n7\n3\n");
    let result = native("fn main() { 7 println 1 0 / drop }");
    assert_eq!(result.stdout, b"7\n");
    assert!(!result.status.success());
}

#[test]
fn verified_kir_is_the_actual_native_codegen_input() {
    use khan::{kir, native::emit_verified_llvm};
    let program = compile("fn main() { 0 while { dup 7 < } { 1 + } 5 + println }").unwrap();
    let ir = kir::lower(&program).unwrap();
    let llvm = emit_verified_llvm(&ir, Some("main")).unwrap();
    assert!(llvm.contains("KIR-Core"));
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/native-tests/kir-check.ll");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, llvm).unwrap();
    let checked = Command::new("llvm-as")
        .arg(path)
        .args(["-o", "/dev/null"])
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[test]
fn fixed_seed_lowering_and_optimization_match_actual_reference_execution() {
    use khan::{
        eval::{RunLimits, execute},
        kir,
        native::emit_verified_llvm,
    };
    let mut seed = 0x4b48_414e_u64;
    for case in 0..8 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let input = (seed >> 32) as i32 as i64;
        let multiplier = ((seed >> 8) % 17) as i64 - 8;
        let offset = (seed % 29) as i64 - 14;
        let name = format!("renamed_{case}");
        let source = format!(
            "fn transform({name} i64) -> i64 {{ {name} {multiplier} * {offset} + }} fn main() {{ {input} transform dup 0 < if {{ neg }} else {{ 3 + }} println 0 while {{ dup 7 < }} {{ 1 + }} println 2147483647i32 1i32 + println }}"
        );
        let checked = compile(&source).unwrap();
        let reference = execute(&checked, "main", vec![], &RunLimits::default()).unwrap();
        // Independent oracle for arithmetic/loop behavior as well as cross-path agreement.
        let number = input.wrapping_mul(multiplier).wrapping_add(offset);
        let number = if number < 0 {
            number.wrapping_neg()
        } else {
            number.wrapping_add(3)
        };
        assert_eq!(reference.output, format!("{number}\n7\n-2147483648\n"));
        let ir = kir::lower(&checked).unwrap();
        for variant in [ir.clone(), kir::fold_constants(&ir).unwrap()] {
            let actual = native_ir(&emit_verified_llvm(&variant, Some("main")).unwrap());
            assert!(actual.status.success(), "case {case}: {actual:?}");
            assert_eq!(actual.stdout, reference.output.as_bytes(), "case {case}");
        }
    }
}

#[test]
fn parallel_cfg_edges_keep_phi_arguments_and_predecessor_multiplicity() {
    use khan::{
        ast::{InterfaceSort, Literal, Type},
        kir::*,
        native::emit_verified_llvm,
    };
    use std::collections::BTreeMap;
    let value = |n, ty| Value {
        id: ValueId(n),
        ty: InterfaceSort::Data(ty),
    };
    let v0 = value(0, Type::I64);
    let v1 = value(1, Type::I64);
    let cond = value(2, Type::Bool);
    let joined = value(3, Type::I64);
    for (condition, identical) in [(true, false), (false, false), (true, true), (false, true)] {
        let program = Program {
            types: khan::type_context::RawTypeTable::legacy(),
            controls: vec![],
            profile: khan::check::LanguageProfile::Legacy,
            source_interfaces: BTreeMap::new(),
            functions: vec![Function {
                name: "main".into(),
                inputs: vec![],
                input_modes: vec![],
                outputs: vec![],
                result_loans: vec![],
                entry: BlockId(0),
                source_names: BTreeMap::new(),
                blocks: vec![
                    BasicBlock {
                        id: BlockId(0),
                        parameters: vec![],
                        instructions: vec![
                            Instruction {
                                kind: InstructionKind::Constant {
                                    output: v0,
                                    value: Literal::I64(42),
                                },
                                span: Default::default(),
                            },
                            Instruction {
                                kind: InstructionKind::Constant {
                                    output: v1,
                                    value: Literal::I64(0),
                                },
                                span: Default::default(),
                            },
                            Instruction {
                                kind: InstructionKind::Constant {
                                    output: cond,
                                    value: Literal::Bool(condition),
                                },
                                span: Default::default(),
                            },
                        ],
                        terminator: Terminator::Branch {
                            condition: cond,
                            then_edge: Edge {
                                target: BlockId(1),
                                arguments: vec![v0],
                            },
                            else_edge: Edge {
                                target: BlockId(1),
                                arguments: vec![if identical { v0 } else { v1 }],
                            },
                        },
                    },
                    BasicBlock {
                        id: BlockId(1),
                        parameters: vec![joined],
                        instructions: vec![Instruction {
                            kind: InstructionKind::Print {
                                value: joined,
                                newline: true,
                            },
                            span: Default::default(),
                        }],
                        terminator: Terminator::Return(vec![]),
                    },
                ],
            }],
        };
        let verified = verify(program, &VerificationLimits::default()).unwrap();
        let result = native_ir(&emit_verified_llvm(&verified, Some("main")).unwrap());
        assert!(result.status.success());
        assert_eq!(
            result.stdout,
            if condition || identical {
                b"42\n".as_slice()
            } else {
                b"0\n".as_slice()
            }
        );
    }
}

fn native_c(source: &str) -> std::process::Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/native-abi-tests/{}-{n}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("main.c");
    let exe = dir.join("main");
    fs::write(&src,format!("#include <stdint.h>\nextern int64_t khan_buffer_new(int64_t);\nextern int64_t khan_buffer_move(int64_t);\nextern int64_t khan_buffer_len(int64_t);\nextern int64_t khan_buffer_get(int64_t,int64_t);\nextern void khan_buffer_set(int64_t,int64_t,int64_t);\nextern void khan_buffer_drop(int64_t,uint8_t);\nextern void khan_print_i64(int64_t,uint8_t);\nint main(void){{{source}}}\n")).unwrap();
    let built = Command::new("clang")
        .args(["-O2", "-std=c11"])
        .arg(src)
        .arg(runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    Command::new(exe).output().unwrap()
}
#[test]
fn compiled_runtime_rekeys_owners_and_reclaims_payload_after_cleanup() {
    let actual = native_c(
        "int64_t a=khan_buffer_new(2);if(khan_buffer_get(a,1)!=0)return 3;khan_buffer_set(a,1,42);int64_t b=khan_buffer_move(a);if(a==b)return 4;khan_buffer_drop(a,1);if(khan_buffer_len(b)!=2)return 5;khan_print_i64(khan_buffer_get(b,1),1);khan_buffer_drop(b,0);int64_t full=khan_buffer_new(2097152);khan_buffer_drop(full,0);return 0;",
    );
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"42\n");
}
#[test]
fn compiled_runtime_buffer_failures_are_defined_and_preserve_prior_output() {
    for (body, code) in [
        (
            "int64_t a=khan_buffer_new(1);khan_buffer_get(a,-1);",
            "R005",
        ),
        (
            "int64_t a=khan_buffer_new(1);khan_buffer_set(a,1,0);",
            "R005",
        ),
        ("khan_buffer_new(-1);", "R105"),
        ("khan_buffer_new(9223372036854775807LL);", "R105"),
        ("khan_buffer_new(2097152);khan_buffer_new(1);", "R105"),
        (
            "int64_t a=khan_buffer_new(1);khan_buffer_move(a);khan_buffer_get(a,0);",
            "R106",
        ),
        (
            "int64_t a=khan_buffer_new(1);khan_buffer_drop(a,0);khan_buffer_drop(a,0);",
            "R106",
        ),
        ("for(int i=0;i<4097;i++)khan_buffer_new(0);", "R105"),
    ] {
        let actual = native_c(&format!("khan_print_i64(7,1);{body}return 0;"));
        assert!(!actual.status.success());
        assert_eq!(actual.stdout, b"7\n");
        assert!(
            String::from_utf8_lossy(&actual.stderr).contains(code),
            "{actual:?}"
        );
    }
}

#[test]
fn opaque_slot_reuse_does_not_revive_a_previous_owner() {
    let actual = native_c(
        "int64_t a=khan_buffer_new(1);khan_buffer_drop(a,0);int64_t b=khan_buffer_new(1);if(a==b)return 3;khan_buffer_set(b,0,42);khan_buffer_drop(a,1);khan_print_i64(khan_buffer_get(b,0),1);khan_buffer_drop(b,0);return 0;",
    );
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, b"42\n");
    for body in [
        "khan_buffer_drop(0,1);",
        "int64_t a=khan_buffer_new(1);khan_buffer_drop(a+4096,1);",
        "int64_t a=khan_buffer_new(1);khan_buffer_drop(a,2);",
    ] {
        let invalid = native_c(&format!("{body}return 0;"));
        assert!(!invalid.status.success());
        assert!(
            String::from_utf8_lossy(&invalid.stderr).contains("R106"),
            "{invalid:?}"
        );
    }
}
#[test]
fn native_source_resource_modes_returns_and_cleanup_match_reference() {
    for (source, expected) in [
        (
            "fn choose(take b Buffer<i64>, flag bool)->Buffer<i64>{flag if{b let c c}else{b let d d}} fn main(){1 buffer.new true choose buffer.len println 1 buffer.new false choose buffer.len println}",
            "1\n1\n",
        ),
        (
            "word keep [Buffer<i64> i64 -- Buffer<i64>] {while{dup 0 >}{1 -} drop} fn main(){1 buffer.new 3 keep buffer.len println}",
            "1\n",
        ),
        (include_str!("../examples/buffers.kh"), "10\n4\n4\n"),
        (
            "fn echo(take b Buffer<i64>)->Buffer<i64>{b} fn main(){1 buffer.new let b b 0 42 buffer.set b echo let c c 0 buffer.get println}",
            "42\n",
        ),
        (
            "fn pair(take b Buffer<i64>)->(Buffer<i64>,i64){b 7} fn main(){1 buffer.new pair println buffer.len println}",
            "7\n1\n",
        ),
        (
            "fn length(in b Buffer<i64>)->i64{b buffer.len} fn main(){100 while{dup 0 >}{1 buffer.new length drop 1 -} drop 2097152 buffer.new buffer.len println}",
            "2097152\n",
        ),
        (
            "fn main(){1 buffer.new let b true if{b buffer.drop}else{b buffer.drop} 2097152 buffer.new buffer.len println}",
            "2097152\n",
        ),
    ] {
        let checked = compile(source).unwrap();
        let reference =
            khan::eval::execute(&checked, "main", vec![], &khan::eval::RunLimits::default())
                .unwrap();
        assert_eq!(reference.output, expected);
        let actual = native(source);
        assert!(actual.status.success(), "{actual:?}");
        assert_eq!(actual.stdout, expected.as_bytes());
    }
}
