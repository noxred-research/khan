#![cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]

use khan::{Limits, check::LanguageProfile};

fn scalar_shared_source() -> khan::CheckedProgram {
    khan::compile_with_profile(
        "fn main() -> i64 effects [] { 42 }",
        &Limits::default(),
        LanguageProfile::SharedOwnershipExperiment0,
    )
    .unwrap()
}

#[test]
fn shared_source_profile_keeps_old_wire_foreign_and_constant_contracts_closed() {
    let checked = scalar_shared_source();
    let verified = khan::kir::lower(&checked).unwrap();

    assert_eq!(khan::mlir::emit(&verified).unwrap_err().code, "B008");
    let unavailable_driver = khan::mlir::Driver {
        opt: "/nonexistent/khan-sharing-test/mlir-opt".into(),
        translate: "/nonexistent/khan-sharing-test/mlir-translate".into(),
    };
    assert_eq!(
        khan::mlir::emit_returned_with_driver(&verified, None, &unavailable_driver)
            .unwrap_err()
            .code,
        "RL028"
    );
    assert_eq!(
        khan::native::returned_wasm_layout_sha256(&verified)
            .unwrap_err()
            .code,
        "B001"
    );
    assert!(khan::returned_loan_identity::program_digest(&verified, 1_048_576).is_err());
    assert_eq!(
        khan::const_eval::evaluate(&checked, "main", vec![], &Default::default())
            .unwrap_err()
            .code,
        "CE002"
    );
    assert_eq!(
        khan::c_abi::generate_verified(
            &verified,
            &[khan::c_abi::Export {
                function: "main".into(),
                symbol: "khan_test_answer".into(),
            }],
        )
        .unwrap_err()
        .code,
        "C003"
    );
}

#[test]
fn cloned_source_ast_and_kir_do_not_recreate_private_sharing_source_authority() {
    let checked = scalar_shared_source();
    assert!(
        khan::check::check_with_profile(
            checked.program().clone(),
            &Limits::default(),
            LanguageProfile::SharedOwnershipExperiment0,
        )
        .is_err()
    );
    let verified = khan::kir::lower(&checked).unwrap();
    assert!(khan::kir::verify(verified.program().clone(), &Default::default()).is_err());
}
