use khan::{
    ast::{LoanPathStep, ParameterMode as Mode, ResultLoan, Type},
    returned_loan_identity::{ContractError, DOMAIN, MAX_BYTES, encode},
    type_context::{
        Field, NominalIdentity, RawTypeTable, SharedHandleFamily, TypeContext, TypeDefinition,
    },
};

fn loan(input: usize, path: &[usize], mode: Mode) -> Option<ResultLoan> {
    Some(ResultLoan {
        input,
        path: path
            .iter()
            .copied()
            .map(LoanPathStep::RecordField)
            .collect(),
        mode,
    })
}
fn pair_table() -> RawTypeTable {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [7; 32],
            declaration: "Pair".into(),
            arguments: vec![],
        },
        fields: vec![
            Field {
                name: "left".into(),
                ty: 5,
            },
            Field {
                name: "right".into(),
                ty: 5,
            },
        ],
    });
    raw
}

#[test]
fn exact_all_category_bytes_and_digest_are_versioned_and_deterministic() {
    let c = TypeContext::legacy();
    let buffer = c.type_id_of(Type::BufferI64).unwrap();
    let scalar = c.type_id_of(Type::I64).unwrap();
    let outputs = [scalar, buffer.clone(), buffer.clone(), buffer.clone()];
    let relations = [
        None,
        None,
        loan(0, &[], Mode::In),
        loan(0, &[], Mode::InOut),
    ];
    let encoded = encode(
        &c,
        std::slice::from_ref(&buffer),
        &[Mode::InOut],
        &outputs,
        &relations,
        MAX_BYTES,
    )
    .unwrap();
    let mut expected = b"khan-returned-loans\0v2\0".to_vec();
    expected.extend_from_slice(&4u64.to_le_bytes());
    let buffer_hash = c.canonical_hash(&buffer).unwrap();
    for (tag, ty) in [0u8, 1, 2, 3].into_iter().zip(&outputs) {
        expected.push(tag);
        expected.extend_from_slice(&c.canonical_hash(ty).unwrap());
        if tag >= 2 {
            expected.extend_from_slice(&0u64.to_le_bytes());
            expected.extend_from_slice(&buffer_hash);
            expected.extend_from_slice(&0u64.to_le_bytes());
        }
    }
    assert_eq!(encoded.bytes(), expected);
    let expected_digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&expected).into();
    assert_eq!(encoded.digest(), expected_digest);
    assert_eq!(
        encoded,
        encode(
            &c,
            &[buffer],
            &[Mode::InOut],
            &outputs,
            &relations,
            MAX_BYTES
        )
        .unwrap()
    );
    assert_eq!(
        encode(&c, &[], &[], &[], &[], DOMAIN.len() + 8)
            .unwrap()
            .bytes(),
        [DOMAIN, &0u64.to_le_bytes()].concat()
    );
}

#[test]
fn exact_field_contract_binds_declaring_type_and_all_output_ordinals() {
    let c = TypeContext::validate(&pair_table(), &Default::default()).unwrap();
    let inputs = [
        c.type_id_of(Type::I64).unwrap(),
        c.type_id_of(Type::Defined(6)).unwrap(),
    ];
    let outputs = [c.type_id_of(Type::BufferI64).unwrap()];
    let encoded = encode(
        &c,
        &inputs,
        &[Mode::Copy, Mode::In],
        &outputs,
        &[loan(1, &[0], Mode::In)],
        MAX_BYTES,
    )
    .unwrap();
    let mut expected = b"khan-returned-loans\0v2\0".to_vec();
    expected.extend_from_slice(&1u64.to_le_bytes());
    expected.push(2); // Immutable result category.
    expected.extend_from_slice(&c.canonical_hash(&outputs[0]).unwrap());
    expected.extend_from_slice(&1u64.to_le_bytes()); // Input ordinal.
    expected.extend_from_slice(&c.canonical_hash(&inputs[1]).unwrap());
    expected.extend_from_slice(&1u64.to_le_bytes()); // Step count, not byte length.
    expected.push(0); // Authenticated record declaring-type category.
    expected.extend_from_slice(&c.canonical_hash(&inputs[1]).unwrap());
    expected.push(0); // Explicit RecordField step tag.
    expected.extend_from_slice(&0u64.to_le_bytes()); // Field ordinal.
    assert_eq!(encoded.bytes(), expected);
    let expected_digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&expected).into();
    assert_eq!(encoded.digest(), expected_digest);
    assert_eq!(
        encode(
            &c,
            &inputs,
            &[Mode::Copy, Mode::In],
            &outputs,
            &[loan(1, &[0], Mode::In)],
            expected.len()
        )
        .unwrap(),
        encoded
    );
    assert_eq!(
        encode(
            &c,
            &inputs,
            &[Mode::Copy, Mode::In],
            &outputs,
            &[loan(1, &[0], Mode::In)],
            expected.len() - 1
        ),
        Err(ContractError::Budget)
    );
    let right = encode(
        &c,
        &inputs,
        &[Mode::Copy, Mode::In],
        &outputs,
        &[loan(1, &[1], Mode::In)],
        MAX_BYTES,
    )
    .unwrap();
    assert_ne!(encoded.digest(), right.digest());
    let with_copy = encode(
        &c,
        &inputs,
        &[Mode::Copy, Mode::In],
        &[inputs[0].clone(), outputs[0].clone()],
        &[None, loan(1, &[0], Mode::In)],
        MAX_BYTES,
    )
    .unwrap();
    assert_ne!(encoded.digest(), with_copy.digest());
}

#[test]
fn shared_payload_tags_never_alias_a_record_field_named_payload() {
    let mut raw = pair_table();
    if let TypeDefinition::Record { fields, .. } = &mut raw.types[6] {
        fields[0].name = "payload".into();
    }
    let context = TypeContext::validate(&raw, &Default::default()).unwrap();
    let inputs = [context.type_id_of(Type::Defined(6)).unwrap()];
    let outputs = [context.type_id_of(Type::BufferI64).unwrap()];
    encode(
        &context,
        &inputs,
        &[Mode::In],
        &outputs,
        &[loan(0, &[0], Mode::In)],
        MAX_BYTES,
    )
    .unwrap();
    for family in [
        SharedHandleFamily::LocalStrong,
        SharedHandleFamily::LocalWeak,
        SharedHandleFamily::AtomicStrong,
        SharedHandleFamily::AtomicWeak,
    ] {
        let relation = Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::SharedPayload { family }],
            mode: Mode::In,
        });
        assert_eq!(
            encode(
                &context,
                &inputs,
                &[Mode::In],
                &outputs,
                &[relation],
                MAX_BYTES
            ),
            Err(ContractError::UnsupportedFamily)
        );
    }
}

#[test]
fn package_relationship_digest_uses_independent_v2_domain_and_lengths() {
    let checked = khan::compile_with_profile(
        "fn loan(in source Buffer<i64>)->in source Buffer<i64> effects []{source}",
        &khan::Limits::default(),
        khan::check::LanguageProfile::ReturnedLoansExperiment0,
    )
    .unwrap();
    let program = khan::kir::lower(&checked).unwrap();
    let context = checked.type_context();
    let buffer = context.type_id_of(Type::BufferI64).unwrap();
    let hash = context.canonical_hash(&buffer).unwrap();
    let mut function = b"khan-returned-loans\0v2\0".to_vec();
    function.extend_from_slice(&1u64.to_le_bytes());
    function.push(2);
    function.extend_from_slice(&hash);
    function.extend_from_slice(&0u64.to_le_bytes());
    function.extend_from_slice(&hash);
    function.extend_from_slice(&0u64.to_le_bytes());
    let mut expected = b"khan-returned-loans-package-relationships\0v2\0".to_vec();
    expected.extend_from_slice(&1u64.to_le_bytes());
    expected.extend_from_slice(&(function.len() as u64).to_le_bytes());
    expected.extend_from_slice(&function);
    let expected_digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&expected).into();
    assert_eq!(
        khan::returned_loan_identity::program_digest(&program, expected.len()).unwrap(),
        expected_digest
    );
    assert_eq!(
        khan::returned_loan_identity::program_digest(&program, expected.len() - 1),
        Err(ContractError::Budget)
    );
}

#[test]
fn ordinal_category_permission_and_result_type_drift_change_identity() {
    let c = TypeContext::legacy();
    let buffer = c.type_id_of(Type::BufferI64).unwrap();
    let inputs = [buffer.clone(), buffer.clone()];
    let modes = [Mode::InOut, Mode::InOut];
    let outputs = [buffer.clone()];
    let base = encode(
        &c,
        &inputs,
        &modes,
        &outputs,
        &[loan(0, &[], Mode::In)],
        MAX_BYTES,
    )
    .unwrap();
    for relation in [None, loan(1, &[], Mode::In), loan(0, &[], Mode::InOut)] {
        assert_ne!(
            base.digest(),
            encode(&c, &inputs, &modes, &outputs, &[relation], MAX_BYTES)
                .unwrap()
                .digest()
        );
    }
    let a = encode(
        &c,
        &[],
        &[],
        &[c.type_id_of(Type::I64).unwrap()],
        &[None],
        MAX_BYTES,
    )
    .unwrap();
    let b = encode(
        &c,
        &[],
        &[],
        &[c.type_id_of(Type::I32).unwrap()],
        &[None],
        MAX_BYTES,
    )
    .unwrap();
    assert_ne!(a.digest(), b.digest());
}

#[test]
fn source_parameter_renaming_preserves_normalized_relationship_bytes() {
    let encode_source = |name| {
        let checked = khan::compile_with_profile(
            &format!("fn loan(in {name} Buffer<i64>)->in {name} Buffer<i64> effects []{{{name}}}"),
            &khan::Limits::default(),
            khan::check::LanguageProfile::ReturnedLoansExperiment0,
        )
        .unwrap();
        let context = checked.type_context();
        let function = &checked.program().functions[0];
        let inputs: Vec<_> = function
            .inputs
            .iter()
            .map(|ty| context.type_id_of(ty.data().unwrap()).unwrap())
            .collect();
        let outputs: Vec<_> = function
            .outputs
            .iter()
            .map(|ty| context.type_id_of(ty.data().unwrap()).unwrap())
            .collect();
        encode(
            context,
            &inputs,
            &function.input_modes,
            &outputs,
            &function.result_loans,
            MAX_BYTES,
        )
        .unwrap()
    };
    assert_eq!(encode_source("before"), encode_source("after"));
}

#[test]
fn arena_reordering_preserves_canonical_declaring_types_not_physical_indices() {
    let raw = pair_table();
    let c = TypeContext::validate(&raw, &Default::default()).unwrap();
    let mut reordered = raw.clone();
    reordered.types.swap(0, 5);
    if let TypeDefinition::Record { fields, .. } = &mut reordered.types[6] {
        for field in fields {
            field.ty = 0;
        }
    }
    let other = TypeContext::validate(&reordered, &Default::default()).unwrap();
    let contract = |c: &TypeContext| {
        encode(
            c,
            &[
                c.type_id_of(Type::I64).unwrap(),
                c.type_id_of(Type::Defined(6)).unwrap(),
            ],
            &[Mode::Copy, Mode::In],
            &[c.type_id_of(Type::BufferI64).unwrap()],
            &[loan(1, &[0], Mode::In)],
            MAX_BYTES,
        )
        .unwrap()
    };
    assert_eq!(contract(&c), contract(&other));
}

#[test]
fn equal_semantic_hashes_never_supply_foreign_nominal_context_authority() {
    let raw = pair_table();
    let c = TypeContext::validate(&raw, &Default::default()).unwrap();
    let foreign = TypeContext::validate(&raw, &Default::default()).unwrap();
    assert_eq!(c, foreign);
    let own = c.type_id_of(Type::Defined(6)).unwrap();
    let other = foreign.type_id_of(Type::Defined(6)).unwrap();
    assert_eq!(
        c.canonical_hash(&own).unwrap(),
        foreign.canonical_hash(&other).unwrap()
    );
    assert_eq!(
        encode(
            &c,
            &[other],
            &[Mode::In],
            std::slice::from_ref(&own),
            &[loan(0, &[], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::Type)
    );
    assert_eq!(
        encode(
            &c,
            &[own],
            &[Mode::In],
            &[foreign.type_id_of(Type::Defined(6)).unwrap()],
            &[loan(0, &[], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::Type)
    );
    let mut different = pair_table();
    if let TypeDefinition::Record { identity, .. } = &mut different.types[6] {
        identity.declaration = "Other".into();
    }
    let c2 = TypeContext::validate(&different, &Default::default()).unwrap();
    assert_ne!(
        c.hash_of(Type::Defined(6)).unwrap(),
        c2.hash_of(Type::Defined(6)).unwrap()
    );
    let contract = |context: &TypeContext| {
        encode(
            context,
            &[context.type_id_of(Type::Defined(6)).unwrap()],
            &[Mode::In],
            &[context.type_id_of(Type::BufferI64).unwrap()],
            &[loan(0, &[0], Mode::In)],
            MAX_BYTES,
        )
        .unwrap()
    };
    assert_ne!(contract(&c).digest(), contract(&c2).digest());
}

#[test]
fn malformed_relationships_fail_without_partial_encoded_contracts() {
    let c = TypeContext::validate(&pair_table(), &Default::default()).unwrap();
    let pair = c.type_id_of(Type::Defined(6)).unwrap();
    let buffer = c.type_id_of(Type::BufferI64).unwrap();
    let scalar = c.type_id_of(Type::I64).unwrap();
    for (relation, error) in [
        (loan(1, &[0], Mode::In), ContractError::Input),
        (loan(0, &[2], Mode::In), ContractError::Path),
        (loan(0, &[0, 0], Mode::In), ContractError::Path),
        (loan(0, &[], Mode::In), ContractError::Type),
        (loan(0, &[0], Mode::InOut), ContractError::Mode),
        (loan(0, &[0], Mode::Take), ContractError::Mode),
        (loan(0, &[0], Mode::Copy), ContractError::Mode),
    ] {
        assert_eq!(
            encode(
                &c,
                std::slice::from_ref(&pair),
                &[Mode::In],
                std::slice::from_ref(&buffer),
                &[relation],
                MAX_BYTES
            ),
            Err(error)
        );
    }
    assert_eq!(
        encode(
            &c,
            std::slice::from_ref(&pair),
            &[],
            std::slice::from_ref(&buffer),
            &[None],
            MAX_BYTES
        ),
        Err(ContractError::Inventory)
    );
    assert_eq!(
        encode(
            &c,
            std::slice::from_ref(&pair),
            &[Mode::In],
            std::slice::from_ref(&buffer),
            &[],
            MAX_BYTES
        ),
        Err(ContractError::Inventory)
    );
    assert_eq!(
        encode(
            &c,
            std::slice::from_ref(&buffer),
            &[Mode::Take],
            std::slice::from_ref(&buffer),
            &[loan(0, &[], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::Mode)
    );
    assert_eq!(
        encode(
            &c,
            std::slice::from_ref(&scalar),
            &[Mode::Copy],
            std::slice::from_ref(&scalar),
            &[loan(0, &[], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::CopyBoundary)
    );
    assert_eq!(
        encode(&c, &[scalar], &[Mode::In], &[], &[], MAX_BYTES),
        Err(ContractError::Mode)
    );
    assert_eq!(
        encode(
            &c,
            &[pair],
            &[Mode::In],
            &[buffer],
            &[loan(0, &[0], Mode::In)],
            DOMAIN.len()
        ),
        Err(ContractError::Budget)
    );
    assert_eq!(
        encode(&c, &[], &[], &[], &[], MAX_BYTES + 1),
        Err(ContractError::Budget)
    );
    assert_eq!(
        encode(&c, &[], &[], &[], &[], 0),
        Err(ContractError::Budget)
    );
}

#[test]
fn copy_record_paths_and_mutable_octets_are_not_returned_loan_families() {
    let mut raw = pair_table();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [8; 32],
            declaration: "CopyPair".into(),
            arguments: vec![],
        },
        fields: vec![Field {
            name: "value".into(),
            ty: 0,
        }],
    });
    raw.types
        .extend([TypeDefinition::OwnedText, TypeDefinition::OwnedBytes]);
    let c = TypeContext::validate(&raw, &Default::default()).unwrap();
    let copy = c.type_id(7).unwrap();
    let scalar = c.type_id(0).unwrap();
    assert_eq!(
        encode(
            &c,
            &[copy],
            &[Mode::Copy],
            &[scalar],
            &[loan(0, &[0], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::CopyBoundary)
    );
    for index in [8, 9] {
        let octets = c.type_id(index).unwrap();
        assert_eq!(
            encode(
                &c,
                std::slice::from_ref(&octets),
                &[Mode::InOut],
                std::slice::from_ref(&octets),
                &[loan(0, &[], Mode::InOut)],
                MAX_BYTES
            ),
            Err(ContractError::Mode)
        );
        encode(
            &c,
            std::slice::from_ref(&octets),
            &[Mode::InOut],
            std::slice::from_ref(&octets),
            &[loan(0, &[], Mode::In)],
            MAX_BYTES,
        )
        .unwrap();
    }
}

#[test]
fn unreviewed_variant_families_and_excessive_paths_reject() {
    let mut raw = pair_table();
    raw.types.push(TypeDefinition::TaggedUnion {
        identity: NominalIdentity {
            source_digest: [9; 32],
            declaration: "Unsupported".into(),
            arguments: vec![],
        },
        variants: vec![khan::type_context::Variant {
            name: "One".into(),
            fields: vec![Field {
                name: "buffer".into(),
                ty: 5,
            }],
        }],
    });
    let c = TypeContext::validate(&raw, &Default::default()).unwrap();
    let union = c.type_id(7).unwrap();
    assert_eq!(
        encode(
            &c,
            std::slice::from_ref(&union),
            &[Mode::In],
            std::slice::from_ref(&union),
            &[loan(0, &[], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::UnsupportedFamily)
    );
    let pair = c.type_id(6).unwrap();
    assert_eq!(
        encode(
            &c,
            &[pair],
            &[Mode::In],
            &[c.type_id(5).unwrap()],
            &[loan(0, &vec![0; 257], Mode::In)],
            MAX_BYTES
        ),
        Err(ContractError::Budget)
    );
    let legacy = khan::compile("fn answer()->i64{42}").unwrap();
    assert_eq!(
        khan::returned_loan_identity::program_digest(
            &khan::kir::lower(&legacy).unwrap(),
            MAX_BYTES
        ),
        Err(ContractError::Mode)
    );
}
