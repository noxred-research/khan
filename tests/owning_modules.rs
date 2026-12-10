use khan::{
    check::LanguageProfile,
    modules::{ModuleLimits, ModuleSource, compile_package},
};

fn graph(body: &str) -> Vec<ModuleSource> {
    vec![
        ModuleSource {id:"app".into(), name:"app".into(), text:format!("module app; use storage as s; fn main() effects [allocation trap host-io] {{{body}}}"), imports:[("storage".into(), "storage".into())].into()},
        ModuleSource {id:"storage".into(), name:"storage".into(), text:"module storage; pub record Pair {pub left Buffer<i64>, right Buffer<i64>} pub fn make() -> Pair effects [allocation trap] {1 buffer.new 2 buffer.new record.new Pair} pub fn length(in b Buffer<i64>) -> i64 effects [] {b buffer.len}".into(), imports:Default::default()},
    ]
}
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    }
}

#[test]
fn imported_owner_projection_preserves_source_witness_and_loan_calls() {
    let checked = compile_package(
        "app",
        &graph("s.make let pair pair field.with s.Pair left in {s.length} println"),
        &limits(),
    )
    .unwrap();
    assert_eq!(
        khan::eval::execute(checked.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "1\n"
    );
}

#[test]
fn private_owned_field_cannot_be_projected_by_importer() {
    let error = compile_package(
        "app",
        &graph("s.make field.with s.Pair right in {buffer.len drop}"),
        &limits(),
    )
    .unwrap_err();
    assert_eq!(error.source_id.as_deref(), Some("app"));
    assert_eq!(error.diagnostic.code, "M004");
}
