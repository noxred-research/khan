use khan::{Limits, check::LanguageProfile};
fn compile(body: &str) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(
        &format!(
            "record Pair {{ left Buffer<i64>, right Buffer<i64> }} fn main() effects [allocation trap] {{ {body} }}"
        ),
        &Limits::default(),
        LanguageProfile::DataTypesExperiment0,
    )
}
#[test]
fn owned_construction_and_drop_after_real_trap_use_composite_cursor() {
    compile("trap 1 buffer.new 2 buffer.new record.new Pair drop").unwrap();
}
#[test]
fn duplicated_owner_inside_post_trap_pack_rejects() {
    let e = compile("1 buffer.new let b trap b b record.new Pair drop").unwrap_err();
    assert!(e.code.starts_with('O') || e.code == "E0300", "{e:?}");
}
#[test]
fn moved_record_reference_after_trap_is_not_erased() {
    assert!(
        compile("1 buffer.new 2 buffer.new record.new Pair let p trap p let q p drop").is_err()
    );
}
#[test]
fn omitted_projection_reborrow_balances_real_cursor() {
    compile("trap 1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { buffer.len drop }").unwrap();
}
#[test]
fn trap_inside_projection_retires_view_before_parent_cleanup() {
    compile("1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { buffer.len drop trap p drop }").unwrap_err();
    compile("1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { buffer.len drop trap } ").unwrap();
}
#[test]
fn projected_owner_cannot_escape_or_pack_after_trap() {
    for body in [
        "trap 1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { let child }",
        "trap 1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { 1 buffer.new record.new Pair drop }",
    ] {
        assert!(compile(body).is_err(), "accepted {body}");
    }
}
#[test]
fn forward_branch_view_aliases_remain_borrowed_in_source_and_omission() {
    let body = "1 buffer.new 2 buffer.new record.new Pair let p p field.with Pair left in { true if { buffer.len } else { buffer.len } drop }";
    compile(body).unwrap();
    compile(&format!("trap {body}")).unwrap();
}
#[test]
fn temporary_projection_trap_inventories_the_popped_root_owner() {
    compile("1 buffer.new 2 buffer.new record.new Pair field.with Pair left in { buffer.len drop trap }").unwrap();
}
