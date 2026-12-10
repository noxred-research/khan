use khan::{Limits, check::LanguageProfile};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
};
const PROFILE: LanguageProfile = LanguageProfile::ReturnedLoansExperiment0;
const BUFFER: &str = include_str!("../examples/returned-loans.kh");
const RECORD: &str = "record Pair { left Buffer<i64>, right Buffer<i64> } fn left(inout p Pair) -> inout p.left Buffer<i64> effects [] { p field.borrow Pair left inout } fn main() effects [allocation trap host-io] { 1 buffer.new 1 buffer.new record.new Pair let p p left let v v 0 7 buffer.set 1 buffer.new p field.replace Pair right p field.with Pair right inout { 0 9 buffer.set } v 0 buffer.get println v drop p field.with Pair right in { 0 buffer.get println } }";
const TEXT: &str = "fn view(in t Text) -> in t Text effects [] { t } fn main() effects [allocation trap host-io] { \"İ😀\" let t t view let v v text.len println v 0 2 text.slice.with { text.scalars println } v drop t text.scalars println }";
const WORD: &str = "word view_stack [i64 in Buffer<i64> -- in arg1 Buffer<i64> i64] effects [] { swap } fn main() effects [allocation trap host-io] { 1 buffer.new let b b 0 9 buffer.set 7 b view_stack println let v v 0 buffer.get println v drop }";
const WHOLE_RECORD: &str = "record Box { data Buffer<i64>, marker i64 } fn whole(in p Box) -> in p Box effects [] { p } fn main() effects [allocation trap host-io] { 1 buffer.new 7 record.new Box let p p field.with Box data inout { 0 9 buffer.set } p whole let v v field.get Box marker println v field.with Box data in { 0 buffer.get println } v drop }";
const COPY_MUTATION: &str = "record Box { data Buffer<i64>, marker i64 } fn change(inout p Box) effects [] { p field.take Box marker drop 9 p field.init Box marker } fn marker(in p Box) -> i64 effects [] { p field.get Box marker } fn main() effects [allocation trap host-io] { 1 buffer.new 7 record.new Box let p p marker let old p change old println p marker println }";
const PARTIAL_VIEW: &str = "record Pair {left Buffer<i64>, right Buffer<i64>} fn pair_edit(inout p Pair)->inout p Pair effects [] {p} fn main() effects [allocation trap host-io] {1 buffer.new 2 buffer.new record.new Pair let p p pair_edit let v v field.take Pair left let extracted extracted 0 7 buffer.set 3 buffer.new v field.init Pair left v field.with Pair left inout {0 9 buffer.set} extracted 0 buffer.get println v field.with Pair left in {0 buffer.get println} extracted drop v drop p drop}";
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "khan-returned-backends-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn success(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    output
}
fn runtime(temp: &Temp) -> PathBuf {
    static BYTES: LazyLock<Vec<u8>> = LazyLock::new(|| {
        let work = Temp::new();
        let path = work.path("runtime.a");
        success(
            Command::new("rustc")
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native.rs"))
                .args([
                    "--crate-type=staticlib",
                    "--edition=2024",
                    "-C",
                    "panic=abort",
                    "-O",
                    "-o",
                ])
                .arg(&path),
        );
        fs::read(path).unwrap()
    });
    let path = temp.path("runtime.a");
    fs::write(&path, &*BYTES).unwrap();
    path
}
fn execute(source: &str, mlir: bool) -> Output {
    let checked = khan::compile_with_profile(source, &Limits::default(), PROFILE).unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    let llvm = if mlir {
        let driver = khan::mlir::Driver::local();
        let text = khan::mlir::emit_returned_with_driver(&kir, Some("main"), &driver).unwrap();
        driver.validate_and_translate(&text).unwrap()
    } else {
        khan::native::emit_verified_llvm(&kir, Some("main")).unwrap()
    };
    let temp = Temp::new();
    let input = temp.path("input.ll");
    let observe = temp.path("observe.c");
    let exe = temp.path("program");
    fs::write(&input, llvm).unwrap();
    fs::write(&observe, r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
extern uint64_t khan_runtime_live_buffer_bytes(void);
extern uint64_t khan_runtime_live_buffer_handles(void);
extern uint64_t khan_runtime_live_partial_roots(void);
extern uint64_t khan_runtime_live_returned_views(void);
extern uint64_t khan_runtime_live_returned_record_bytes(void);
static void observe(void) {
    if (khan_runtime_live_buffer_bytes() || khan_runtime_live_buffer_handles() || khan_runtime_live_partial_roots() || khan_runtime_live_returned_views() || khan_runtime_live_returned_record_bytes()) _Exit(90);
    fputs("returned-resources-zero\n", stderr);
}
__attribute__((constructor)) static void start(void) { if (atexit(observe)) _Exit(91); }
"#).unwrap();
    success(
        Command::new("clang")
            .args(["-O2", "-Werror", "-Wno-override-module"])
            .arg(input)
            .arg(observe)
            .arg(runtime(&temp))
            .args(["-ldl", "-lpthread", "-lm", "-o"])
            .arg(&exe),
    );
    Command::new(exe).output().unwrap()
}
#[test]
fn native_whole_buffer_and_disjoint_nominal_projection_have_real_controls() {
    for source in [
        BUFFER,
        RECORD,
        WORD,
        WHOLE_RECORD,
        COPY_MUTATION,
        PARTIAL_VIEW,
    ] {
        let result = execute(source, false);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"7\n9\n");
        assert!(String::from_utf8_lossy(&result.stderr).contains("returned-resources-zero"));
    }
}
#[test]
fn text_mlir_executes_buffer_and_nominal_projection_not_a_fake_fallback() {
    for source in [
        BUFFER,
        RECORD,
        WORD,
        WHOLE_RECORD,
        COPY_MUTATION,
        PARTIAL_VIEW,
    ] {
        let result = execute(source, true);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"7\n9\n");
        assert!(String::from_utf8_lossy(&result.stderr).contains("returned-resources-zero"));
    }
}
#[test]
fn native_and_text_mlir_preserve_immutable_whole_text_and_lexical_ranges() {
    for mlir in [false, true] {
        let result = execute(TEXT, mlir);
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"6\n1\n2\n");
        assert!(String::from_utf8_lossy(&result.stderr).contains("returned-resources-zero"));
    }
}
#[test]
fn terminal_bounds_failure_drains_live_returned_controls_before_owners() {
    let source = "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [allocation trap host-io] { 1 buffer.new let b b view let v v 2 buffer.get println }";
    for mlir in [false, true] {
        let result = execute(source, mlir);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("returned-resources-zero"),
            "{result:?}"
        );
    }
}
#[test]
fn wasm_export_rejects_borrowed_boundaries_before_emitting_guest_code() {
    let checked = khan::compile_with_profile(
        "fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b } fn main() effects [] {}",
        &Limits::default(),
        PROFILE,
    )
    .unwrap();
    let kir = khan::kir::lower(&checked).unwrap();
    assert!(khan::native::emit_returned_wasm_llvm(&kir, &["view".into()]).is_err());
}
#[test]
fn scalar_wasm_consumer_executes_real_returned_control_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (source, expected) in [
        (BUFFER, b"7\n9\n".as_slice()),
        (RECORD, b"7\n9\n".as_slice()),
        (WORD, b"7\n9\n".as_slice()),
        (WHOLE_RECORD, b"7\n9\n".as_slice()),
        (COPY_MUTATION, b"7\n9\n".as_slice()),
        (TEXT, b"6\n1\n2\n".as_slice()),
        (
            include_str!("fixtures/returned-mixed-imports.kh"),
            "7\n1\n42\n3\n206\n2\n955\nλAλ1\n3\n206\nλAλtrue\n1\n1\n1\n".as_bytes(),
        ),
    ] {
        let temp = Temp::new();
        let input = temp.path("returned.kh");
        let output = temp.path("returned.wasm");
        fs::write(&input, source).unwrap();
        success(
            Command::new(env!("CARGO_BIN_EXE_khan"))
                .arg("build")
                .arg(&input)
                .args([
                    "--language-profile",
                    "returned-loans-experiment-0",
                    "--target",
                    "wasm32-web",
                    "-o",
                ])
                .arg(&output),
        );
        let result = success(
            Command::new("node")
                .arg(root.join("web/returned-consumer.mjs"))
                .arg(output.with_extension("web.json"))
                .arg(&output),
        );
        assert_eq!(result.stdout, expected);
    }
}
