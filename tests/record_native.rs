use khan::{
    Limits,
    check::LanguageProfile,
    eval::{RunLimits, execute},
};
use std::{
    fs,
    process::Command,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

fn runtime() -> &'static std::path::PathBuf {
    static RUNTIME: OnceLock<std::path::PathBuf> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let directory = root.join("target/record-native-tests");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("libkhan_runtime.a");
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
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        path
    })
}

fn native(source: &str, expected: &[u8]) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert_eq!(
        execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap()
            .output
            .as_bytes(),
        expected
    );
    let ir = khan::native::emit_llvm(&checked, Some("main")).unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/record-native-tests/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("main.ll");
    fs::write(&ll, &ir).unwrap();
    let verified = Command::new("llvm-as")
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("main.bc"))
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}\n{ir}",
        String::from_utf8_lossy(&verified.stderr)
    );
    let executable = dir.join("main");
    let built = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(ll)
        .arg(runtime())
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let output = Command::new(executable).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, expected);
    ir
}

#[test]
fn actual_native_aggregates_cross_calls_and_scalar_projection() {
    let ir = native(
        "record Point { x i64, y i64 } fn point() -> Point effects [] { 1 2 record.new Point } fn y(p Point) -> i64 effects [] { p field.get Point y } fn main() effects [host-io trap] { point y println }",
        b"2\n",
    );
    assert!(ir.contains("insertvalue %khan_record_"));
    assert!(ir.contains("extractvalue %khan_record_"));
    assert!(!ir.contains("type#6"));
}

#[test]
fn nested_and_zero_sized_records_have_defined_native_values() {
    let ir = native(
        "record Empty {} record Point { x i32, y f64 } record Box { empty Empty, point Point } fn make() -> Box effects [] { record.new Empty 17i32 2.5 record.new Point record.new Box } fn main() effects [host-io trap] { make field.get Box point dup field.get Point x println field.get Point y println }",
        b"17\n2.5\n",
    );
    assert!(ir.contains("freeze %khan_record_"));
    assert!(!ir.contains(" undef"));
    assert!(!ir.contains(" poison"));
}

#[test]
fn record_phi_parameters_transport_through_joins_and_loops() {
    native(
        "record R { n i64 } fn pick(test bool) -> R effects [] { test if { 12 record.new R } else { 29 record.new R } } fn main() effects [host-io trap nontermination-possible] { true pick println_value false pick println_value 0 record.new R while { dup field.get R n 5 < } { field.get R n 1 + record.new R } field.get R n println } word println_value [R --] effects [host-io trap] { field.get R n println }",
        b"12\n29\n5\n",
    );
}

#[test]
fn generic_copy_records_and_multi_result_native_calls() {
    native(
        "record R { n i64 } word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup } fn pair() -> (R, i64) effects [] { 31 record.new R 6 } fn main() effects [host-io trap] { pair println generic.call duplicate [R] field.get R n println field.get R n println }",
        b"6\n31\n31\n",
    );
}

fn cli_directory() -> std::path::PathBuf {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/record-native-cli-tests");
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn production_native_cli_executes_records_without_requesting_c_interfaces() {
    let dir = cli_directory();
    let source = dir.join("native-cli.kh");
    let executable = dir.join("native-cli");
    fs::write(&source, "record R { n i64 } fn make() -> R effects [] { 2 record.new R } fn main() effects [host-io trap] { make field.get R n println }").unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(source)
        .args([
            "--language-profile",
            "data-types-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"2\n");
}

#[test]
fn production_native_record_cli_builds_and_runs_foreign_c_imports() {
    let dir = cli_directory();
    let foreign = dir.join("record-foreign.c");
    fs::write(
        &foreign,
        "#include <stdint.h>\nint64_t foreign(void) { return 1; }",
    )
    .unwrap();
    // (name, source, link, expected stdout of the built executable)
    for (name, source, link, stdout) in [
        // an unused import declaration is not emitted
        (
            "native-unused-foreign",
            "record R { n i64 } extern c fn foreign() -> i64; fn main() effects [] {}",
            false,
            &b""[..],
        ),
        // a linked object with no imports is accepted
        (
            "native-linked-foreign",
            "record R { n i64 } fn main() effects [] {}",
            true,
            &b""[..],
        ),
        // a real unsafe call reaches the linked C definition
        (
            "native-called-foreign",
            "record R { n i64 } extern c fn foreign() -> i64; fn main() effects [allocation trap nontermination-possible host-io device-launch unsafe-contract] { unsafe.call foreign println }",
            true,
            &b"1\n"[..],
        ),
    ] {
        let input = dir.join(format!("{name}.kh"));
        let output = dir.join(name);
        fs::write(&input, source).unwrap();
        fs::write(&output, b"existing executable").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
        command.arg("build").arg(input).args([
            "--language-profile",
            "data-types-experiment-0",
            "--experimental-llvm",
        ]);
        if link {
            command.arg("--link-c").arg(&foreign);
        }
        let result = command.arg("-o").arg(&output).output().unwrap();
        assert!(result.status.success(), "{name}: {result:?}");
        let run = Command::new(&output).output().unwrap();
        assert!(run.status.success(), "{name}: {run:?}");
        assert_eq!(run.stdout, stdout, "{name}");
    }
}
