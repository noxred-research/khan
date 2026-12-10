//! The ABI error table has one source, `src/abi_errors.rs`; the committed `web/bindings/error-table.json` is generated from it.
//! `KHAN_UPDATE_ERROR_TABLE=1 cargo test --test abi_error_table` rewrites the file; without it a difference fails the test, so the
//! JavaScript loader, the generated declarations, the Python generator and the release-scan pins cannot drift from the compiler.
use khan::abi_errors::{Origin, TABLE, lookup, table_json};
use std::{collections::BTreeSet, fs, path::PathBuf};

fn committed() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/bindings/error-table.json")
}

#[test]
fn the_committed_error_table_is_the_generated_one() {
    let generated = table_json();
    if std::env::var_os("KHAN_UPDATE_ERROR_TABLE").is_some() {
        fs::write(committed(), &generated).unwrap();
        return;
    }
    let on_disk = fs::read_to_string(committed()).unwrap();
    assert!(
        on_disk == generated,
        "web/bindings/error-table.json differs from src/abi_errors.rs: run KHAN_UPDATE_ERROR_TABLE=1 cargo test --test abi_error_table, then regenerate the bindings and pins"
    );
}

#[test]
fn rows_are_ordered_unique_and_split_between_runtime_and_binding_codes() {
    let codes: Vec<u32> = TABLE.iter().map(|row| row.code).collect();
    assert!(codes.windows(2).all(|pair| pair[0] < pair[1]), "{codes:?}");
    for row in TABLE {
        assert_eq!(
            row.origin == Origin::Binding,
            row.code >= 4096,
            "{}",
            row.code
        );
        assert_eq!(
            row.diagnostic.is_some(),
            row.origin != Origin::Binding,
            "{}",
            row.code
        );
        assert!(!row.message.is_empty() && !row.kind.is_empty());
        if row.origin != Origin::Binding {
            assert!(!row.recoverable && row.partial_effects, "{}", row.code);
        }
    }
    for code in 4096..=4103 {
        assert!(lookup(code).is_some(), "binding code {code}");
    }
    assert_eq!(lookup(103).unwrap().origin, Origin::Wasm);
    assert_eq!(lookup(103).unwrap().diagnostic, Some("R103"));
}

#[test]
fn every_khan_fail_code_the_wasm_backend_emits_has_a_row() {
    // Every `khan_fail(i32 N)` constant written by the backend sources must be a non-binding row.
    let source =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/native.rs"))
            .unwrap();
    let mut emitted = BTreeSet::new();
    for part in source.split("khan_fail(i32 ").skip(1) {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(code) = digits.parse::<u32>() {
            emitted.insert(code);
        }
    }
    assert!(
        emitted.contains(&103),
        "the memset wrapper code was not found: {emitted:?}"
    );
    for code in emitted {
        let row =
            lookup(code).unwrap_or_else(|| panic!("khan_fail({code}) has no ABI error table row"));
        assert_ne!(row.origin, Origin::Binding);
    }
}
