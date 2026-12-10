use khan::{
    check::LanguageProfile,
    eval::{RunLimits, execute},
    modules::{ModuleLimits, ModuleSource, compile_package},
};
use std::collections::BTreeMap;

fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    }
}

fn source(text: &str) -> ModuleSource {
    ModuleSource {
        id: "actual-app".into(),
        name: "app".into(),
        text: text.into(),
        imports: BTreeMap::new(),
    }
}

#[test]
fn whole_unit_forward_fields_and_functions_share_actual_type_context() {
    let unit = source(
        "module app; pub record Outer { pub child Later } fn value()->Outer effects [] { 9 record.new Later record.new Outer } pub record Later { pub x i64 } fn main() effects [host-io trap] { value field.get Outer child field.get Later x println }",
    );
    let package = compile_package(&unit.id, std::slice::from_ref(&unit), &limits()).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "9\n"
    );
}

#[test]
fn whole_unit_private_default_fields_remain_accessible_to_defining_functions() {
    let unit = source(
        "module app; pub record A { x i64 } pub fn value()->i64 effects [] { 7 record.new A field.get A x } fn main() effects [host-io trap] { value println }",
    );
    let package = compile_package(&unit.id, std::slice::from_ref(&unit), &limits()).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "7\n"
    );
}

#[test]
fn unknown_forward_type_preserves_original_utf8_byte_span() {
    let text =
        "# λ and UTF-8 stay original\nmodule app; record A { x Missing } fn main() effects [] {}";
    let unit = source(text);
    let error = compile_package(&unit.id, std::slice::from_ref(&unit), &limits()).unwrap_err();
    assert_eq!(error.source_id.as_deref(), Some("actual-app"));
    assert_eq!(
        &text[error.diagnostic.span.start..error.diagnostic.span.end],
        "Missing"
    );
}

#[test]
fn malformed_contextual_modifiers_cannot_be_ordinary_words() {
    for text in [
        "module app; pub pub record A {} fn main() effects [] {}",
        "module app; record A { pub pub x i64 } fn main() effects [] {}",
        "module app; record A { x i64, x i32 } fn main() effects [] {}",
        "module app; record A {} record A {} fn main() effects [] {}",
        "module app; pub extern c fn foreign(); fn main() effects [] {}",
    ] {
        let unit = source(text);
        assert!(
            compile_package(&unit.id, std::slice::from_ref(&unit), &limits()).is_err(),
            "{text}"
        );
    }
}

#[test]
fn field_names_and_function_ordinals_have_distinct_record_namespace() {
    let unit = source(
        "module app; record Empty {} record A { pub x i64 } fn main() effects [host-io trap] { record.new Empty drop 4 record.new A field.get A x println }",
    );
    let package = compile_package(&unit.id, std::slice::from_ref(&unit), &limits()).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "4\n"
    );
}

#[test]
fn old_profiles_reject_module_record_modifiers() {
    let unit = source("module app; pub record A { pub x i64 } fn main() effects [] {}");
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        let mut limits = limits();
        limits.language_profile = profile;
        assert!(compile_package(&unit.id, std::slice::from_ref(&unit), &limits).is_err());
    }
}
