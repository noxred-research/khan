use khan::{Limits, check::LanguageProfile};
fn kir(source: &str) -> khan::kir::VerifiedProgram {
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    khan::kir::lower(&checked).unwrap()
}
const SOURCE: &str = "record R {data Buffer<i64>,marker i64} fn make(n i64)->R effects [allocation trap] {1 buffer.new n record.new R} fn partial(n i64)->i64 effects [allocation trap] {n make let p p field.take R marker let value 7 p field.init R marker value} fn main() effects [] {}";
#[test]
fn verified_wasm_wrappers_keep_aggregate_helpers_internal_and_initialize_context() {
    let program = kir(SOURCE);
    let emitted =
        khan::native::emit_partial_wasm_llvm(&program, &["partial".into(), "main".into()]).unwrap();
    let ir = &emitted.llvm_ir;
    assert!(!ir.contains("khan_partial_types_register_v1"));
    assert!(!ir.contains("khan_owning_record_rekey"));
    assert!(ir.contains("declare void @khan_partial_owner_txn_v1(ptr, i64)"));
    for name in ["partial", "main"] {
        let physical = khan::native::partial_wasm_export_symbol(name);
        let wrapper = ir
            .split(&format!("@{physical}("))
            .nth(1)
            .unwrap()
            .split('}')
            .next()
            .unwrap();
        assert!(wrapper.find("store i64 1").unwrap() < wrapper.find("call ").unwrap());
    }
    assert!(ir.contains("define internal %khan_partial_"));
    assert!(ir.contains("call %khan_partial_"));
    assert_eq!(
        emitted.layout_sha256,
        khan::native::partial_wasm_layout_sha256(&program).unwrap()
    );
    assert!(ir.contains(&format!(
        "; private partial layout-sha256 {}",
        emitted.layout_sha256
    )));
    assert!(ir.contains("icmp ule i32 %count, 1048576"));
    assert!(ir.contains("@llvm.wasm.memory.size.i32(i32 0)"));
    assert!(ir.contains("noinline optnone"));
}
#[test]
fn native_modes_retain_separate_registration_and_library_gate() {
    let program = kir(SOURCE);
    let ir = khan::native::emit_verified_llvm(&program, Some("main")).unwrap();
    assert!(ir.contains("call i64 @khan_partial_types_register_v1"));
    let err = khan::native::emit_verified_llvm(&program, None).unwrap();
    assert!(err.contains("khan_partial_types_register_v1"));
    let checked = khan::compile_with_profile(
        SOURCE,
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
    .unwrap();
    assert_eq!(
        khan::native::emit_checked_llvm(&checked, "partial")
            .unwrap_err()
            .code,
        "J002"
    );
    let c = khan::c_abi::Export {
        function: "partial".into(),
        symbol: "public_partial".into(),
    };
    assert_eq!(
        khan::c_abi::generate_verified(&program, &[c])
            .unwrap_err()
            .code,
        "C003"
    );
}
#[test]
fn source_authority_and_unsafe_public_interfaces_cannot_select_new_mode() {
    let p = kir(SOURCE);
    assert_eq!(
        khan::native::emit_partial_wasm_llvm(&p, &["missing".into()])
            .err()
            .unwrap()
            .code,
        "B008"
    );
    assert_eq!(
        khan::native::emit_partial_wasm_llvm(&p, &["make".into()])
            .err()
            .unwrap()
            .code,
        "B008"
    );
    assert_eq!(
        khan::native::emit_partial_wasm_llvm(&p, &["partial".into(), "partial".into()])
            .err()
            .unwrap()
            .code,
        "B008"
    );
    assert_eq!(
        khan::native::emit_partial_wasm_llvm(&kir("fn main() effects [] {}"), &["main".into()])
            .err()
            .unwrap()
            .code,
        "B008"
    );
    let bad = "record R {data Buffer<i64>,marker i64} fn main() effects [allocation trap] {1 buffer.new 0 record.new R let p p field.take R marker drop p field.get R marker drop}";
    assert!(
        khan::compile_with_profile(
            bad,
            &Limits::default(),
            LanguageProfile::DataTypesExperiment0
        )
        .is_err()
    );
}
