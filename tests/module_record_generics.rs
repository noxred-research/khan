use khan::{
    check::LanguageProfile,
    modules::{ModuleLimits, ModuleSource, compile_package},
};
fn unit(id: &str, name: &str, text: &str, routes: &[(&str, &str)]) -> ModuleSource {
    ModuleSource {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}
fn compile(
    app: &str,
    dep: &str,
) -> Result<khan::modules::CheckedPackage, khan::modules::ModuleDiagnostic> {
    compile_package(
        "a",
        &[
            unit("a", "app", app, &[("dep", "b")]),
            unit("b", "dep", dep, &[]),
        ],
        &ModuleLimits {
            language_profile: LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        },
    )
}
#[test]
fn imported_copy_identity_specializes_real_record() {
    let p=compile("module app; use dep as d; fn main() effects [host-io trap] {d.make generic.call d.identity [d.Point] field.get d.Point x println}","module dep; pub record Point{pub x i64,y i64} pub fn make()->Point effects [] {2 3 record.new Point} pub word identity generic [T] where [T Copy] [T -- T] effects [] {}").unwrap();
    assert_eq!(
        khan::eval::execute(p.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n"
    );
    assert_eq!(
        p.program().generics().unwrap().profile(),
        LanguageProfile::DataTypesExperiment0
    );
}
#[test]
fn template_uses_defining_private_field_authority() {
    let p=compile("module app; use dep as d; fn main() effects [host-io trap] {d.make 7 generic.call d.read [i64] println}","module dep; pub record Point{x i64} pub fn make()->Point effects [] {5 record.new Point} pub word read generic [T] where [T Copy] [Point T -- i64] effects [] {drop field.get Point x}").unwrap();
    assert_eq!(
        khan::eval::execute(p.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "5\n"
    );
}
#[test]
fn unused_universal_invalid_template_rejects() {
    assert!(compile("module app; use dep as d; fn main() effects [] {}","module dep; pub record Point{x i64} pub word bad generic [T] where [T Copy] [T -- i64] effects [] {field.get Point x}").is_err());
}
#[test]
fn public_template_private_ground_signature_rejects() {
    let e=compile("module app; use dep as d; fn main() effects [] {}","module dep; record Secret{} pub word bad generic [T] where [T Copy] [Secret T -- T] effects [] {swap drop}").unwrap_err();
    assert_eq!(e.diagnostic.code, "M004");
}
#[test]
fn imported_private_field_abuse_rejects_in_unused_template() {
    let e=compile("module app; use dep as d; word bad generic [T] where [T Copy] [d.Point T -- i64] effects [] {drop field.get d.Point x} fn main() effects [] {}","module dep; pub record Point{x i64}").unwrap_err();
    assert_eq!(e.diagnostic.code, "M004");
    assert_eq!(e.source_id.as_deref(), Some("a"));
}
