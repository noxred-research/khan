use khan::{Limits, check::LanguageProfile};
use std::{fs, path::PathBuf, process::Command, sync::OnceLock};

fn production_runtime() -> &'static PathBuf {
    static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = root.join(format!(
            "target/partial-native-tests/{}-runtime",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let library = dir.join("runtime.a");
        let built = Command::new("rustc")
            .arg(root.join("runtime/native.rs"))
            .args([
                "--crate-type=staticlib",
                "--edition=2024",
                "-C",
                "panic=abort",
                "-O",
                "-o",
            ])
            .arg(&library)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        library
    })
}

fn write_release_observer(path: &std::path::Path, releases: &[usize]) {
    let values = if releases.is_empty() {
        "0".to_owned()
    } else {
        releases
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    fs::write(path,format!(r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern uint64_t khan_runtime_live_buffer_bytes(void);
extern uint64_t khan_runtime_live_buffer_handles(void);
extern uint64_t khan_runtime_live_partial_roots(void);
extern void khan_runtime_release_trace_begin(void);
extern uint64_t khan_runtime_release_trace_count(void);
extern int64_t khan_runtime_release_trace_bytes_at(int64_t);
extern uint8_t khan_runtime_release_trace_overflow(void);
static const uint64_t expected[] = {{{values}}};
static void observe_exit(void) {{
  if(khan_runtime_live_buffer_bytes() || khan_runtime_live_buffer_handles() || khan_runtime_live_partial_roots() || khan_runtime_release_trace_overflow() || khan_runtime_release_trace_count() != {count}) {{
    fputs("partial-native-cleanup-failed\n", stderr); _Exit(90);
  }}
  for(uint64_t i=0;i<{count};i++) if((uint64_t)khan_runtime_release_trace_bytes_at((int64_t)i) != expected[i]) {{
    fprintf(stderr,"partial-native-order-failed:%llu:%lld:%llu\n",(unsigned long long)i,(long long)khan_runtime_release_trace_bytes_at((int64_t)i),(unsigned long long)expected[i]); _Exit(91);
  }}
  fputs("partial-native-cleanup-ok\n",stderr);
}}
__attribute__((constructor)) static void observe_begin(void) {{ khan_runtime_release_trace_begin(); atexit(observe_exit); }}
"#,count=releases.len())).unwrap();
}

fn native_case(name: &str, source: &str, expected: &[u8], trap: bool, releases: &[usize]) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!(
        "target/partial-native-tests/{}-{name}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.kh");
    let executable = dir.join("native");
    fs::write(&input, source).unwrap();
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let mut trace = khan::eval::ResourceTrace::new(4096).unwrap();
    let reference = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    );
    assert_eq!(reference.is_err(), trap, "{name}: {reference:?}");
    assert!(!trace.truncated());
    assert_eq!(
        trace.releases(),
        releases,
        "{name}: independent release oracle"
    );
    let mut reference_output = Vec::new();
    let reference = khan::eval::execute_with_writer(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut reference_output,
    );
    assert_eq!(reference.is_err(), trap, "{name}: {reference:?}");
    assert_eq!(reference_output, expected, "{name}: reference stdout");
    let observer = dir.join("observe.c");
    write_release_observer(&observer, releases);
    let ir = khan::native::emit_llvm(&checked, Some("main"));
    assert!(ir.is_ok(), "{name}: {ir:?}");
    let ir = ir.unwrap();
    assert!(ir.contains("@khan_partial_owner_txn_v1"));
    assert!(!ir.contains("@khan_owning_record_rekey_v1"));
    fs::write(dir.join("emitted.ll"), &ir).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&input)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--experimental-llvm",
        ])
        .args(["-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(built.status.success(), "{name}: {built:?}");
    let result = Command::new(&executable).output().unwrap();
    assert_eq!(result.status.success(), !trap, "{name}: {result:?}");
    assert_eq!(result.stdout, expected, "{name}: {result:?}");
    if trap {
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("R012"),
            "{name}: {result:?}"
        );
    }
    // Link identical compiler-produced LLVM with scalar diagnostics only.
    // Source/profile C import admission does not change for this observation.
    let observed = dir.join("native-observed");
    let linked = Command::new("clang")
        .arg(dir.join("emitted.ll"))
        .arg(&observer)
        .arg(production_runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&observed)
        .output()
        .unwrap();
    assert!(linked.status.success(), "{name}: {linked:?}");
    let result = Command::new(observed).output().unwrap();
    assert_eq!(result.status.success(), !trap, "{name}: {result:?}");
    assert_eq!(result.stdout, expected, "{name}: {result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("partial-native-cleanup-ok"),
        "{name}: {result:?}"
    );
}

#[test]
fn actual_native_partial_local_hole_move_then_complete_call() {
    native_case(
        "local-move",
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn consume(take p Pair) effects [] {} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let original original field.take Pair left buffer.drop original let moved moved field.with Pair right in {buffer.len println} 3 buffer.new moved field.init Pair left moved consume}",
        b"2\n",
        false,
        &[8, 16, 24],
    );
}

#[test]
fn actual_native_partial_optional_and_multi_parent_returning_loops() {
    for (choice, expected) in [
        ("true", b"2\n5\n".as_slice()),
        ("false", b"1\n3\n".as_slice()),
    ] {
        native_case(
            &format!("multi-parent-{choice}"),
            &format!(
                "record S {{a Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io nontermination-possible] {{1 buffer.new 77 record.new S let p 5 buffer.new 88 record.new S let q 0 while {{dup 2 <}} {{1 + {choice} if {{2 buffer.new p field.replace S a}} else {{3 buffer.new q field.replace S a}}}} drop p field.with S a in {{buffer.len println}} q field.with S a in {{buffer.len println}}}}"
            ),
            expected,
            false,
            if choice == "true" {
                &[8, 16, 40, 16]
            } else {
                &[40, 24, 24, 8]
            },
        );
    }
    native_case(
        "optional-loop-loan",
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn main() effects [allocation trap host-io nontermination-possible] {1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair right in {0 while {dup 3 <} {1 + dup 2 == if {3 buffer.new p field.replace Pair left} else {}} drop buffer.len println} p field.with Pair left in {buffer.len println}}",
        b"2\n3\n",
        false,
        &[8, 16, 24],
    );
}

#[test]
fn actual_native_partial_disjoint_loan_both_branch_replacement_loops() {
    native_case(
        "loan-loop",
        "record Pair {left Buffer<i64>,right Buffer<i64>,marker i64} fn main() effects [allocation trap host-io nontermination-possible] {1 buffer.new 2 buffer.new 77 record.new Pair let p p field.with Pair right in {0 while {dup 2 <} {1 + dup 1 == if {3 buffer.new p field.replace Pair left} else {4 buffer.new p field.replace Pair left}} drop buffer.len println} p field.with Pair left in {buffer.len println}}",
        b"2\n4\n",
        false,
        &[8, 24, 16, 32],
    );
    native_case(
        "loan-set",
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left inout {3 buffer.new p field.replace Pair right 0 77 buffer.set} p field.with Pair left in {0 buffer.get println} p field.with Pair right in {buffer.len println}}",
        b"77\n3\n",
        false,
        &[16, 24, 8],
    );
}

#[test]
fn actual_native_partial_cleanup_restores_entire_native_payload_quota() {
    native_case(
        "quota",
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn main() effects [allocation trap host-io] {true if {1 buffer.new 2 buffer.new record.new Pair let p p field.take Pair left buffer.drop p field.take Pair right buffer.drop} else {} 2097152 buffer.new buffer.drop 42 println}",
        b"42\n",
        false,
        &[8, 16, 16777216],
    );
}

#[test]
fn actual_native_partial_explicit_trap_preserves_stdout() {
    native_case(
        "trap",
        "record Pair {left Buffer<i64>,right Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let p 3 buffer.new let newer 5 buffer.new p field.replace Pair left p field.with Pair right in {buffer.len println} trap}",
        b"2\n",
        true,
        &[8, 24, 16, 40],
    );
}

#[test]
fn actual_native_partial_middle_field_and_nested_sibling_record_view() {
    native_case(
        "middle",
        "record Trio {left Buffer<i64>,middle Buffer<i64>,right Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new 3 buffer.new record.new Trio let p p field.take Trio middle let middle middle buffer.len println middle buffer.drop p field.with Trio left in {buffer.len println} p field.with Trio right in {buffer.len println}}",
        b"2\n1\n3\n",
        false,
        &[16, 24, 8],
    );
    native_case(
        "nested-view",
        "record Child {b Buffer<i64>} record Outer {left Child,right Child} fn main() effects [allocation trap host-io] {1 buffer.new record.new Child 2 buffer.new record.new Child record.new Outer let p p field.with Outer right in {3 buffer.new record.new Child p field.replace Outer left field.with Child b in {buffer.len println}} p field.with Outer left in {field.with Child b in {buffer.len println}}}",
        b"2\n3\n",
        false,
        &[8, 16, 24],
    );
}

#[test]
fn actual_native_partial_copy_and_all_leaf_holes_reinitialize() {
    native_case(
        "all-holes",
        "record R {left Buffer<i64>,right Buffer<i64>,marker i64} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new 77 record.new R let p p field.take R marker println 99 p field.init R marker p field.take R left buffer.drop p field.take R right buffer.drop p field.get R marker println 3 buffer.new p field.init R left 4 buffer.new p field.init R right p field.with R left in {buffer.len println} p field.with R right in {buffer.len println}}",
        b"77\n99\n3\n4\n",
        false,
        &[8, 16, 32, 24],
    );
}

#[test]
fn actual_native_partial_nested_holes_and_local_moves() {
    native_case(
        "nested",
        "record Empty {} record Inner {data Buffer<i64>,marker i64,empty Empty} record Outer {inner Inner,tail Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 77 record.new Empty record.new Inner 2 buffer.new record.new Outer let p p field.take Outer inner let child child field.take Inner data buffer.drop child field.get Inner marker println child field.take Inner empty drop record.new Empty child field.init Inner empty 3 buffer.new child field.init Inner data child p field.init Outer inner p field.with Outer inner in {field.with Inner data in {buffer.len println}}}",
        b"77\n3\n",
        false,
        &[8, 16, 24],
    );
}

#[test]
fn actual_native_partial_returned_buffer_is_released_by_scalar_entry_wrapper() {
    native_case(
        "returned-buffer",
        "record Box {a Buffer<i64>,b Buffer<i64>} fn main()->Buffer<i64> effects [allocation trap] {3 buffer.new 5 buffer.new record.new Box field.take Box a}",
        b"",
        false,
        &[40, 24],
    );
}

#[test]
fn repeated_wide_partial_transactions_reject_before_building_llvm_chunks() {
    let fields = (0..50)
        .map(|i| format!("f{i} Buffer<i64>"))
        .collect::<Vec<_>>()
        .join(",");
    let mut source = format!("record Wide {{{fields}}} fn main() effects [allocation trap] {{");
    for _ in 0..50 {
        source.push_str("1 buffer.new ");
    }
    source.push_str("record.new Wide let p ");
    for _ in 0..600 {
        source.push_str("p field.take Wide f0 buffer.drop 1 buffer.new p field.init Wide f0 ");
    }
    source.push_str("p drop}");
    let checked = khan::compile_with_profile(
        &source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let error = khan::native::emit_llvm(&checked, Some("main")).unwrap_err();
    assert_eq!(error.code, "B001");
    assert_eq!(
        error.message,
        "partial native LLVM expansion reservation exhausted"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!(
        "target/partial-native-tests/{}-wide",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.kh");
    let output = dir.join("rejected.ll");
    fs::write(&input, source).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(input)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("partial native LLVM expansion reservation exhausted")
    );
    assert!(!output.exists());
}

#[test]
fn partial_multi_result_calls_and_returns_reserve_repeated_tuple_spelling() {
    let mut source = format!(
        "record R {{b Buffer<i64>,marker i64}} fn values()->({}) {{0 ",
        vec!["i64"; 1500].join(",")
    );
    for _ in 1..1500 {
        source.push_str("dup ");
    }
    source.push_str("} fn main() effects [allocation trap] {1 buffer.new 0 record.new R let p p field.take R marker drop 1 p field.init R marker p drop values ");
    for _ in 0..1500 {
        source.push_str("drop ");
    }
    source.push('}');
    let checked = khan::compile_with_profile(
        &source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let error = khan::native::emit_llvm(&checked, Some("main")).unwrap_err();
    assert_eq!(error.code, "B001");
    assert_eq!(
        error.message,
        "partial native LLVM expansion reservation exhausted"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!(
        "target/partial-native-tests/{}-tuple-budget",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.kh");
    let output = dir.join("rejected.ll");
    fs::write(&input, source).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(input)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("partial native LLVM expansion reservation exhausted")
    );
    assert!(!output.exists());
    native_case(
        "small-tuple",
        "record R {b Buffer<i64>} fn values()->(i64,i64) {7 8} fn main() effects [allocation trap host-io] {1 buffer.new record.new R field.take R b buffer.drop values println println}",
        b"8\n7\n",
        false,
        &[8],
    );
}

#[test]
fn actual_native_verified_multi_step_path_updates_inline_ancestor_revisions() {
    use khan::ast::{InterfaceSort, Literal, ParameterMode, Type};
    use khan::kir::{Instruction, InstructionKind as I, Terminator, Value, ValueId};
    let source = "record Child {b Buffer<i64>,marker i64} record Outer {child Child,tail Buffer<i64>} fn main() effects [allocation trap host-io] {1 buffer.new 17 record.new Child 2 buffer.new record.new Outer field.take Outer child drop}";
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let mut program = khan::kir::lower(&checked).unwrap().into_program();
    let function = &mut program.functions[0];
    let block = &mut function.blocks[0];
    let at = block
        .instructions
        .iter()
        .position(|i| matches!(i.kind, I::OwnerFieldTake { .. }))
        .unwrap();
    let parent = match block.instructions[at].kind {
        I::OwnerFieldTake { parent_in, .. } => parent_in,
        _ => unreachable!(),
    };
    let child_type = match checked
        .type_context()
        .definition_of(parent.ty.data().unwrap())
        .unwrap()
    {
        khan::type_context::TypeDefinition::Record { fields, .. } => {
            checked.type_context().ground_type(fields[0].ty).unwrap()
        }
        _ => unreachable!(),
    };
    let mut next = block
        .instructions
        .iter()
        .flat_map(|i| i.kind.outputs())
        .map(|v| v.id.0)
        .max()
        .unwrap()
        + 1;
    let mut value = |ty| {
        let v = Value {
            id: ValueId(next),
            ty: InterfaceSort::Data(ty),
        };
        next += 1;
        v
    };
    let hole = value(parent.ty.data().unwrap());
    let extracted = value(Type::BufferI64);
    let length = value(Type::I64);
    let incoming = value(Type::BufferI64);
    let restored = value(parent.ty.data().unwrap());
    let child = value(child_type);
    let view = value(Type::BufferI64);
    let observed = value(Type::I64);
    block.instructions.truncate(at);
    for kind in [
        I::OwnerFieldTake {
            parent_in: parent,
            parent_out: hole,
            output: extracted,
            path: vec![0, 0],
        },
        I::BufferDrop {
            buffer: extracted,
            conditional: false,
        },
        I::Constant {
            output: length,
            value: Literal::I64(3),
        },
        I::BufferNew {
            output: incoming,
            length,
        },
        I::OwnerFieldInit {
            parent_in: hole,
            parent_out: restored,
            incoming,
            path: vec![0, 0],
        },
        I::FieldProjectBegin {
            output: child,
            record: restored,
            field: 0,
            mode: ParameterMode::In,
            region: 1,
        },
        I::FieldProjectBegin {
            output: view,
            record: child,
            field: 0,
            mode: ParameterMode::In,
            region: 2,
        },
        I::BufferLen {
            output: observed,
            buffer: view,
        },
        I::Print {
            value: observed,
            newline: true,
        },
        I::FieldProjectEnd {
            projection: view,
            region: 2,
        },
        I::FieldProjectEnd {
            projection: child,
            region: 1,
        },
        I::OwnerDrop {
            owner: restored,
            conditional: false,
        },
    ] {
        block.instructions.push(Instruction {
            kind,
            span: Default::default(),
        });
    }
    block.terminator = Terminator::Return(vec![]);
    let mut invalid = program.clone();
    for i in &mut invalid.functions[0].blocks[0].instructions {
        if let I::FieldProjectBegin { region, .. } = &mut i.kind {
            *region = 0;
            break;
        }
    }
    assert_eq!(
        khan::kir::verify(invalid, &Default::default())
            .unwrap_err()
            .code,
        "K006"
    );
    let verified = khan::kir::verify(program, &Default::default()).unwrap();
    let ir = khan::native::emit_verified_llvm(&verified, Some("main")).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!(
        "target/partial-native-tests/{}-deep-path",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let llvm = dir.join("emitted.ll");
    let executable = dir.join("native");
    fs::write(&llvm, ir).unwrap();
    let observer = dir.join("observe.c");
    write_release_observer(&observer, &[8, 16, 24]);
    let built = Command::new("clang")
        .arg(&llvm)
        .arg(&observer)
        .arg(production_runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let result = Command::new(executable).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"3\n");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("partial-native-cleanup-ok"),
        "{result:?}"
    );
}

#[test]
fn draft_native_optional_take_exact_presence_cleanup_and_ssa_refinement() {
    for (condition, releases) in [("true", vec![24, 40, 56]), ("false", vec![40, 56, 24])] {
        let source = format!(
            "record Box {{a Buffer<i64>,b Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io] {{3 buffer.new 5 buffer.new 17 record.new Box let p {condition} if {{p field.take Box a buffer.drop}} else {{}} 7 buffer.new p field.replace Box b p field.with Box b in {{buffer.len println}} p field.get Box marker println}}"
        );
        native_case(
            &format!("draft-optional-take-{condition}"),
            &source,
            b"7\n17\n",
            false,
            &releases,
        );
    }
    for (condition, expected, releases) in [
        ("true", &b"17\n"[..], vec![24, 40]),
        ("false", &b"3\n"[..], vec![40, 24]),
    ] {
        let source = format!(
            "record Box {{a Buffer<i64>,b Buffer<i64>,marker i64}} fn main() effects [allocation trap host-io] {{3 buffer.new 5 buffer.new 17 record.new Box let p {condition} let c c if {{p field.take Box a buffer.drop}} else {{p field.take Box marker drop}} c if {{p field.get Box marker println}} else {{p field.with Box a in {{buffer.len println}}}}}}"
        );
        native_case(
            &format!("draft-correlated-refinement-{condition}"),
            &source,
            expected,
            false,
            &releases,
        );
    }
}

#[test]
fn draft_native_loop_phi_alias_expires_and_executes_both_iterations() {
    for (start, releases) in [
        ("true", vec![16, 32, 48, 32, 16]),
        ("false", vec![32, 16, 16, 32, 48]),
    ] {
        let source = format!(
            "record R {{a Buffer<i64>,b Buffer<i64>,n i64}} fn main() effects [allocation trap nontermination-possible] {{{start} 0 while {{dup 2 <}} {{1 + over let c 2 buffer.new 4 buffer.new 31 record.new R let p c if {{p field.take R a buffer.drop}} else {{}} c if {{6 buffer.new p field.init R a}} else {{p field.with R a in {{buffer.len drop}}}} p drop swap not swap}} drop drop}}"
        );
        native_case(
            &format!("draft-loop-phi-alias-{start}"),
            &source,
            b"",
            false,
            &releases,
        );
    }
}
