use khan::ast::Type;
use khan::type_context::{Field, NominalIdentity, RawTypeTable, TypeContext, TypeDefinition};

fn records() -> RawTypeTable {
    let mut raw = RawTypeTable::legacy();
    for name in ["Point", "Other"] {
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [3; 32],
                declaration: name.into(),
                arguments: vec![],
            },
            fields: vec![Field {
                name: "x".into(),
                ty: 0,
            }],
        });
    }
    raw
}
#[test]
fn raw_ground_queries_derive_copy_without_scalar_or_numeric_admission() {
    let context = TypeContext::validate(&records(), &Default::default()).unwrap();
    let record = Type::Defined(6);
    assert!(context.capabilities_of(record).unwrap().copy);
    assert!(!record.is_copy());
    assert!(!record.is_scalar());
    assert!(!record.is_numeric());
    assert!(!record.is_integer());
    assert_eq!(khan::type_context::primitive_tag(record), None);
    assert_ne!(
        context.hash_of(record).unwrap(),
        context.hash_of(Type::Defined(7)).unwrap()
    );
    assert_eq!(context.ground_type(0).unwrap(), Type::I64);
    assert_eq!(context.ground_type(6).unwrap(), record);
    assert_eq!(context.raw_table(), records());
    assert!(context.type_id_of(Type::Defined(999)).is_err());
    assert!(context.type_id_of(Type::Defined(0)).is_err());
    assert!(context.primitive(record).is_none());
}
#[test]
fn defined_references_cannot_masquerade_as_primitive_descriptors() {
    let mut raw = records();
    raw.types.push(TypeDefinition::Primitive(Type::Defined(6)));
    assert!(matches!(
        TypeContext::validate(&raw, &Default::default()),
        Err(khan::type_context::TypeContextError::InvalidPrimitive { .. })
    ));
}

#[test]
fn record_ownership_and_field_types_are_checked_in_source_omitted_after_trap() {
    use khan::check::LanguageProfile::DataTypesExperiment0;
    for source in [
        "record Owner { b Buffer<i64> } fn main() effects [trap] { trap record.new Owner drop }",
        "record Point { x i64 } fn main() effects [trap] { trap 1 buffer.new record.new Point drop }",
        "record Point { x i64 } fn consume(take b Buffer<i64>) {} fn main() effects [allocation trap] { 1 buffer.new let b trap b consume b buffer.len drop }",
    ] {
        let diagnostic =
            khan::compile_with_profile(source, &Default::default(), DataTypesExperiment0)
                .expect_err("omitted source escaped ownership validation");
        assert!(
            !diagnostic.code.starts_with("E01") && diagnostic.code != "EF001",
            "fixture failed in parsing: {diagnostic}"
        );
        eprintln!(
            "omitted record source rejected: {} {}",
            diagnostic.code, diagnostic.message
        );
    }
}
