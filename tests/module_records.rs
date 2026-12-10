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
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    }
}
fn geometry() -> ModuleSource {
    unit(
        "b",
        "geometry",
        "module geometry; pub record Point {pub x i64,y i64} pub fn point()->Point effects [] {2 3 record.new Point} pub fn sum(p Point)->i64 effects [] {p field.get Point x p field.get Point y +}",
        &[],
    )
}
#[test]
fn public_record_with_private_fields_uses_defining_authority() {
    let app = unit(
        "a",
        "app",
        "module app; use geometry as g; fn main() effects [trap host-io] {g.point field.get g.Point x println g.point g.sum println}",
        &[("geometry", "b")],
    );
    let p = compile_package("a", &[app, geometry()], &limits()).unwrap();
    assert_eq!(
        khan::eval::execute(p.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n5\n"
    );
    assert_eq!(p.program().program().type_origins.len(), 1);
}
#[test]
fn private_projection_and_construction_reject() {
    for body in [
        "g.point field.get g.Point y drop",
        "2 3 record.new g.Point drop",
    ] {
        let text = format!("module app; use geometry as g; fn main() effects [] {{{body}}}");
        let e = compile_package(
            "a",
            &[unit("a", "app", &text, &[("geometry", "b")]), geometry()],
            &limits(),
        )
        .unwrap_err();
        assert_eq!(e.diagnostic.code, "M004");
        assert_eq!(e.source_id.as_deref(), Some("a"));
    }
}
#[test]
fn forward_nested_and_empty_records_keep_context() {
    let s = unit(
        "a",
        "app",
        "module app; record Outer{inner Inner} record Inner{value i64} record Empty{} fn main() effects [trap host-io]{41 record.new Inner record.new Outer field.get Outer inner field.get Inner value println record.new Empty dup drop drop}",
        &[],
    );
    let p = compile_package("a", &[s], &limits()).unwrap();
    assert_eq!(p.program().program().types.types.len(), 9);
    assert_eq!(
        khan::eval::execute(p.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "41\n"
    );
}
#[test]
fn ordered_sources_preserve_original_nominal_hash() {
    let a = unit(
        "a",
        "app",
        "module app; use geometry as g; fn main() effects [] {g.point drop}",
        &[("geometry", "b")],
    );
    let b = geometry();
    let x = compile_package("a", &[a.clone(), b.clone()], &limits()).unwrap();
    let y = compile_package("a", &[b.clone(), a], &limits()).unwrap();
    let ty = x.program().program().type_origins[0].ty;
    assert_eq!(
        x.program().type_context().hash_of(ty).unwrap(),
        y.program().type_context().hash_of(ty).unwrap()
    );
    let khan::type_context::TypeDefinition::Record { identity, .. } =
        &x.program().program().types.types[6]
    else {
        panic!()
    };
    assert_eq!(identity.declaration, "Point");
    assert_eq!(
        identity.source_digest,
        khan::digest::sha256_bytes(b.text.as_bytes())
    );
}
#[test]
fn aliases_share_one_actual_descriptor() {
    let a = unit(
        "a",
        "app",
        "module app; use geometry as g; use geometry as h; fn main() effects [] {g.point field.get h.Point x drop}",
        &[("geometry", "b")],
    );
    let p = compile_package("a", &[a, geometry()], &limits()).unwrap();
    assert_eq!(p.program().program().types.types.len(), 7);
}
#[test]
fn nominal_duplicate_byte_sources_rejected_even_unused() {
    let b = geometry();
    let mut c = b.clone();
    c.id = "c".into();
    let a = unit("a", "app", "module app; fn main() effects [] {}", &[]);
    let e = compile_package("a", &[a, b, c], &limits()).unwrap_err();
    assert_eq!(e.diagnostic.code, "M006");
}
#[test]
fn public_interfaces_cannot_expose_private_nominal() {
    for decl in [
        "record Secret{} pub fn leak()->Secret effects [] {record.new Secret}",
        "record Secret{} pub record Public {pub secret Secret}",
    ] {
        let s = format!("module app; {decl} fn main() effects [] {{}}");
        let e = compile_package("a", &[unit("a", "app", &s, &[])], &limits()).unwrap_err();
        assert_eq!(e.diagnostic.code, "M004");
    }
}
#[test]
fn module_type_function_import_and_binding_collisions_reject() {
    for text in [
        "module app; record Thing{} fn Thing() effects [] {} fn main() effects [] {}",
        "module app; record Thing{} fn main(Thing i64) effects [] {}",
        "module app; record Thing{} fn main() effects [] {1 let Thing}",
        "module app; record Thing{} word identity generic [Thing] where [Thing Copy] [Thing -- Thing] effects [] {} fn main() effects [] {}",
    ] {
        let e = compile_package("a", &[unit("a", "app", text, &[])], &limits()).unwrap_err();
        assert!(matches!(e.diagnostic.code, "M006" | "M008" | "G001"));
    }
}
#[test]
fn private_unknown_and_transitive_type_routes_reject() {
    for ty in [
        "g.Hidden",
        "g.other.Point",
        "geometry.Point",
        "__km_t_1_Point",
    ] {
        let text =
            format!("module app; use geometry as g; fn main() effects [] {{record.new {ty} drop}}");
        let mut b = geometry();
        b.text.push_str(" record Hidden{}");
        assert!(
            compile_package(
                "a",
                &[unit("a", "app", &text, &[("geometry", "b")]), b],
                &limits()
            )
            .is_err()
        );
    }
}
#[test]
fn all_unused_type_graphs_and_routes_validate() {
    for text in [
        "module unused; record A {child A}",
        "module unused; record A{field Missing}",
        "module unused; record A{field Buffer<i64>} fn illegal(take a A) effects [] {a dup drop drop}",
        "module unused; record A{x i64,x i64}",
    ] {
        assert!(
            compile_package(
                "a",
                &[
                    unit("a", "app", "module app; fn main() effects [] {}", &[]),
                    unit("b", "unused", text, &[])
                ],
                &limits()
            )
            .is_err()
        );
    }
}
#[test]
fn low_module_type_work_quota_rejects_without_certificate() {
    let mut l = limits();
    l.frontend.max_steps = 1;
    assert!(
        compile_package(
            "a",
            &[unit(
                "a",
                "app",
                "module app; record A{x i64,y i64} fn main() effects []{}",
                &[]
            )],
            &l
        )
        .is_err()
    );
}
#[test]
fn same_record_spelling_from_different_real_units_stays_nominal() {
    let a = unit(
        "a",
        "app",
        "module app; use left as l; use right as r; fn main() effects [host-io trap] {l.make field.get l.Point x println r.make field.get r.Point x println}",
        &[("left", "b"), ("right", "c")],
    );
    let b = unit(
        "b",
        "left",
        "module left; pub record Point{pub x i64} pub fn make()->Point effects [] {2 record.new Point}",
        &[],
    );
    let c = unit(
        "c",
        "right",
        "module right; pub record Point{pub x i64} pub fn make()->Point effects [] {5 record.new Point}",
        &[],
    );
    let p = compile_package("a", &[a, b, c], &limits()).unwrap();
    let o = &p.program().program().type_origins;
    assert_eq!(o.len(), 2);
    assert_ne!(
        p.program().type_context().hash_of(o[0].ty).unwrap(),
        p.program().type_context().hash_of(o[1].ty).unwrap()
    );
    assert_eq!(
        khan::eval::execute(p.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "2\n5\n"
    );
}
#[test]
fn private_error_keeps_original_utf8_source_span() {
    let text = "module app; # λ\nuse geometry as g; fn main() effects [] {g.point field.get g.Point y drop}";
    let e = compile_package(
        "a",
        &[unit("a", "app", text, &[("geometry", "b")]), geometry()],
        &limits(),
    )
    .unwrap_err();
    assert_eq!(e.source_id.as_deref(), Some("a"));
    assert_eq!(e.diagnostic.code, "M004");
    let span = e.diagnostic.span;
    assert!(text.is_char_boundary(span.start) && text.is_char_boundary(span.end));
    assert!(text[span.start..span.end].starts_with("field.get"));
}
#[test]
fn unrelated_buffer_ownership_stays_verified() {
    let p=compile_package("a",&[unit("a","app","module app; record P{x i64} fn main() effects [allocation trap] {1 record.new P drop 1 buffer.new let buffer_value buffer_value buffer.drop}",&[])],&limits()).unwrap();
    assert!(khan::eval::execute(p.program(), "main", vec![], &Default::default()).is_ok());
}
#[test]
fn data_root_still_requires_own_ordinary_zero_signature_main() {
    for text in [
        "module app; use geometry as g; record main{}",
        "module app; fn main()->i64 effects [] {1}",
        "module app; word main generic [T] where [T Copy] [T -- T] effects [] {}",
    ] {
        let e = compile_package(
            "a",
            &[unit("a", "app", text, &[("geometry", "b")]), geometry()],
            &limits(),
        )
        .unwrap_err();
        assert_eq!(e.diagnostic.code, "M008");
    }
}
