use khan::{check::LanguageProfile, source::Limits};
fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap()
}
#[test]
fn explicit_trap_is_a_terminal_ir_path_without_fabricated_results() {
    let program = compile("fn dead()->i64 effects [trap]{trap}");
    let ir = khan::kir::lower(&program).unwrap();
    assert_eq!(ir.program().functions[0].blocks.len(), 1);
    assert!(format!("{:?}", ir.program().functions[0].blocks[0].terminator).starts_with("Trap"));
    let llvm = khan::native::emit_llvm(&program, None).unwrap();
    assert!(llvm.contains("call void @khan_fail(i32 12)\n  unreachable"));
    assert!(!llvm.contains("ret i64"));
}
#[test]
fn dead_branches_and_loop_paths_create_only_real_reachable_blocks() {
    for (source, blocks, traps, returns) in [
        (
            "fn f(x bool)->i64 effects [trap]{x if{trap}else{7}}",
            4,
            1,
            1,
        ),
        (
            "fn f(x bool)->i64 effects [trap]{x if{trap}else{trap}}",
            3,
            2,
            0,
        ),
        ("fn f()->i64 effects [trap]{while{trap}{}}", 2, 1, 0),
        ("fn f(x bool) effects [trap]{while{x}{trap}}", 4, 1, 1),
    ] {
        let checked = compile(source);
        let ir = khan::kir::lower(&checked).unwrap();
        let f = &ir.program().functions[0];
        assert_eq!(f.blocks.len(), blocks, "{source}");
        assert_eq!(
            f.blocks
                .iter()
                .filter(|b| matches!(b.terminator, khan::kir::Terminator::Trap { .. }))
                .count(),
            traps
        );
        assert_eq!(
            f.blocks
                .iter()
                .filter(|b| matches!(b.terminator, khan::kir::Terminator::Return(_)))
                .count(),
            returns
        );
    }
}
#[test]
fn trap_cleans_owned_inputs_locals_and_temporaries_without_dropping_borrows() {
    for source in [
        "fn f(take owned Buffer<i64>,in borrowed Buffer<i64>) effects [allocation trap]{2 buffer.new let local owned borrowed 3 buffer.new trap}",
        "fn f() effects [allocation trap]{1 buffer.new let outer 2 buffer.new true if{outer 3 buffer.new trap}else{buffer.drop}}",
        "fn f() effects [allocation trap]{1 buffer.new while{trap}{}}",
        "fn f(x bool) effects [allocation trap]{1 buffer.new while{x}{trap} buffer.drop}",
    ] {
        let checked = compile(source);
        let ir = khan::kir::lower(&checked).unwrap();
        for f in ir.resource_ir().functions().values() {
            for exit in f.certificate().exit_summaries() {
                assert_eq!(exit.retained_allocations, 0);
                assert_eq!(exit.returned_allocations, 0);
            }
        }
    }
}
#[test]
fn deleting_trap_cleanup_or_relabelling_legacy_is_rejected_by_real_verifier() {
    let checked = compile("fn f() effects [allocation trap]{1 buffer.new trap}");
    let ir = khan::kir::lower(&checked).unwrap();
    let mut missing = ir.clone().into_program();
    missing.functions[0].blocks[0]
        .instructions
        .retain(|i| !matches!(i.kind, khan::kir::InstructionKind::BufferDrop { .. }));
    let trap_span = match missing.functions[0].blocks[0].terminator {
        khan::kir::Terminator::Trap { span } => span,
        _ => panic!("expected actual trap"),
    };
    let error = khan::kir::verify(missing, &khan::kir::VerificationLimits::default()).unwrap_err();
    assert_eq!(error.code, "E0300");
    assert_eq!(error.span, trap_span);
    let mut legacy = ir.into_program();
    legacy.profile = LanguageProfile::Legacy;
    legacy.source_interfaces.clear();
    assert_eq!(
        khan::kir::verify(legacy, &khan::kir::VerificationLimits::default())
            .unwrap_err()
            .code,
        "K001"
    );
}
fn fresh_directory(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&root).unwrap();
    loop {
        let path = root.join(format!(
            "{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::create_dir(&path) {
            Ok(()) => return path,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("cannot reserve test directory: {error}"),
        }
    }
}
fn native(source: &str) -> std::process::Output {
    native_with_heap_probe(source, false)
}
fn native_with_heap_probe(source: &str, probe_heap: bool) -> std::process::Output {
    use std::{
        fs,
        process::Command,
        sync::{
            OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
    };
    static RUNTIME: OnceLock<std::path::PathBuf> = OnceLock::new();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    static BASE: OnceLock<std::path::PathBuf> = OnceLock::new();
    let base = BASE.get_or_init(|| fresh_directory("trap-backend"));
    let runtime = RUNTIME.get_or_init(|| {
        let path = base.join("runtime.a");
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
            .arg(&path)
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        path
    });
    let case = base.join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    fs::create_dir(&case).unwrap();
    let ll = case.join("main.ll");
    let exe = case.join("main");
    let probe = case.join("heap-probe.c");
    if probe_heap {
        fs::write(&probe,"#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\nextern uint64_t khan_runtime_live_buffer_bytes(void);\nextern uint64_t khan_runtime_live_buffer_handles(void);\nstatic void observe(void){printf(\"heap:%llu:%llu\\n\",(unsigned long long)khan_runtime_live_buffer_bytes(),(unsigned long long)khan_runtime_live_buffer_handles());}\nvoid probe(void){if(atexit(observe)!=0)abort();}\n").unwrap();
    }
    fs::write(
        &ll,
        khan::native::emit_llvm(&compile(source), Some("main")).unwrap(),
    )
    .unwrap();
    let verified = Command::new("llvm-as")
        .arg(&ll)
        .arg("-o")
        .arg(case.join("main.bc"))
        .output()
        .unwrap();
    assert!(verified.status.success(), "{verified:?}");
    let mut clang = Command::new("clang");
    clang.args(["-O2", "-Wno-override-module"]).arg(&ll);
    if probe_heap {
        clang.arg(&probe);
    }
    let built = clang
        .arg(runtime)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    Command::new(exe).output().unwrap()
}
#[test]
fn actual_llvm_tools_execute_trap_and_live_join_paths() {
    for source in [
        "fn main() effects [trap host-io]{17 println trap}",
        "fn main() effects [allocation trap host-io]{1 buffer.new let outer 2 buffer.new true if{outer 3 buffer.new 17 println trap}else{buffer.drop}}",
        "fn main() effects [allocation trap host-io]{1 buffer.new while{17 println trap}{}}",
        "fn fail(in b Buffer<i64>) effects [allocation trap host-io]{3 buffer.new let c b buffer.len drop 17 println trap} fn main() effects [allocation trap host-io]{1 buffer.new let a 2 buffer.new let b a fail}",
    ] {
        let result = native(source);
        assert!(!result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"17\n");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("R012"),
            "{result:?}"
        );
    }
    let result = native(
        "fn choose(x bool)->i64 effects [trap]{x if{trap}else{42}} fn main() effects [trap host-io]{false choose println while{false}{trap}}",
    );
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"42\n");
}
#[test]
fn mlir_trap_uses_a_real_terminal_operation_and_no_dummy_result() {
    let checked = compile("fn f()->i64 effects [trap]{trap}");
    let ir = khan::kir::lower(&checked).unwrap();
    let text = khan::mlir::emit(&ir).unwrap();
    assert!(text.contains("arith.constant 12 : i32"));
    assert!(
        text.contains("func.call @khan_fail(%trap_code_b0) : (i32) -> ()\n    llvm.unreachable")
    );
    assert!(!text.contains("func.return"));
    // Text inspection only: no installed MLIR validator is represented as run.
}
#[test]
fn ownership_trap_cannot_smuggle_a_returned_owner() {
    use khan::ownership as o;
    let program = o::OwnershipProgram {
        entry: o::BlockId(0),
        blocks: vec![o::BasicBlock {
            id: o::BlockId(0),
            operations: vec![
                o::Op::Allocate {
                    place: o::Place(0),
                    region: o::Region(0),
                    capabilities: o::Capabilities {
                        transfer: true,
                        share: true,
                    },
                },
                o::Op::TransferOut { place: o::Place(0) },
            ],
            terminator: o::Terminator::Trap,
        }],
    };
    assert_eq!(
        o::verify(&program, &o::VerificationLimits::default())
            .unwrap_err()
            .code,
        "O201"
    );
}
#[test]
fn ownership_trap_rejects_live_owners_and_active_loans() {
    use khan::ownership as o;
    let allocate = o::Op::Allocate {
        place: o::Place(0),
        region: o::Region(0),
        capabilities: o::Capabilities {
            transfer: true,
            share: true,
        },
    };
    for operations in [
        vec![allocate.clone()],
        vec![
            allocate,
            o::Op::Borrow {
                loan: o::LoanId(0),
                place: o::Place(0),
                kind: o::LoanKind::Shared,
                region: o::Region(0),
            },
            o::Op::Drop { place: o::Place(0) },
        ],
    ] {
        let program = o::OwnershipProgram {
            entry: o::BlockId(0),
            blocks: vec![o::BasicBlock {
                id: o::BlockId(0),
                operations,
                terminator: o::Terminator::Trap,
            }],
        };
        assert!(o::verify(&program, &o::VerificationLimits::default()).is_err());
    }
}
#[test]
fn actual_wasm_host_observes_r012_and_disposes_the_trapped_resource_instance() {
    use std::{fs, path::PathBuf, process::Command};
    let dir = fresh_directory("trap-wasm");
    let source = dir.join("trap.kh");
    let wasm = dir.join("trap.wasm");
    fs::write(&source,"fn child(in b Buffer<i64>) effects [allocation trap host-io]{3 buffer.new let c b buffer.len drop 17 println trap} fn main() effects [allocation trap host-io]{1 buffer.new let a 2 buffer.new let b a child}").unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "row-effects-experiment-0",
            "--target",
            "wasm32-web",
            "-o",
        ])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let loader = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
    let script = "import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));const bytes=await readFile(process.argv[2]);const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));let output='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>output+=t});let code;try{runtime.call('main')}catch(e){code=e.code}if(code!=='R012')throw Error('wrong trap '+code);const state=runtime.snapshot();if(state.state!=='poisoned'||state.resource_bytes!==0||state.resource_handles!==0)throw Error('live trapped resources '+JSON.stringify(state));if(output!=='17\\n')throw Error('wrong prior output');process.stdout.write(output);runtime.dispose();";
    let result = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(loader)
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"17\n");
}

#[test]
fn omitted_resources_match_native_prefix_io_trap_and_real_heap_cleanup() {
    let prefix = "extern c fn probe(); fn main() effects [allocation trap host-io device-launch unsafe-contract nontermination-possible] {unsafe.call probe 1 buffer.new let a 2 buffer.new let b 17 println trap";
    let bare = format!("{prefix}}}");
    let tail = format!(
        "{prefix} a buffer.len drop b buffer.drop 1000000000 buffer.new buffer.drop 99 println}}"
    );
    let first = native_with_heap_probe(&bare, true);
    let second = native_with_heap_probe(&tail, true);
    assert!(!first.status.success(), "{first:?}");
    assert_eq!(first.status.code(), second.status.code());
    assert_eq!(first.stdout, b"17\nheap:0:0\n");
    assert_eq!(first.stdout, second.stdout);
    assert!(String::from_utf8_lossy(&first.stderr).contains("R012"));
    assert_eq!(first.stderr, second.stderr);
}

#[test]
fn omitted_resources_match_production_wasm_prefix_and_poisoned_cleanup() {
    use std::{fs, path::PathBuf, process::Command};
    let dir = fresh_directory("dead-resource-wasm");
    let prefix = "fn main() effects [allocation trap host-io] {1 buffer.new let a 2 buffer.new let b 17 println trap";
    let mut observations = Vec::new();
    for (name, source) in [
        ("bare", format!("{prefix}}}")),
        (
            "tail",
            format!(
                "{prefix} a buffer.len drop b buffer.drop 1000000000 buffer.new buffer.drop 99 println}}"
            ),
        ),
    ] {
        let input = dir.join(format!("{name}.kh"));
        let wasm = dir.join(format!("{name}.wasm"));
        fs::write(&input, source).unwrap();
        let build = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&input)
            .args([
                "--language-profile",
                "row-effects-experiment-0",
                "--target",
                "wasm32-web",
                "-o",
            ])
            .arg(&wasm)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let loader = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
        let script = "import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));let output='';const runtime=await instantiatePackage(JSON.parse(await readFile(process.argv[3],'utf8')),await readFile(process.argv[2]),{output:t=>output+=t});let code;try{runtime.call('main')}catch(e){code=e.code}const state=runtime.snapshot();if(code!=='R012'||state.state!=='poisoned'||state.resource_bytes!==0||state.resource_handles!==0||output!=='17\\n')throw Error(JSON.stringify({code,state,output}));process.stdout.write(JSON.stringify({code,state,output}));runtime.dispose();";
        let result = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .arg(loader)
            .arg(&wasm)
            .arg(wasm.with_extension("web.json"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        observations.push(result.stdout);
    }
    assert_eq!(observations[0], observations[1]);
}
