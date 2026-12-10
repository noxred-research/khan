use khan::{Limits, check::LanguageProfile};
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

fn checked(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap()
}

fn checked_owning() -> khan::CheckedProgram {
    checked("record R { b Buffer<i64> } fn main() effects [] {}")
}

#[test]
fn unsupported_emitters_reject_whole_data_candidate_even_unused_types() {
    let checked = checked("record R { x i64 } fn main() effects [] {}");
    let kir = khan::kir::lower(&checked).unwrap();
    assert_eq!(khan::mlir::emit(&kir).unwrap_err().code, "B008");
    assert_eq!(
        khan::native::emit_checked_llvm(&checked, "main")
            .unwrap_err()
            .code,
        "J002"
    );
    // Copy records are admitted by the C export boundary (tests/c_abi_aggregates.rs);
    // the whole-program refusal remains for programs that declare owning records.
    let export = [khan::c_abi::Export {
        function: "main".into(),
        symbol: "main_export".into(),
    }];
    assert!(khan::c_abi::generate(&checked, &export).is_ok());
    let owning = checked_owning();
    assert_eq!(
        khan::c_abi::generate(&owning, &export).unwrap_err().code,
        "C003"
    );
    // An import-free program with only Copy records gets an empty import header:
    // nothing is declared and no record is defined. Owning records are refused.
    let header = khan::c_abi::imports_header(&kir).unwrap();
    assert!(header.contains("Unsafe imports:"));
    assert!(!header.contains("khan_c_") && !header.contains("KHAN_C_IMPORT_"));
    let owning_kir = khan::kir::lower(&owning).unwrap();
    assert_eq!(
        khan::c_abi::imports_header(&owning_kir).unwrap_err().code,
        "C003"
    );
}

#[test]
fn unsupported_cli_builds_preserve_existing_artifact_and_create_no_sidecar() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/record-gates/{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&directory).unwrap();
    let source = directory.join("input.kh");
    for (text, options) in [
        (
            "record R { x i64 } fn main() effects [] {}",
            vec!["--emit", "mlir"],
        ),
        (
            "record R { b Buffer<i64> } fn main() effects [] {}",
            vec!["--emit", "c-header", "--export", "main=main_export"],
        ),
        ("record R { x i64 } fn main() effects [] {}", vec![]),
    ] {
        fs::write(&source, text).unwrap();
        let output = directory.join("artifact.wasm");
        fs::write(&output, b"existing artifact").unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&source)
            .args(["--language-profile", "data-types-experiment-0"])
            .args(options)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{:?}", result);
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("B008") || error.contains("C003"), "{error}");
        assert_eq!(fs::read(&output).unwrap(), b"existing artifact");
        assert!(!output.with_extension("web.json").exists());
    }
}

#[test]
fn constants_can_execute_internal_records_but_do_not_expose_aggregate_abi() {
    let program = checked(
        "record R { x i64 } fn scalar() -> i64 effects [] { 41 record.new R field.get R x } fn aggregate() -> R effects [] { 1 record.new R }",
    );
    assert_eq!(
        khan::const_eval::evaluate(&program, "scalar", vec![], &Default::default())
            .unwrap()
            .values,
        vec![khan::eval::Value::I64(41)]
    );
    assert_eq!(
        khan::const_eval::evaluate(&program, "aggregate", vec![], &Default::default())
            .unwrap_err()
            .code,
        "CE002"
    );
}

#[test]
fn native_rejects_exponentially_expanding_unused_by_value_layouts() {
    let mut source = "record R0 { n i64 }".to_owned();
    for index in 1..25 {
        source.push_str(&format!(
            " record R{index} {{ left R{}, right R{} }}",
            index - 1,
            index - 1
        ));
    }
    source.push_str(" fn main() effects [] {}");
    let program = checked(&source);
    let error = khan::native::emit_llvm(&program, Some("main")).unwrap_err();
    assert!(error.message.contains("physical expansion"), "{error:?}");
}

#[test]
fn actual_orc_loaders_reject_data_before_generation_or_cache_admission() {
    let program = checked("record R { x i64 } fn answer() -> i64 effects [] { 42 }");
    let leaf = khan::jit::LeafJit::load_pinned_local_llvm().unwrap();
    assert_eq!(
        leaf.compile_pure_i64_leaf(&program, "answer")
            .err()
            .unwrap()
            .code,
        "J001"
    );
    assert_eq!(leaf.live_generations(), 0);
    let directory =
        std::env::temp_dir().join(format!("khan-record-cache-gate-{}", std::process::id()));
    assert!(!directory.exists());
    let jit = khan::jit::ScalarJit::load_pinned_local_llvm_with_cache(&directory).unwrap();
    assert_eq!(jit.compile(&program, "answer").err().unwrap().code, "J002");
    assert_eq!(jit.compile_generation(&program).err().unwrap().code, "J002");
    assert_eq!(jit.live_generations(), 0);
    assert!(jit.take_cache_diagnostics().is_empty());
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    fs::remove_dir(directory).unwrap();
}
