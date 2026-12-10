use khan::{check::LanguageProfile, compile_with_profile, source::Limits};

#[test]
fn reference_nested_trap_releases_rebound_callers_after_callee_exactly_once() {
    let checked=compile_with_profile("fn stop(in borrowed Buffer<i64>) effects [allocation trap]{3 buffer.new let owned trap} fn main() effects [allocation trap]{1 buffer.new 2 buffer.new let first let second first stop}",&Limits::default(),LanguageProfile::RowEffectsExperiment0).unwrap();
    let mut trace = khan::eval::ResourceTrace::new(16).unwrap();
    let error = khan::eval::execute_with_resource_trace(
        &checked,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    )
    .unwrap_err();
    assert_eq!(error.code, "R012");
    assert_eq!(trace.releases(), [24, 8, 16]);
    assert!(!trace.truncated());
    let mut limited = khan::eval::ResourceTrace::new(1).unwrap();
    assert_eq!(
        khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut limited
        )
        .unwrap_err()
        .code,
        "R012"
    );
    assert_eq!(limited.releases(), [24]);
    assert!(limited.truncated());
}

#[test]
fn reference_trap_cleanup_uses_ownership_order_after_stack_reordering() {
    for source in [
        "fn main() effects [allocation trap]{1 buffer.new 2 buffer.new swap trap}",
        "fn main() effects [allocation trap]{1 buffer.new let old 2 buffer.new old let newest trap}",
    ] {
        let checked = compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let mut trace = khan::eval::ResourceTrace::new(16).unwrap();
        assert_eq!(
            khan::eval::execute_with_resource_trace(
                &checked,
                "main",
                vec![],
                &Default::default(),
                &mut trace
            )
            .unwrap_err()
            .code,
            "R012"
        );
        let expected = if source.contains("newest") {
            vec![8, 16]
        } else {
            vec![16, 8]
        };
        assert_eq!(trace.releases(), expected);
    }
}

#[test]
fn reference_nested_branch_trap_releases_each_owner_once_and_keeps_prior_io() {
    let checked = compile_with_profile("fn main() effects [allocation trap host-io]{1 buffer.new let outer 2 buffer.new true if{outer let moved 3 buffer.new trap}else{buffer.drop}}", &Limits::default(), LanguageProfile::RowEffectsExperiment0).unwrap();
    let mut trace = khan::eval::ResourceTrace::new(16).unwrap();
    assert_eq!(
        khan::eval::execute_with_resource_trace(
            &checked,
            "main",
            vec![],
            &Default::default(),
            &mut trace
        )
        .unwrap_err()
        .code,
        "R012"
    );
    assert_eq!(trace.releases(), [24, 8, 16]);
    let checked = compile_with_profile(
        "fn main() effects [trap host-io]{17 println trap 99 println}",
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let mut output = Vec::new();
    assert_eq!(
        khan::eval::execute_with_writer(&checked, "main", vec![], &Default::default(), &mut output)
            .unwrap_err()
            .code,
        "R012"
    );
    assert_eq!(output, b"17\n");
}

#[test]
fn actual_native_nested_trap_drains_caller_heap_before_process_exit() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root
        .join("target")
        .join(format!("trap-native-drain-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("main.kh");
    let probe = dir.join("probe.c");
    let exe = dir.join("main");
    fs::write(&source,"extern c fn probe(); fn stop(in b Buffer<i64>) effects [allocation trap]{3 buffer.new let c trap} fn main() effects [allocation trap host-io device-launch unsafe-contract nontermination-possible]{unsafe.call probe 1 buffer.new 2 buffer.new let first let second first stop}").unwrap();
    fs::write(&probe,"#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\nextern uint64_t khan_runtime_live_buffer_bytes(void);\nextern uint64_t khan_runtime_live_buffer_handles(void);\nstatic void observe(void){printf(\"heap:%llu:%llu\\n\",(unsigned long long)khan_runtime_live_buffer_bytes(),(unsigned long long)khan_runtime_live_buffer_handles());}\nvoid probe(void){if(atexit(observe)!=0)abort();}\n").unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "row-effects-experiment-0",
            "--experimental-llvm",
            "--link-c",
        ])
        .arg(&probe)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let result = Command::new(exe).output().unwrap();
    assert!(!result.status.success());
    assert_eq!(result.stdout, b"heap:0:0\n");
    assert!(String::from_utf8_lossy(&result.stderr).contains("R012"));
}
