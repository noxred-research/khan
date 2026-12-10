use khan::{Limits, check::LanguageProfile};
#[test]
fn actual_cli_compiles_links_and_runs_utf8_source_operations() {
    let source = "fn main() effects [allocation trap host-io] {\"İ😀e\\u{301}\\0\" let t t text.len println t text.scalars println t text.print}";
    let program = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    let ir = khan::native::emit_llvm(&program, Some("main")).unwrap();
    assert!(ir.contains("@khan_octets_new_v1"));
    let dir = std::env::temp_dir().join(format!("khan-text-native-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("main.kh");
    let output = dir.join("main");
    std::fs::write(&input, source).unwrap();
    let build = std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&input)
        .args([
            "--language-profile",
            "text-bytes-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let result = std::process::Command::new(&output).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"10\n5\n\xc4\xb0\xf0\x9f\x98\x80e\xcc\x81\0");
    std::fs::remove_file(input).unwrap();
    std::fs::remove_file(output).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
fn native_case(
    name: &str,
    source: &str,
    bytes: &[u8],
    error: Option<&str>,
    native_releases: &[usize],
    reference_releases: &[usize],
) {
    use std::{fs, process::Command};
    let program = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    let mut trace = khan::eval::ResourceTrace::new(64).unwrap();
    let reference = khan::eval::execute_with_resource_trace(
        &program,
        "main",
        vec![],
        &Default::default(),
        &mut trace,
    );
    assert_eq!(reference.is_err(), error.is_some(), "{name}: {reference:?}");
    assert_eq!(
        trace.releases(),
        reference_releases,
        "{name} reference releases"
    );
    let mut reference_output = vec![];
    let reference = khan::eval::execute_with_writer(
        &program,
        "main",
        vec![],
        &Default::default(),
        &mut reference_output,
    );
    assert_eq!(reference.is_err(), error.is_some());
    assert_eq!(reference_output, bytes);
    let dir = std::env::temp_dir().join(format!("khan-text-native-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("main.kh");
    let output = dir.join("main");
    let observer = dir.join("observe.c");
    fs::write(&input, source).unwrap();
    let values = if native_releases.is_empty() {
        "0".into()
    } else {
        native_releases
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    fs::write(&observer,format!(r#"#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
extern uint64_t khan_runtime_live_buffer_bytes(void);
extern uint64_t khan_runtime_live_buffer_handles(void);
extern uint64_t khan_runtime_live_partial_roots(void);
extern void khan_runtime_release_trace_begin(void);
extern uint64_t khan_runtime_release_trace_count(void);
extern int64_t khan_runtime_release_trace_bytes_at(int64_t);
extern uint8_t khan_runtime_release_trace_overflow(void);
static const uint64_t expected[]={{{values}}};
static void end(void){{if(khan_runtime_live_buffer_bytes()||khan_runtime_live_buffer_handles()||khan_runtime_live_partial_roots()||khan_runtime_release_trace_overflow()||khan_runtime_release_trace_count()!={count}){{fputs("resource-count-mismatch\n",stderr);_Exit(90);}}for(uint64_t i=0;i<{count};i++)if((uint64_t)khan_runtime_release_trace_bytes_at(i)!=expected[i]){{fprintf(stderr,"release-order-mismatch:%llu:%lld:%llu\n",(unsigned long long)i,(long long)khan_runtime_release_trace_bytes_at(i),(unsigned long long)expected[i]);_Exit(91);}}fputs("resources-zero-and-order-ok\n",stderr);}}
__attribute__((constructor)) static void begin(void){{khan_runtime_release_trace_begin();atexit(end);}}
"#,count=native_releases.len())).unwrap();
    let llvm = dir.join("main.ll");
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&input)
        .args([
            "--language-profile",
            "text-bytes-experiment-0",
            "--emit",
            "llvm",
            "-o",
        ])
        .arg(&llvm)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    let link = Command::new("clang")
        .args(["-Werror", "-Wno-override-module"])
        .arg(&llvm)
        .arg(&observer)
        .arg(runtime_library())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let result = Command::new(&output).output().unwrap();
    assert_eq!(
        result.status.success(),
        error.is_none(),
        "{name}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, bytes, "{name} actual native bytes");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        stderr.contains("resources-zero-and-order-ok"),
        "{name}: {stderr}"
    );
    if let Some(error) = error {
        assert!(stderr.contains(error), "{name}: {stderr}");
    }
    for file in [input, output, observer, llvm] {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
#[test]
fn typed_text_bytes_numeric_fields_take_init_replace_borrow_and_cleanup_execute() {
    native_case(
        "typed-fields",
        "record R {t Text,b Bytes,n Buffer<i64>} fn main() effects [allocation trap host-io] {\"İ😀\" b\"\\xff\\0\" 1 buffer.new record.new R let r r field.with R t in {text.scalars println} r field.take R b 0 bytes.get println b\"\\x01\\x02\\x03\" r field.init R b \"e\\u{301}\" r field.replace R t r field.with R t in {text.len println} r field.take R t text.print r drop}",
        b"2\n255\n3\ne\xcc\x81",
        None,
        &[2, 6, 3, 8, 3],
        &[194, 198, 195, 8, 195],
    );
}
#[test]
fn copied_sliced_and_converted_owners_execute_with_exact_kind_and_order() {
    native_case(
        "copies",
        "fn main() effects [allocation trap host-io] {\"İ😀\" let t t text.copy text.len println t 2 6 text.slice.copy text.print t text.encode bytes.decode text.print}",
        b"6\n\xf0\x9f\x98\x80\xc4\xb0\xf0\x9f\x98\x80",
        None,
        &[6, 4, 6],
        &[198, 196, 198],
    );
}
#[test]
fn invalid_utf8_and_scalar_boundary_keep_previous_bytes_and_destroy_all_live_fields() {
    native_case(
        "decode-trap",
        "record R {t Text,b Bytes} fn main() effects [allocation trap host-io] {\"İ\" b\"ok\\xff\" record.new R let r r field.with R t in {text.print} r field.take R b bytes.decode drop}",
        b"\xc4\xb0",
        Some("TX102"),
        &[3, 2],
        &[195, 194],
    );
    native_case(
        "slice-trap",
        "fn main() effects [allocation trap] {\"😀\" 1 4 text.slice.copy drop}",
        b"",
        Some("TX103"),
        &[4],
        &[196],
    );
}

fn runtime_library() -> &'static std::path::PathBuf {
    static LIB: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    LIB.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("khan-text-native-{}-runtime", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let library = dir.join("runtime.a");
        let built = std::process::Command::new("rustc")
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native.rs"))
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
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        library
    })
}
#[test]
fn generic_nested_text_owner_crosses_calls_and_projects_exact_leaf() {
    native_case(
        "generic-nested",
        "record Inner {t Text,b Bytes} record Box generic [T] where [T Copy] {inner Inner,value T} fn size(in t Text)->i64 effects [trap] {t text.len} word make generic [T] where [T Copy] [T -- Box[T]] effects [allocation trap] {\"İ😀\" b\"\\xff\" record.new Inner swap record.new Box[T]} fn main() effects [allocation trap host-io] {42 generic.call make [i64] let p p field.with Box[i64] inner in {field.with Inner t in {size println}} p field.take Box[i64] inner field.take Inner t text.print}",
        b"6\n\xc4\xb0\xf0\x9f\x98\x80",
        None,
        &[1, 6],
        &[193, 198],
    );
}
#[test]
fn returned_owner_entry_is_destroyed_and_empty_payloads_are_real_owners() {
    native_case(
        "returned",
        "fn make()->Text effects [allocation trap] {\"😀\"} fn main()->Text effects [allocation trap] {make}",
        b"",
        None,
        &[4],
        &[196],
    );
    native_case(
        "empty",
        "fn main() effects [allocation trap host-io] {\"\" text.print b\"\" bytes.len println \"\\u{10ffff}\" 0 text.scalar println}",
        b"0\n1114111\n",
        None,
        &[0, 0, 4],
        &[192, 192, 196],
    );
}
#[test]
fn legacy_wasm_layout_queries_remain_closed_after_new_wasm_authority() {
    let checked = khan::compile_with_profile(
        "fn main() effects [] {}",
        &Limits::default(),
        LanguageProfile::TextBytesExperiment0,
    )
    .unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    assert!(khan::native::partial_wasm_layout_sha256(&kir).is_err());
    assert!(khan::native::emit_partial_wasm_llvm(&kir, &["main".into()]).is_err());
}
