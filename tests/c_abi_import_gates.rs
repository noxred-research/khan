//! Record-typed C imports are admitted by exactly one backend, the native LLVM
//! route with its C calling convention. Owning records are never admitted, and
//! every other route refuses a Copy-record import with a typed diagnostic.
#[path = "common/c_abi_harness.rs"]
mod harness;
use harness::*;
use khan::{
    Limits,
    check::LanguageProfile,
    compile_with_profile,
    eval::{RunLimits, execute},
};
use std::{fs, process::Command};

const EFFECTS: &str =
    "effects [allocation trap nontermination-possible host-io device-launch unsafe-contract]";

fn copy_import() -> String {
    format!(
        "record P {{ a i64, b f64 }}\nextern c fn c_id(v P) -> P;\n\
fn via(v P) -> P {EFFECTS} {{ v unsafe.call c_id }}\n\
fn run() -> i64 {EFFECTS} {{ 1 2.0 record.new P unsafe.call c_id field.get P a }}\n"
    )
}

#[test]
fn owning_records_cannot_be_extern_signatures() {
    for source in [
        "record Own { b Buffer<i64> }\nextern c fn c_take(o Own) -> i64;\nfn main() effects [] {}\n",
        "record Own { b Buffer<i64> }\nextern c fn c_make() -> Own;\nfn main() effects [] {}\n",
        "record Own { b Buffer<i64> }\nrecord Wrap { o Own }\nextern c fn c_wrap(w Wrap) -> i64;\nfn main() effects [] {}\n",
    ] {
        let error = compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .expect_err(source);
        // The checked-IR pairing refuses the signature before any backend runs.
        assert!(
            ["E0209", "K001", "F001"].contains(&error.code),
            "{source}: {error:?}"
        );
    }
    // A Buffer itself is still not an import type.
    assert!(
        compile_with_profile(
            "extern c fn c_buf(b Buffer<i64>) -> i64;\nfn main() effects [] {}\n",
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0,
        )
        .is_err()
    );
}

#[test]
fn reference_execution_and_mlir_refuse_copy_record_imports_with_typed_errors() {
    let program = checked(&copy_import());
    let error = execute(&program, "run", vec![], &RunLimits::default()).unwrap_err();
    assert!(error.code.starts_with('F'), "{error:?}");
    let ir = khan::kir::lower(&program).unwrap();
    assert_eq!(khan::mlir::emit(&ir).unwrap_err().code, "B008");
    // The checked JIT admits no data profile and no foreign declaration.
    assert_eq!(
        khan::native::emit_checked_llvm(&program, "via")
            .unwrap_err()
            .code,
        "J002"
    );
}

#[test]
fn wasm_builds_refuse_copy_record_imports_and_install_nothing() {
    let dir = directory();
    let source = dir.join("import.kh");
    fs::write(&source, copy_import()).unwrap();
    let output = dir.join("out.wasm");
    fs::write(&output, b"existing artifact").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args(["--language-profile", "data-types-experiment-0"])
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        ["F004", "B008", "F001", "C003"]
            .iter()
            .any(|code| stderr.contains(code)),
        "{stderr}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"existing artifact");
}

#[test]
fn native_llvm_admits_the_record_import_and_names_the_c_prototype() {
    let program = checked(&copy_import());
    let ir = khan::native::emit_llvm(&program, Some("run")).unwrap();
    assert!(
        ir.contains("declare { i64, double } @c_id(i64, double)"),
        "{ir}"
    );
    let header = khan::c_abi::imports_header(&khan::kir::lower(&program).unwrap()).unwrap();
    assert!(
        header.contains("khan_c_P c_id(khan_c_P k_arg0);"),
        "{header}"
    );
}
