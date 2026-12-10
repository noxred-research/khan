use khan::{Limits, check::LanguageProfile};
use std::{fs, process::Command};

const NESTED: &str = "record Pair { left Buffer<i64>, right Buffer<i64> } record Outer { pair Pair, marker i64 } fn fill(inout b Buffer<i64>) effects [trap] { b 0 7 buffer.set } fn first(in b Buffer<i64>) -> i64 effects [trap] { b 0 buffer.get } fn pass(take x Outer) -> Outer effects [] { x } fn main() effects [allocation trap host-io] { 1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let original original field.with Outer pair inout { field.with Pair left inout { fill } } original pass let moved moved field.with Outer pair in { field.with Pair left in { first } } println moved field.get Outer marker println }";

#[test]
fn production_native_cli_executes_nested_owner_projection_and_take() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!("target/owning-native-tests/{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("nested.kh");
    let executable = dir.join("nested");
    fs::write(&source, NESTED).unwrap();
    let checked = khan::compile_with_profile(
        NESTED,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    let ir = khan::native::emit_llvm(&checked, Some("main")).unwrap();
    assert!(ir.contains("@khan_owning_record_rekey_v1"));
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let result = Command::new(&executable).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"7\n99\n");
}

fn runtime_driver(name: &str, source: &str) -> std::process::Output {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join(format!(
        "target/owning-native-tests/{}-{name}",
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
    let input = dir.join("driver.c");
    let executable = dir.join("driver");
    fs::write(&input, source).unwrap();
    let built = Command::new("clang")
        .arg(&input)
        .arg(&library)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    Command::new(&executable).output().unwrap()
}
const RUNTIME_DECLARATIONS: &str = "#include <stdint.h>\n#include <stdio.h>\nint64_t khan_buffer_new(int64_t); int64_t khan_buffer_move(int64_t); void khan_buffer_drop(int64_t,uint8_t); int64_t khan_buffer_get(int64_t,int64_t); void khan_buffer_set(int64_t,int64_t,int64_t); void khan_owning_record_rekey_v1(int64_t*,int64_t); uint64_t khan_runtime_live_buffer_bytes(void); uint64_t khan_runtime_live_buffer_handles(void);\n";

#[test]
fn actual_native_runtime_batch_preserves_values_and_stale_cleanup_then_reuses_quota() {
    let source = format!(
        "{RUNTIME_DECLARATIONS} int main(void) {{ int64_t right=khan_buffer_new(2), left=khan_buffer_new(1); khan_buffer_set(left,0,7); int64_t tokens[2]={{left,right}}; khan_owning_record_rekey_v1(tokens,2); khan_buffer_drop(left,1); khan_buffer_drop(right,1); if(khan_runtime_live_buffer_bytes()!=24 || khan_runtime_live_buffer_handles()!=2 || khan_buffer_get(tokens[0],0)!=7) return 20; khan_owning_record_rekey_v1(tokens,2); khan_buffer_drop(tokens[1],0); khan_buffer_drop(tokens[0],0); if(khan_runtime_live_buffer_bytes()!=0 || khan_runtime_live_buffer_handles()!=0) return 21; int64_t full=khan_buffer_new(2097152); khan_buffer_drop(full,0); puts(\"7\"); return 0; }}"
    );
    let output = runtime_driver("batch", &source);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"7\n");
}

#[test]
fn actual_native_runtime_second_leaf_failures_are_defined_and_preserve_output() {
    for (name, bad) in [
        ("duplicate", "first"),
        ("future", "second+4096"),
        ("stale", "second"),
        ("negative", "-1"),
    ] {
        let stale = if name == "stale" {
            "khan_buffer_move(second);"
        } else {
            ""
        };
        let source = format!(
            "{RUNTIME_DECLARATIONS} int main(void) {{ int64_t first=khan_buffer_new(1), second=khan_buffer_new(2); {stale} puts(\"7\"); fflush(stdout); int64_t tokens[2]={{first,{bad}}}; khan_owning_record_rekey_v1(tokens,2); return 22; }}"
        );
        let output = runtime_driver(name, &source);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"7\n");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("R106"),
            "{output:?}"
        );
    }
}
