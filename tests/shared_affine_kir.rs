use khan::ast::{InterfaceSort, LoanPathStep, ParameterMode, ResultLoan, SignatureOrigin, Type};
use khan::check::LanguageProfile;
use khan::kir::{
    self, BasicBlock, BlockId, Edge, Function, Instruction, InstructionKind, Program,
    SourceInterface, Terminator, Value, ValueId,
};
use khan::shared_source_types::{self, SourceTypeLimits, SourceTypes};
use khan::type_context::{OwnershipShapeLimits, SharedHandleFamily, TypeDefinition};

fn source(text: &str, roots: &[&str]) -> SourceTypes {
    shared_source_types::compile(text, roots, &SourceTypeLimits::default()).unwrap()
}
fn ty(source: &SourceTypes, root: usize) -> Type {
    source
        .context()
        .ground_type_of(&source.roots()[root])
        .unwrap()
}
fn value(id: usize, ty: impl Into<InterfaceSort>) -> Value {
    Value {
        id: ValueId(id),
        ty: ty.into(),
    }
}
fn instruction(kind: InstructionKind) -> Instruction {
    Instruction {
        kind,
        span: Default::default(),
    }
}
fn moved(input: Value, output: Value) -> Instruction {
    instruction(InstructionKind::OwnerMove { input, output })
}
fn dropped(owner: Value) -> Instruction {
    instruction(InstructionKind::OwnerDrop {
        owner,
        conditional: false,
    })
}
fn block(
    id: usize,
    parameters: Vec<Value>,
    instructions: Vec<Instruction>,
    terminator: Terminator,
) -> BasicBlock {
    BasicBlock {
        id: BlockId(id),
        parameters,
        instructions,
        terminator,
    }
}
fn program(
    source: &SourceTypes,
    parameters: Vec<Value>,
    modes: Vec<ParameterMode>,
    outputs: Vec<InterfaceSort>,
    instructions: Vec<Instruction>,
    returned: Vec<Value>,
) -> Program {
    Program {
        controls: vec![],
        types: source.context().raw_table(),
        profile: LanguageProfile::ReturnedLoansExperiment0,
        source_interfaces: [(
            "f".into(),
            SourceInterface {
                signature_origin: SignatureOrigin::Explicit,
                declared_effects: None,
                export_allowed: false,
            },
        )]
        .into(),
        functions: vec![Function {
            name: "f".into(),
            inputs: parameters.iter().map(|v| v.ty).collect(),
            input_modes: modes,
            result_loans: vec![None; outputs.len()],
            outputs,
            entry: BlockId(0),
            source_names: Default::default(),
            blocks: vec![block(
                0,
                parameters,
                instructions,
                Terminator::Return(returned),
            )],
        }],
    }
}
fn verify(
    source: &SourceTypes,
    program: Program,
) -> Result<kir::SharedAffineProgram, khan::Diagnostic> {
    kir::verify_shared_affine(source, source.roots(), program, &Default::default())
}
fn transfer(source: &SourceTypes, root: usize) -> Program {
    let a = value(0, ty(source, root));
    let b = value(1, a.ty);
    program(
        source,
        vec![a],
        vec![ParameterMode::Take],
        vec![a.ty],
        vec![moved(a, b)],
        vec![b],
    )
}
fn assert_exit(proof: &kir::SharedAffineProgram, returned: usize) {
    let exits = proof.ownership("f").unwrap().exit_summaries();
    let actual: std::collections::BTreeSet<_> = exits
        .iter()
        .map(|exit| {
            (
                exit.retained_allocations,
                exit.returned_allocations,
                exit.pending_jobs,
                exit.quarantined_jobs,
            )
        })
        .collect();
    assert_eq!(
        actual,
        std::collections::BTreeSet::from([(0, returned, 0, 0)])
    );
}

fn assert_source_relation(
    proof: &kir::SharedAffineProgram,
    function: &str,
    input: usize,
    path: &[LoanPathStep],
    kind: khan::ownership::LoanKind,
    region: u32,
) {
    for exit in proof.ownership(function).unwrap().exit_summaries() {
        let relation = exit
            .source_returned_borrows
            .iter()
            .find(|relation| relation.input_ordinal() == input && relation.path() == path)
            .expect("exact source-relative returned relation");
        assert_eq!(relation.kind(), kind);
        assert_eq!(relation.region(), khan::ownership::Region(region));
        assert_eq!(relation.owner_input_ordinal(), input);
        assert!(
            relation
                .projection()
                .target()
                .alternatives()
                .contains(relation.shape())
        );
        let families: Vec<_> = relation
            .payload_chain()
            .map(|(handle, _, _)| handle.shared_handle().unwrap().0)
            .collect();
        let expected: Vec<_> = path
            .iter()
            .filter_map(|step| match step {
                LoanPathStep::SharedPayload { family } => Some(*family),
                LoanPathStep::RecordField(_) => None,
            })
            .collect();
        assert_eq!(families, expected);
    }
}
fn assert_owned_results(
    proof: &kir::SharedAffineProgram,
    function: &str,
    expected: &[(usize, InterfaceSort, &[usize])],
) {
    let certificate = proof.ownership(function).unwrap();
    assert!(!certificate.exit_summaries().is_empty());
    for exit in certificate.exit_summaries() {
        assert_eq!(exit.source_owned_results.len(), expected.len());
        let mut places = std::collections::BTreeSet::new();
        for &(ordinal, ty, dependencies) in expected {
            let mut results = exit
                .source_owned_results
                .iter()
                .filter(|result| result.result_ordinal() == ordinal);
            let result = results.next().expect("owned source result ordinal");
            assert!(results.next().is_none(), "duplicate owned source result");
            assert!(places.insert(result.result()), "owner returned twice");
            assert_eq!(result.shape().ground_type(), ty.data().unwrap());
            assert!(result.shape().belongs_to(proof.type_context()));
            assert_eq!(result.input_dependencies(), dependencies);
        }
    }
}

#[test]
fn four_exact_families_move_return_and_drop_as_one_obligation() {
    let source = source(
        "",
        &[
            "LocalShared[i64]",
            "LocalWeak[i64]",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
        ],
    );
    let families = [
        SharedHandleFamily::LocalStrong,
        SharedHandleFamily::LocalWeak,
        SharedHandleFamily::AtomicStrong,
        SharedHandleFamily::AtomicWeak,
    ];
    for (root, family) in families.into_iter().enumerate() {
        let proof = verify(&source, transfer(&source, root)).unwrap();
        let inputs = proof.ownership("f").unwrap().source_inputs();
        assert_eq!(inputs.len(), 1);
        let shape = &inputs[0].shape().alternatives()[0];
        assert_eq!(shape.leaf_count(), 1);
        assert!(!shape.is_copy());
        assert_eq!(shape.shared_handle().unwrap().0, family);
        assert_exit(&proof, 1);
        let a = value(0, ty(&source, root));
        assert_exit(
            &verify(
                &source,
                program(
                    &source,
                    vec![a],
                    vec![ParameterMode::Take],
                    vec![],
                    vec![dropped(a)],
                    vec![],
                ),
            )
            .unwrap(),
            0,
        );
    }
}

#[test]
fn recursive_weak_backedge_is_not_recursive_unique_payload_footprint() {
    let source = source(
        "record Node { value i64, back AtomicWeak[Node] }",
        &["Node", "AtomicWeak[Node]", "AtomicShared[Node]"],
    );
    for root in 0..3 {
        let proof = verify(&source, transfer(&source, root)).unwrap();
        assert_eq!(
            proof.ownership("f").unwrap().source_inputs()[0]
                .shape()
                .alternatives()[0]
                .leaf_count(),
            1
        );
        assert_exit(&proof, 1);
    }
    let handle = source
        .context()
        .affine_handle_shape(
            ty(&source, 1),
            OwnershipShapeLimits {
                max_depth: 1,
                max_leaves: 1,
                max_edges: 0,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(handle.leaf_paths(), vec![Vec::<usize>::new()]);
    assert_eq!(handle.field_count(), 0);
    assert!(handle.project(&[0]).is_none());
    let (_, payload) = handle.shared_handle().unwrap();
    assert_eq!(payload, source.roots()[0]);
    assert!(
        source
            .context()
            .ownership_shape(ty(&source, 1), Default::default())
            .is_err()
    );
}

#[test]
fn handle_payload_record_resources_do_not_add_handle_obligations() {
    let source = source(
        "record Payload { left Text, right Bytes }",
        &["AtomicShared[Payload]", "LocalWeak[Payload]"],
    );
    for root in 0..2 {
        let proof = verify(&source, transfer(&source, root)).unwrap();
        assert_eq!(
            proof.ownership("f").unwrap().source_inputs()[0]
                .shape()
                .alternatives()[0]
                .leaf_count(),
            1
        );
        assert_exit(&proof, 1);
    }
}

#[test]
fn record_pack_move_return_and_partial_field_transfer_preserve_each_owner() {
    let source = source(
        "record Pair { left AtomicShared[i64], right AtomicWeak[i64], marker i64 }",
        &["Pair", "AtomicShared[i64]", "AtomicWeak[i64]"],
    );
    let a = value(0, ty(&source, 1));
    let b = value(1, ty(&source, 2));
    let marker = value(2, Type::I64);
    let pair = value(3, ty(&source, 0));
    let output = value(4, pair.ty);
    let packed = program(
        &source,
        vec![a, b, marker],
        vec![
            ParameterMode::Take,
            ParameterMode::Take,
            ParameterMode::Copy,
        ],
        vec![pair.ty],
        vec![
            instruction(InstructionKind::OwnerRecordConstruct {
                output: pair,
                fields: vec![a, b, marker],
            }),
            moved(pair, output),
        ],
        vec![output],
    );
    assert_exit(&verify(&source, packed).unwrap(), 2);

    let parent = value(0, pair.ty);
    let next = value(1, pair.ty);
    let field = value(2, a.ty);
    let field_out = value(3, a.ty);
    let partial = program(
        &source,
        vec![parent],
        vec![ParameterMode::Take],
        vec![a.ty],
        vec![
            instruction(InstructionKind::OwnerFieldTake {
                parent_in: parent,
                parent_out: next,
                output: field,
                path: vec![0],
            }),
            moved(field, field_out),
            dropped(next),
        ],
        vec![field_out],
    );
    assert_exit(&verify(&source, partial).unwrap(), 1);
}

#[test]
fn duplicate_record_owners_wrong_fields_and_wrong_payloads_reject() {
    let source = source(
        "record Pair { left AtomicShared[i64], right AtomicShared[i64] }",
        &[
            "Pair",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
            "AtomicShared[i32]",
            "LocalShared[i64]",
        ],
    );
    let a = value(0, ty(&source, 1));
    let pair = value(2, ty(&source, 0));
    for fields in [vec![a, a], vec![a], vec![]] {
        let p = program(
            &source,
            vec![a],
            vec![ParameterMode::Take],
            vec![],
            vec![
                instruction(InstructionKind::OwnerRecordConstruct {
                    output: pair,
                    fields,
                }),
                dropped(pair),
            ],
            vec![],
        );
        assert!(verify(&source, p).is_err());
    }
    for wrong in 2..5 {
        let b = value(1, ty(&source, wrong));
        let p = program(
            &source,
            vec![a, b],
            vec![ParameterMode::Take; 2],
            vec![],
            vec![
                instruction(InstructionKind::OwnerRecordConstruct {
                    output: pair,
                    fields: vec![a, b],
                }),
                dropped(pair),
            ],
            vec![],
        );
        assert!(verify(&source, p).is_err());
        let p = program(
            &source,
            vec![a],
            vec![ParameterMode::Take],
            vec![b.ty],
            vec![moved(a, b)],
            vec![b],
        );
        assert!(verify(&source, p).is_err());
    }
}

#[test]
fn moves_are_affine_and_cannot_copy_scalar_payload_handles() {
    let source = source("", &["AtomicShared[i64]"]);
    let a = value(0, ty(&source, 0));
    let b = value(1, a.ty);
    let c = value(2, a.ty);
    for instructions in [
        vec![moved(a, b), dropped(a), dropped(b)],
        vec![moved(a, b), moved(a, c), dropped(b), dropped(c)],
        vec![dropped(a), moved(a, b), dropped(b)],
    ] {
        assert!(
            verify(
                &source,
                program(
                    &source,
                    vec![a],
                    vec![ParameterMode::Take],
                    vec![],
                    instructions,
                    vec![]
                )
            )
            .is_err()
        );
    }
    assert!(
        verify(
            &source,
            program(
                &source,
                vec![a],
                vec![ParameterMode::Copy],
                vec![],
                vec![dropped(a)],
                vec![]
            )
        )
        .is_err()
    );
    let mut duplicate_return = transfer(&source, 0);
    duplicate_return.functions[0].outputs.push(a.ty);
    duplicate_return.functions[0].result_loans.push(None);
    duplicate_return.functions[0].blocks[0].terminator = Terminator::Return(vec![b, b]);
    assert!(verify(&source, duplicate_return).is_err());
}

#[test]
fn handle_binding_borrows_pin_owner_until_view_end() {
    let source = source("", &["LocalWeak[i64]", "AtomicShared[i64]"]);
    for root in 0..2 {
        let a = value(0, ty(&source, root));
        let view = value(1, a.ty);
        for mode in [ParameterMode::In, ParameterMode::InOut] {
            let borrow = instruction(InstructionKind::ViewBorrow {
                output: view,
                input: a,
                path: vec![],
                mode,
            });
            let end = instruction(InstructionKind::ViewEnd {
                input: view,
                conditional: false,
            });
            let lawful = program(
                &source,
                vec![a],
                vec![ParameterMode::Take],
                vec![],
                vec![borrow.clone(), end.clone(), dropped(a)],
                vec![],
            );
            assert_exit(&verify(&source, lawful).unwrap(), 0);
            let borrowed_drop = program(
                &source,
                vec![a],
                vec![ParameterMode::Take],
                vec![],
                vec![borrow, dropped(a), end],
                vec![],
            );
            assert!(verify(&source, borrowed_drop).is_err());
        }
        assert!(
            verify(
                &source,
                program(
                    &source,
                    vec![a],
                    vec![ParameterMode::In],
                    vec![],
                    vec![dropped(a)],
                    vec![]
                )
            )
            .is_err()
        );
    }
}

#[test]
fn borrowed_binding_return_uses_existing_input_relative_kernel_contract() {
    let source = source("", &["AtomicWeak[i64]"]);
    let a = value(0, ty(&source, 0));
    let view = value(1, a.ty);
    let mut p = program(
        &source,
        vec![a],
        vec![ParameterMode::In],
        vec![a.ty],
        vec![instruction(InstructionKind::ViewBorrow {
            output: view,
            input: a,
            path: vec![],
            mode: ParameterMode::In,
        })],
        vec![view],
    );
    p.functions[0].result_loans = vec![Some(ResultLoan {
        input: 0,
        path: vec![],
        mode: ParameterMode::In,
    })];
    let proof = verify(&source, p.clone()).unwrap();
    let exits = proof.ownership("f").unwrap().exit_summaries();
    assert_source_relation(&proof, "f", 0, &[], khan::ownership::LoanKind::Shared, 0);
    assert_eq!(exits[0].returned_allocations, 0);
    for family in [
        khan::type_context::SharedHandleFamily::LocalStrong,
        khan::type_context::SharedHandleFamily::LocalWeak,
        khan::type_context::SharedHandleFamily::AtomicStrong,
        khan::type_context::SharedHandleFamily::AtomicWeak,
    ] {
        let mut forged = p.clone();
        forged.functions[0].result_loans[0].as_mut().unwrap().path =
            vec![LoanPathStep::SharedPayload { family }];
        assert_eq!(verify(&source, forged).unwrap_err().code, "RL005");
    }
    p.functions[0].result_loans[0].as_mut().unwrap().mode = ParameterMode::InOut;
    assert!(verify(&source, p).is_err());
}

fn diamond(source: &SourceTypes) -> Program {
    let a = value(0, ty(source, 0));
    let condition = value(1, Type::Bool);
    let left = value(2, a.ty);
    let right = value(3, a.ty);
    let joined = value(4, a.ty);
    let output = value(5, a.ty);
    let mut p = program(
        source,
        vec![a, condition],
        vec![ParameterMode::Take, ParameterMode::Copy],
        vec![a.ty],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![a, condition],
            vec![],
            Terminator::Branch {
                condition,
                then_edge: Edge {
                    target: BlockId(1),
                    arguments: vec![],
                },
                else_edge: Edge {
                    target: BlockId(2),
                    arguments: vec![],
                },
            },
        ),
        block(
            1,
            vec![],
            vec![moved(a, left)],
            Terminator::Jump(Edge {
                target: BlockId(3),
                arguments: vec![left],
            }),
        ),
        block(
            2,
            vec![],
            vec![moved(a, right)],
            Terminator::Jump(Edge {
                target: BlockId(3),
                arguments: vec![right],
            }),
        ),
        block(
            3,
            vec![joined],
            vec![moved(joined, output)],
            Terminator::Return(vec![output]),
        ),
    ];
    p
}

#[test]
fn lawful_handle_and_record_diamonds_transfer_one_common_obligation_set() {
    let handle = source("", &["AtomicShared[i64]"]);
    assert_exit(&verify(&handle, diamond(&handle)).unwrap(), 1);
    let record = source(
        "record Pair { left AtomicShared[i64], right LocalWeak[i64] }",
        &["Pair"],
    );
    assert_exit(&verify(&record, diamond(&record)).unwrap(), 2);
}

#[test]
fn malformed_joins_and_one_sided_consumption_reject() {
    let source = source("", &["AtomicShared[i64]"]);
    let good = diamond(&source);
    let mut missing = good.clone();
    if let Terminator::Jump(edge) = &mut missing.functions[0].blocks[2].terminator {
        edge.arguments.clear();
    }
    assert!(verify(&source, missing).is_err());
    let mut consumed = good.clone();
    consumed.functions[0].blocks[2]
        .instructions
        .insert(0, dropped(value(0, ty(&source, 0))));
    assert!(verify(&source, consumed).is_err());
    let mut stale = good;
    stale.functions[0].blocks[3].instructions[0] =
        moved(value(0, ty(&source, 0)), value(5, ty(&source, 0)));
    assert!(verify(&source, stale).is_err());
}

#[test]
fn payload_projections_reject_but_source_bound_owner_calls_transfer() {
    let source = source(
        "record Payload { storage Text }",
        &["AtomicShared[Payload]", "Payload"],
    );
    let a = value(0, ty(&source, 0));
    let payload = value(1, ty(&source, 1));
    let p = program(
        &source,
        vec![a],
        vec![ParameterMode::Take],
        vec![],
        vec![
            instruction(InstructionKind::ViewBorrow {
                output: payload,
                input: a,
                path: vec![0],
                mode: ParameterMode::In,
            }),
            instruction(InstructionKind::ViewEnd {
                input: payload,
                conditional: false,
            }),
            dropped(a),
        ],
        vec![],
    );
    assert!(verify(&source, p).is_err());
    let mut returned_payload = program(
        &source,
        vec![a],
        vec![ParameterMode::In],
        vec![payload.ty],
        vec![],
        vec![a],
    );
    returned_payload.functions[0].result_loans = vec![Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::RecordField(0)],
        mode: ParameterMode::In,
    })];
    assert!(verify(&source, returned_payload).is_err());
    let argument = value(1, a.ty);
    let result = value(2, a.ty);
    let returned = value(3, a.ty);
    let mut call = program(
        &source,
        vec![a],
        vec![ParameterMode::Take],
        vec![a.ty],
        vec![
            moved(a, argument),
            instruction(InstructionKind::Call {
                callee: "identity".into(),
                arguments: vec![argument],
                outputs: vec![result],
            }),
            moved(result, returned),
        ],
        vec![returned],
    );
    let mut identity = transfer(&source, 0).functions.remove(0);
    identity.name = "identity".into();
    call.functions.push(identity);
    call.source_interfaces
        .insert("identity".into(), call.source_interfaces["f"].clone());
    assert_exit(&verify(&source, call.clone()).unwrap(), 1);
    let mut missing_move = call;
    missing_move.functions[0].blocks[0].instructions.remove(0);
    if let InstructionKind::Call { arguments, .. } =
        &mut missing_move.functions[0].blocks[0].instructions[0].kind
    {
        arguments[0] = a;
    }
    assert!(verify(&source, missing_move).is_err());
}

#[test]
fn exact_requested_root_provenance_and_table_identity_are_required() {
    let first = source(
        "record Box { h AtomicShared[i64] }",
        &["Box", "AtomicShared[i64]"],
    );
    let foreign = source(
        "record Box { h AtomicShared[i64] }",
        &["Box", "AtomicShared[i64]"],
    );
    assert!(
        kir::verify_shared_affine(
            &first,
            foreign.roots(),
            transfer(&first, 0),
            &Default::default()
        )
        .is_err()
    );
    assert!(first.context().ground_type_of(&foreign.roots()[0]).is_err());
    let raw = khan::type_context::TypeContext::validate(
        &first.context().raw_table(),
        &Default::default(),
    )
    .unwrap();
    let root = raw.type_id_of(ty(&first, 0)).unwrap();
    assert!(
        kir::verify_shared_affine(&first, &[root], transfer(&first, 0), &Default::default())
            .is_err()
    );
    // A handle root does not authorize operations on its payload's type.
    let only_handle = source(
        "record Payload { storage Text }",
        &["AtomicShared[Payload]", "Payload"],
    );
    assert!(
        kir::verify_shared_affine(
            &only_handle,
            &only_handle.roots()[..1],
            transfer(&only_handle, 1),
            &Default::default()
        )
        .is_err()
    );
    let mut changed = transfer(&first, 0);
    if let TypeDefinition::Record { identity, .. } = &mut changed.types.types[match ty(&first, 0) {
        Type::Defined(i) => i,
        _ => unreachable!(),
    }] {
        identity.source_digest[0] ^= 1;
    }
    assert!(verify(&first, changed).is_err());
}

#[test]
fn malformed_ssa_rejects_without_a_certificate() {
    let source = self::source("", &["AtomicShared[i64]"]);
    let mut missing = transfer(&source, 0);
    missing.functions[0].blocks[0].instructions[0] =
        moved(value(99, ty(&source, 0)), value(1, ty(&source, 0)));
    assert!(verify(&source, missing).is_err());
    let mut duplicate = transfer(&source, 0);
    duplicate.functions[0].blocks[0].instructions[0] =
        moved(value(0, ty(&source, 0)), value(0, ty(&source, 0)));
    assert!(verify(&source, duplicate).is_err());
    let mut wrong_type = transfer(&source, 0);
    wrong_type.functions[0].blocks[0].terminator = Terminator::Return(vec![value(1, Type::I64)]);
    assert!(verify(&source, wrong_type).is_err());
}

#[test]
fn verification_limits_reject_without_partial_certificate() {
    let source = source(
        "record Pair { a AtomicShared[i64], b AtomicWeak[i64] }",
        &["Pair"],
    );
    for dimension in 0..8 {
        let mut limits = kir::VerificationLimits::default();
        match dimension {
            0 => limits.max_functions = 0,
            1 => limits.max_blocks = 0,
            2 => limits.max_values = 0,
            3 => limits.max_steps = 0,
            4 => limits.max_metadata_bytes = 0,
            5 => limits.max_steps = 1,
            6 => limits.max_metadata_bytes = 1,
            _ => limits.max_values = source.context().len() - 1,
        }
        assert!(
            kir::verify_shared_affine(&source, source.roots(), transfer(&source, 0), &limits)
                .is_err()
        );
    }
    assert!(
        source
            .context()
            .affine_handle_shape(
                ty(&source, 0),
                OwnershipShapeLimits {
                    max_leaves: 1,
                    ..Default::default()
                }
            )
            .is_err()
    );
}

#[test]
fn legacy_executable_verifier_and_effect_paths_still_reject_unused_shared_entries() {
    let source = source("", &["AtomicShared[i64]"]);
    let shared = transfer(&source, 0);
    assert!(verify(&source, shared.clone()).is_ok());
    assert!(kir::verify(shared, &Default::default()).is_err());
    let scalar = program(&source, vec![], vec![], vec![], vec![], vec![]);
    assert!(kir::verify(scalar.clone(), &Default::default()).is_err());
    assert!(khan::effects::analyze_kir(&scalar, &Default::default(), &Default::default()).is_err());
    assert!(khan::compile("fn f(take h AtomicShared[i64]) { h drop }").is_err());
}

#[test]
fn record_field_borrows_pin_binding_without_exposing_payload() {
    let source = source(
        "record Box { h AtomicShared[i64] }",
        &["Box", "AtomicShared[i64]"],
    );
    let owner = value(0, ty(&source, 0));
    let view = value(1, ty(&source, 1));
    let begin = instruction(InstructionKind::ViewBorrow {
        output: view,
        input: owner,
        path: vec![0],
        mode: ParameterMode::In,
    });
    let end = instruction(InstructionKind::ViewEnd {
        input: view,
        conditional: false,
    });
    assert_exit(
        &verify(
            &source,
            program(
                &source,
                vec![owner],
                vec![ParameterMode::Take],
                vec![],
                vec![begin.clone(), end.clone(), dropped(owner)],
                vec![],
            ),
        )
        .unwrap(),
        0,
    );
    assert!(
        verify(
            &source,
            program(
                &source,
                vec![owner],
                vec![ParameterMode::Take],
                vec![],
                vec![begin, dropped(owner), end,],
                vec![]
            )
        )
        .is_err()
    );
    for path in [vec![1], vec![0, 0]] {
        assert!(
            verify(
                &source,
                program(
                    &source,
                    vec![owner],
                    vec![ParameterMode::Take],
                    vec![],
                    vec![
                        instruction(InstructionKind::ViewBorrow {
                            output: view,
                            input: owner,
                            path,
                            mode: ParameterMode::In
                        }),
                        instruction(InstructionKind::ViewEnd {
                            input: view,
                            conditional: false
                        }),
                        dropped(owner),
                    ],
                    vec![]
                )
            )
            .is_err()
        );
    }
}

#[test]
fn record_handle_replacement_and_reinitialization_reuse_exact_kernel_paths() {
    let source = source(
        "record Box { h AtomicWeak[i64] }",
        &["Box", "AtomicWeak[i64]"],
    );
    let parent = value(0, ty(&source, 0));
    let incoming = value(1, ty(&source, 1));
    let next = value(2, parent.ty);
    let extracted = value(3, incoming.ty);
    let hole = value(4, parent.ty);
    let full = value(5, parent.ty);
    let output = value(6, parent.ty);
    let p = program(
        &source,
        vec![parent, incoming],
        vec![ParameterMode::Take; 2],
        vec![parent.ty],
        vec![
            instruction(InstructionKind::OwnerFieldReplace {
                parent_in: parent,
                parent_out: next,
                incoming,
                path: vec![0],
            }),
            instruction(InstructionKind::OwnerFieldTake {
                parent_in: next,
                parent_out: hole,
                output: extracted,
                path: vec![0],
            }),
            instruction(InstructionKind::OwnerFieldInit {
                parent_in: hole,
                parent_out: full,
                incoming: extracted,
                path: vec![0],
            }),
            moved(full, output),
        ],
        vec![output],
    );
    assert_exit(&verify(&source, p).unwrap(), 1);
}

#[test]
fn repeated_authenticated_roots_cannot_bypass_retained_metadata_budget() {
    let source = source("", &["LocalWeak[i64]"]);
    let roots = vec![source.roots()[0].clone(); 4096];
    let limits = kir::VerificationLimits {
        max_metadata_bytes: 32 * 1024,
        ..Default::default()
    };
    let error =
        kir::verify_shared_affine(&source, &roots, transfer(&source, 0), &limits).unwrap_err();
    assert_eq!(error.code, "ST900");
    let admitted = kir::VerificationLimits {
        max_metadata_bytes: 128 * 1024,
        ..Default::default()
    };
    let proof =
        kir::verify_shared_affine(&source, &roots, transfer(&source, 0), &admitted).unwrap();
    assert_exit(&proof, 1);
}

#[test]
fn count_primitives_preserve_inputs_and_return_distinct_owned_tokens() {
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[i64]");
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&strong_name, &weak_name]);
        let strong = value(0, ty(&source, 0));
        let weak = value(1, ty(&source, 1));
        let retained = value(2, strong.ty);
        let downgraded = value(3, weak.ty);
        let weak_retained = value(4, weak.ty);
        let empty = value(5, weak.ty);
        let returned = value(6, strong.ty);
        for mode in [ParameterMode::In, ParameterMode::Take] {
            let mut body = vec![
                instruction(InstructionKind::SharedRetain {
                    input: strong,
                    output: retained,
                }),
                instruction(InstructionKind::SharedDowngrade {
                    input: strong,
                    output: downgraded,
                }),
                instruction(InstructionKind::WeakRetain {
                    input: weak,
                    output: weak_retained,
                }),
                instruction(InstructionKind::WeakEmpty { output: empty }),
                instruction(InstructionKind::SharedDrop { input: downgraded }),
                instruction(InstructionKind::SharedDrop {
                    input: weak_retained,
                }),
                instruction(InstructionKind::SharedDrop { input: empty }),
            ];
            if mode == ParameterMode::Take {
                body.push(instruction(InstructionKind::SharedDrop { input: strong }));
                body.push(instruction(InstructionKind::SharedDrop { input: weak }));
            }
            body.push(moved(retained, returned));
            let p = program(
                &source,
                vec![strong, weak],
                vec![mode; 2],
                vec![strong.ty],
                body,
                vec![returned],
            );
            assert_exit(&verify(&source, p.clone()).unwrap(), 1);
            if mode == ParameterMode::In {
                for borrowed in [strong, weak] {
                    let mut invalid = p.clone();
                    invalid.functions[0].blocks[0]
                        .instructions
                        .push(instruction(InstructionKind::SharedDrop { input: borrowed }));
                    assert!(verify(&source, invalid).is_err());
                }
            }
            assert!(kir::verify(p, &Default::default()).is_err());
        }
    }
}

#[test]
fn count_primitives_cannot_cross_family_payload_or_strength_with_consistent_ssa() {
    let source = source(
        "",
        &[
            "LocalShared[i64]",
            "LocalWeak[i64]",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
            "LocalWeak[i32]",
            "AtomicWeak[i32]",
        ],
    );
    for strong_root in [0, 2] {
        let input = value(0, ty(&source, strong_root));
        for weak_root in [1, 3, 4, 5] {
            let output = value(1, ty(&source, weak_root));
            let returned = value(2, output.ty);
            let p = program(
                &source,
                vec![input],
                vec![ParameterMode::In],
                vec![output.ty],
                vec![
                    instruction(InstructionKind::SharedDowngrade { input, output }),
                    moved(output, returned),
                ],
                vec![returned],
            );
            if weak_root == strong_root + 1 {
                assert_exit(&verify(&source, p).unwrap(), 1);
            } else {
                assert!(verify(&source, p).is_err());
            }
        }
        let weak = value(1, ty(&source, strong_root + 1));
        let returned_weak = value(2, weak.ty);
        let returned_strong = value(2, input.ty);
        let invalid_retain = program(
            &source,
            vec![input],
            vec![ParameterMode::In],
            vec![weak.ty],
            vec![
                instruction(InstructionKind::SharedRetain {
                    input,
                    output: weak,
                }),
                moved(weak, returned_weak),
            ],
            vec![returned_weak],
        );
        assert!(verify(&source, invalid_retain).is_err());
        let invalid_weak = program(
            &source,
            vec![weak],
            vec![ParameterMode::In],
            vec![input.ty],
            vec![
                instruction(InstructionKind::WeakRetain {
                    input: weak,
                    output: input,
                }),
                moved(input, returned_strong),
            ],
            vec![returned_strong],
        );
        assert!(verify(&source, invalid_weak).is_err());
        let invalid_empty = program(
            &source,
            vec![],
            vec![],
            vec![input.ty],
            vec![
                instruction(InstructionKind::WeakEmpty { output: input }),
                moved(input, returned_strong),
            ],
            vec![returned_strong],
        );
        assert!(verify(&source, invalid_empty).is_err());
    }
}

#[test]
fn count_reads_use_actual_shared_view_authority_and_preserve_returned_controls() {
    let source = source("", &["LocalShared[i64]", "AtomicShared[i64]"]);
    for root in 0..2 {
        let owner = value(0, ty(&source, root));
        let view = value(1, owner.ty);
        let retained = value(2, owner.ty);
        let returned = value(3, owner.ty);
        for input_mode in [ParameterMode::Take, ParameterMode::InOut] {
            for view_mode in [ParameterMode::In, ParameterMode::InOut] {
                let mut body = vec![
                    instruction(InstructionKind::ViewBorrow {
                        output: view,
                        input: owner,
                        path: vec![],
                        mode: view_mode,
                    }),
                    instruction(InstructionKind::SharedRetain {
                        input: view,
                        output: retained,
                    }),
                    instruction(InstructionKind::ViewEnd {
                        input: view,
                        conditional: false,
                    }),
                ];
                if input_mode == ParameterMode::Take {
                    body.push(instruction(InstructionKind::SharedDrop { input: owner }));
                }
                body.push(moved(retained, returned));
                let p = program(
                    &source,
                    vec![owner],
                    vec![input_mode],
                    vec![owner.ty],
                    body,
                    vec![returned],
                );
                if view_mode == ParameterMode::In {
                    assert_exit(&verify(&source, p).unwrap(), 1);
                } else {
                    assert!(verify(&source, p).is_err());
                }
            }
        }
        let direct_exclusive = program(
            &source,
            vec![owner],
            vec![ParameterMode::InOut],
            vec![owner.ty],
            vec![
                instruction(InstructionKind::SharedRetain {
                    input: owner,
                    output: retained,
                }),
                moved(retained, returned),
            ],
            vec![returned],
        );
        assert!(verify(&source, direct_exclusive).is_err());

        let mut returned_view = program(
            &source,
            vec![owner],
            vec![ParameterMode::In],
            vec![owner.ty; 2],
            vec![
                instruction(InstructionKind::ViewBorrow {
                    output: view,
                    input: owner,
                    path: vec![],
                    mode: ParameterMode::In,
                }),
                instruction(InstructionKind::SharedRetain {
                    input: view,
                    output: retained,
                }),
                moved(retained, returned),
            ],
            vec![view, returned],
        );
        returned_view.functions[0].result_loans = vec![
            Some(ResultLoan {
                input: 0,
                path: vec![],
                mode: ParameterMode::In,
            }),
            None,
        ];
        let proof = verify(&source, returned_view).unwrap();
        assert_exit(&proof, 1);
        assert_source_relation(&proof, "f", 0, &[], khan::ownership::LoanKind::Shared, 0);
    }
}

#[test]
fn count_reads_require_only_the_initialized_handle_field_not_missing_siblings() {
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[i64]");
        let declaration = format!("record Pair {{ kept {strong_name}, moved {strong_name} }}");
        let source = source(&declaration, &["Pair", &strong_name]);
        let pair = value(0, ty(&source, 0));
        let partial = value(1, pair.ty);
        let extracted = value(2, ty(&source, 1));
        let view = value(3, extracted.ty);
        let retained = value(4, extracted.ty);
        let returned = value(5, retained.ty);
        for borrowed_field in [0, 1] {
            let p = program(
                &source,
                vec![pair],
                vec![ParameterMode::Take],
                vec![retained.ty],
                vec![
                    instruction(InstructionKind::OwnerFieldTake {
                        parent_in: pair,
                        parent_out: partial,
                        output: extracted,
                        path: vec![1],
                    }),
                    instruction(InstructionKind::SharedDrop { input: extracted }),
                    instruction(InstructionKind::ViewBorrow {
                        output: view,
                        input: partial,
                        path: vec![borrowed_field],
                        mode: ParameterMode::In,
                    }),
                    instruction(InstructionKind::SharedRetain {
                        input: view,
                        output: retained,
                    }),
                    instruction(InstructionKind::ViewEnd {
                        input: view,
                        conditional: false,
                    }),
                    dropped(partial),
                    moved(retained, returned),
                ],
                vec![returned],
            );
            if borrowed_field == 0 {
                assert_exit(&verify(&source, p).unwrap(), 1);
            } else {
                assert!(verify(&source, p).is_err());
            }
        }
    }
}

#[test]
fn creation_consumes_complete_owned_payload_but_not_borrowed_payload() {
    for family in ["Local", "Atomic"] {
        let strong_name = format!("{family}Shared[Payload]");
        let source = source(
            "record Payload { left Text, right Bytes }",
            &["Payload", &strong_name],
        );
        let payload = value(0, ty(&source, 0));
        let strong = value(1, ty(&source, 1));
        let returned = value(2, strong.ty);
        for mode in [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut] {
            let p = program(
                &source,
                vec![payload],
                vec![mode],
                vec![strong.ty],
                vec![
                    instruction(InstructionKind::SharedNew {
                        input: payload,
                        output: strong,
                    }),
                    moved(strong, returned),
                ],
                vec![returned],
            );
            if mode == ParameterMode::Take {
                assert_exit(&verify(&source, p.clone()).unwrap(), 1);
                let mut reused = p.clone();
                reused.functions[0].blocks[0]
                    .instructions
                    .push(dropped(payload));
                assert!(verify(&source, reused).is_err());
            } else {
                assert!(verify(&source, p.clone()).is_err());
            }
            assert!(kir::verify(p, &Default::default()).is_err());
        }
    }
}

#[test]
fn creation_from_copy_payload_does_not_invent_or_consume_an_owner_token() {
    for family in ["Local", "Atomic"] {
        for payload_name in ["i64", "Marker"] {
            let strong_name = format!("{family}Shared[{payload_name}]");
            let source = source("record Marker { code i64 }", &[payload_name, &strong_name]);
            let payload = value(0, ty(&source, 0));
            let first = value(1, ty(&source, 1));
            let second = value(2, first.ty);
            let p = program(
                &source,
                vec![payload],
                vec![ParameterMode::Copy],
                vec![payload.ty],
                vec![
                    instruction(InstructionKind::SharedNew {
                        input: payload,
                        output: first,
                    }),
                    instruction(InstructionKind::SharedNew {
                        input: payload,
                        output: second,
                    }),
                    instruction(InstructionKind::SharedDrop { input: first }),
                    instruction(InstructionKind::SharedDrop { input: second }),
                ],
                vec![payload],
            );
            assert_exit(&verify(&source, p).unwrap(), 0);
        }
    }
}

#[test]
fn creation_requires_exact_payload_and_separate_selected_payload_authority() {
    let source = source(
        "record Payload { text Text } record Other { text Text }",
        &[
            "LocalShared[Payload]",
            "Payload",
            "Other",
            "LocalWeak[Payload]",
        ],
    );
    let payload = value(0, ty(&source, 1));
    let strong = value(1, ty(&source, 0));
    let returned = value(2, strong.ty);
    let valid = program(
        &source,
        vec![payload],
        vec![ParameterMode::Take],
        vec![strong.ty],
        vec![
            instruction(InstructionKind::SharedNew {
                input: payload,
                output: strong,
            }),
            moved(strong, returned),
        ],
        vec![returned],
    );
    assert_exit(&verify(&source, valid.clone()).unwrap(), 1);
    assert!(
        kir::verify_shared_affine(&source, &source.roots()[..1], valid, &Default::default())
            .is_err()
    );
    for (input_type, output_type) in [
        (ty(&source, 2).into(), strong.ty),
        (payload.ty, ty(&source, 3).into()),
    ] {
        let input = value(0, input_type);
        let output = value(1, output_type);
        let returned = value(2, output_type);
        assert!(
            verify(
                &source,
                program(
                    &source,
                    vec![input],
                    vec![ParameterMode::Take],
                    vec![output_type],
                    vec![
                        instruction(InstructionKind::SharedNew { input, output }),
                        moved(output, returned),
                    ],
                    vec![returned],
                )
            )
            .is_err()
        );
    }
}

#[test]
fn creation_does_not_erase_borrowed_mode_across_cfg_or_mint_result_loans() {
    let source = source(
        "record Payload { text Text }",
        &["Payload", "AtomicShared[Payload]"],
    );
    let payload = value(0, ty(&source, 0));
    let forwarded = value(1, payload.ty);
    let strong = value(2, ty(&source, 1));
    let returned = value(3, strong.ty);
    for mode in [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut] {
        let mut p = program(
            &source,
            vec![payload],
            vec![mode],
            vec![strong.ty],
            vec![],
            vec![],
        );
        p.functions[0].blocks = vec![
            block(
                0,
                vec![payload],
                vec![],
                Terminator::Jump(Edge {
                    target: BlockId(1),
                    arguments: vec![payload],
                }),
            ),
            block(
                1,
                vec![forwarded],
                vec![
                    instruction(InstructionKind::SharedNew {
                        input: forwarded,
                        output: strong,
                    }),
                    moved(strong, returned),
                ],
                Terminator::Return(vec![returned]),
            ),
        ];
        if mode == ParameterMode::Take {
            assert_exit(&verify(&source, p).unwrap(), 1);
        } else {
            assert!(verify(&source, p).is_err());
        }
    }
    let unrelated = value(1, strong.ty);
    let mut masquerade = program(
        &source,
        vec![payload, unrelated],
        vec![ParameterMode::Take, ParameterMode::In],
        vec![strong.ty],
        vec![instruction(InstructionKind::SharedNew {
            input: payload,
            output: strong,
        })],
        vec![strong],
    );
    masquerade.functions[0].result_loans = vec![Some(ResultLoan {
        input: 1,
        path: vec![],
        mode: ParameterMode::In,
    })];
    assert!(verify(&source, masquerade).is_err());
}

fn consumed_outcome_program(
    source: &SourceTypes,
    input_type: Type,
    outcome_type: Type,
    success_type: Type,
    unwrap: bool,
    mode: ParameterMode,
) -> Program {
    let input = value(0, input_type);
    let outcome = value(1, outcome_type);
    let success = value(2, success_type);
    let failure = value(3, input_type);
    let mut p = program(source, vec![input], vec![mode], vec![], vec![], vec![]);
    let mut successful = vec![instruction(InstructionKind::VariantPayload {
        input: outcome,
        output: success,
        variant: 0,
    })];
    if !source.context().capabilities_of(success_type).unwrap().copy {
        successful.push(dropped(success));
    }
    let mut failed = if unwrap {
        vec![
            instruction(InstructionKind::VariantPayload {
                input: outcome,
                output: failure,
                variant: 1,
            }),
            dropped(failure),
        ]
    } else {
        vec![dropped(outcome)]
    };
    if !unwrap && mode == ParameterMode::Take {
        successful.push(dropped(input));
        failed.push(dropped(input));
    }
    p.functions[0].blocks = vec![
        block(
            0,
            vec![input],
            vec![instruction(if unwrap {
                InstructionKind::SharedUnwrap {
                    input,
                    output: outcome,
                }
            } else {
                InstructionKind::SharedUpgrade {
                    input,
                    output: outcome,
                }
            })],
            Terminator::TagSwitch {
                input: outcome,
                cases: vec![
                    (
                        0,
                        Edge {
                            target: BlockId(1),
                            arguments: vec![],
                        },
                    ),
                    (
                        1,
                        Edge {
                            target: BlockId(2),
                            arguments: vec![],
                        },
                    ),
                ],
            },
        ),
        block(1, vec![], successful, Terminator::Return(vec![])),
        block(2, vec![], failed, Terminator::Return(vec![])),
    ];
    p
}

#[test]
fn generated_outcome_tags_consume_only_actual_arms_with_exact_root_authority() {
    for family in ["Local", "Atomic"] {
        let upgrade_name = format!("{family}Upgrade[Payload]");
        let weak_name = format!("{family}Weak[Payload]");
        let unwrap_name = format!("{family}Unwrap[Payload]");
        let strong_name = format!("{family}Shared[Payload]");
        let source = source(
            "record Payload { text Text }",
            &[
                &upgrade_name,
                &weak_name,
                &unwrap_name,
                &strong_name,
                "Payload",
            ],
        );
        for (unwrap, input_root, outcome_root, success_root, roots) in [
            (false, 1, 0, 3, &source.roots()[..2]),
            (true, 3, 2, 4, &source.roots()[2..4]),
        ] {
            let p = consumed_outcome_program(
                &source,
                ty(&source, input_root),
                ty(&source, outcome_root),
                ty(&source, success_root),
                unwrap,
                ParameterMode::Take,
            );
            let proof =
                kir::verify_shared_affine(&source, roots, p.clone(), &Default::default()).unwrap();
            let exits = proof.ownership("f").unwrap().exit_summaries();
            assert!(
                exits.iter().all(|exit| {
                    exit.retained_allocations == 0 && exit.returned_allocations == 0
                })
            );
            assert!(kir::verify(p.clone(), &Default::default()).is_err());
            let mut wrong_arm = p;
            if let InstructionKind::VariantPayload { variant, .. } =
                &mut wrong_arm.functions[0].blocks[1].instructions[0].kind
            {
                *variant = 1;
            }
            assert!(
                kir::verify_shared_affine(&source, roots, wrong_arm, &Default::default(),).is_err()
            );
        }
        let input = value(0, ty(&source, 4));
        assert!(
            kir::verify_shared_affine(
                &source,
                &source.roots()[..2],
                program(
                    &source,
                    vec![input],
                    vec![ParameterMode::Take],
                    vec![],
                    vec![dropped(input)],
                    vec![],
                ),
                &Default::default(),
            )
            .is_err()
        );
    }
}

#[test]
fn outcome_producers_preserve_readonly_upgrade_and_reject_borrowed_unwrap() {
    for family in ["Local", "Atomic"] {
        let names = [
            format!("{family}Weak[i64]"),
            format!("{family}Upgrade[i64]"),
            format!("{family}Shared[i64]"),
            format!("{family}Unwrap[i64]"),
        ];
        let source = source("", &names.iter().map(String::as_str).collect::<Vec<_>>());
        for mode in [ParameterMode::In, ParameterMode::InOut] {
            let upgrade = consumed_outcome_program(
                &source,
                ty(&source, 0),
                ty(&source, 1),
                ty(&source, 2),
                false,
                mode,
            );
            if mode == ParameterMode::In {
                let proof = verify(&source, upgrade).unwrap();
                assert!(
                    proof
                        .ownership("f")
                        .unwrap()
                        .exit_summaries()
                        .iter()
                        .all(|exit| exit.retained_allocations == 0)
                );
            } else {
                assert!(verify(&source, upgrade).is_err());
            }
            let unwrap = consumed_outcome_program(
                &source,
                ty(&source, 2),
                ty(&source, 3),
                Type::I64,
                true,
                mode,
            );
            assert!(verify(&source, unwrap).is_err());
        }
        let copied = consumed_outcome_program(
            &source,
            ty(&source, 2),
            ty(&source, 3),
            Type::I64,
            true,
            ParameterMode::Take,
        );
        let proof = verify(&source, copied).unwrap();
        assert!(
            proof
                .ownership("f")
                .unwrap()
                .exit_summaries()
                .iter()
                .all(|exit| exit.retained_allocations == 0)
        );
        let input_proof = verify(&source, transfer(&source, 1)).unwrap();
        assert_eq!(
            input_proof.ownership("f").unwrap().source_inputs()[0]
                .shape()
                .alternative_count(),
            2
        );
    }
}

#[test]
fn selected_outcome_contracts_share_one_metadata_allowance() {
    let mut declarations = String::new();
    let mut roots = Vec::new();
    for record in 0..24 {
        declarations.push_str(&format!("record Payload{record} {{ text Text }} "));
        roots.push(format!("LocalUnwrap[Payload{record}]"));
    }
    let root_names: Vec<_> = roots.iter().map(String::as_str).collect();
    let source = source(&declarations, &root_names);
    let p = program(&source, vec![], vec![], vec![], vec![], vec![]);
    let limits = |bytes| kir::VerificationLimits {
        max_metadata_bytes: bytes,
        ..Default::default()
    };
    let first = std::slice::from_ref(&source.roots()[0]);
    let mut admitted = 64 * 1024;
    kir::verify_shared_affine(&source, first, p.clone(), &limits(admitted)).unwrap();
    let mut rejected = 0;
    // Find the consumer-visible admission boundary instead of pinning an
    // incidental byte layout for the type arena or selected shape contracts.
    while rejected + 1 < admitted {
        let middle = rejected + (admitted - rejected) / 2;
        if kir::verify_shared_affine(&source, first, p.clone(), &limits(middle)).is_ok() {
            admitted = middle;
        } else {
            rejected = middle;
        }
    }
    for root in source.roots() {
        kir::verify_shared_affine(
            &source,
            std::slice::from_ref(root),
            p.clone(),
            &limits(admitted),
        )
        .unwrap();
    }
    assert!(kir::verify_shared_affine(&source, source.roots(), p, &limits(admitted)).is_err());
}

fn guarded_payload_source() -> SourceTypes {
    source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice, tail Bytes }",
        &[
            "Box",
            "Choice",
            "Empty",
            "Bytes",
            "LocalShared[Box]",
            "AtomicShared[Box]",
            "LocalShared[Choice]",
            "AtomicShared[Choice]",
            "LocalUnwrap[Box]",
            "AtomicUnwrap[Box]",
            "LocalUnwrap[Choice]",
            "AtomicUnwrap[Choice]",
            "Text",
        ],
    )
}

#[test]
fn guarded_payload_inputs_create_one_strong_without_borrowed_owner_promotion() {
    let source = guarded_payload_source();
    for (payload_root, strong_root) in [(0, 4), (0, 5), (1, 6), (1, 7)] {
        let payload = value(0, ty(&source, payload_root));
        let strong = value(1, ty(&source, strong_root));
        let returned = value(2, strong.ty);
        for mode in [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut] {
            let p = program(
                &source,
                vec![payload],
                vec![mode],
                vec![strong.ty],
                vec![
                    instruction(InstructionKind::SharedNew {
                        input: payload,
                        output: strong,
                    }),
                    moved(strong, returned),
                ],
                vec![returned],
            );
            if mode == ParameterMode::Take {
                assert_exit(&verify(&source, p.clone()).unwrap(), 1);
                let mut duplicated = p.clone();
                duplicated.functions[0].blocks[0]
                    .instructions
                    .push(dropped(payload));
                assert!(verify(&source, duplicated).is_err());
            } else {
                assert!(verify(&source, p.clone()).is_err());
            }
            assert!(kir::verify(p, &Default::default()).is_err());
        }
    }
}

#[test]
fn guarded_record_pack_and_field_take_preserve_only_the_actual_child_case() {
    let source = guarded_payload_source();
    let choice = value(0, ty(&source, 1));
    let tail = value(1, ty(&source, 3));
    let record = value(2, ty(&source, 0));
    let partial = value(3, record.ty);
    let taken = value(4, choice.ty);
    let empty = value(5, ty(&source, 2));
    let text = value(6, ty(&source, 12));
    let mut p = program(
        &source,
        vec![choice, tail],
        vec![ParameterMode::Take; 2],
        vec![],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![choice, tail],
            vec![
                instruction(InstructionKind::OwnerRecordConstruct {
                    output: record,
                    fields: vec![choice, tail],
                }),
                instruction(InstructionKind::OwnerFieldTake {
                    parent_in: record,
                    parent_out: partial,
                    output: taken,
                    path: vec![0],
                }),
                dropped(partial),
            ],
            Terminator::TagSwitch {
                input: taken,
                cases: vec![
                    (
                        0,
                        Edge {
                            target: BlockId(1),
                            arguments: vec![],
                        },
                    ),
                    (
                        1,
                        Edge {
                            target: BlockId(2),
                            arguments: vec![],
                        },
                    ),
                ],
            },
        ),
        block(
            1,
            vec![],
            vec![instruction(InstructionKind::VariantPayload {
                input: taken,
                output: empty,
                variant: 0,
            })],
            Terminator::Return(vec![]),
        ),
        block(
            2,
            vec![],
            vec![
                instruction(InstructionKind::VariantPayload {
                    input: taken,
                    output: text,
                    variant: 1,
                }),
                dropped(text),
            ],
            Terminator::Return(vec![]),
        ),
    ];
    let proof = verify(&source, p.clone()).unwrap();
    let exits = proof.ownership("f").unwrap().exit_summaries();
    assert_eq!(exits.len(), 2);
    assert!(
        exits
            .iter()
            .all(|exit| { exit.retained_allocations == 0 && exit.returned_allocations == 0 })
    );
    p.functions[0].input_modes[0] = ParameterMode::In;
    assert!(verify(&source, p).is_err());
}

#[test]
fn unwrap_elimination_accepts_each_nested_product_and_root_sum_selection() {
    let source = guarded_payload_source();
    for (strong_root, unwrap_root, payload_root) in [(4, 8, 0), (5, 9, 0), (6, 10, 1), (7, 11, 1)] {
        let p = consumed_outcome_program(
            &source,
            ty(&source, strong_root),
            ty(&source, unwrap_root),
            ty(&source, payload_root),
            true,
            ParameterMode::Take,
        );
        let proof = verify(&source, p).unwrap();
        let exits = proof.ownership("f").unwrap().exit_summaries();
        assert_eq!(exits.len(), 2);
        assert!(
            exits
                .iter()
                .all(|exit| { exit.retained_allocations == 0 && exit.returned_allocations == 0 })
        );
    }
}

#[test]
fn copy_sum_payloads_remain_reusable_without_an_owned_variant_obligation() {
    let source = source(
        "enum Choice { Number i64, Flag bool }",
        &["Choice", "LocalShared[Choice]", "AtomicShared[Choice]"],
    );
    for strong_root in [1, 2] {
        let payload = value(0, ty(&source, 0));
        let first = value(1, ty(&source, strong_root));
        let second = value(2, first.ty);
        let p = program(
            &source,
            vec![payload],
            vec![ParameterMode::Copy],
            vec![payload.ty],
            vec![
                instruction(InstructionKind::SharedNew {
                    input: payload,
                    output: first,
                }),
                instruction(InstructionKind::SharedNew {
                    input: payload,
                    output: second,
                }),
                instruction(InstructionKind::SharedDrop { input: first }),
                instruction(InstructionKind::SharedDrop { input: second }),
            ],
            vec![payload],
        );
        assert_exit(&verify(&source, p).unwrap(), 0);
    }
}

#[test]
fn ordinary_sum_handle_construction_and_elimination_use_selected_by_value_authority() {
    let source = source(
        "enum Choice { Owner AtomicShared[i64], Weak AtomicWeak[i64] }",
        &["Choice", "AtomicShared[i64]", "AtomicWeak[i64]"],
    );
    let strong = value(0, ty(&source, 1));
    let choice = value(1, ty(&source, 0));
    let returned = value(2, choice.ty);
    let constructed = program(
        &source,
        vec![strong],
        vec![ParameterMode::Take],
        vec![choice.ty],
        vec![
            instruction(InstructionKind::VariantConstruct {
                output: choice,
                payload: strong,
                variant: 0,
            }),
            moved(choice, returned),
        ],
        vec![returned],
    );
    assert_exit(
        &kir::verify_shared_affine(
            &source,
            &source.roots()[..1],
            constructed.clone(),
            &Default::default(),
        )
        .unwrap(),
        1,
    );
    assert!(kir::verify(constructed, &Default::default()).is_err());
    let input = value(0, choice.ty);
    let owner = value(1, strong.ty);
    let weak = value(2, ty(&source, 2));
    let mut p = program(
        &source,
        vec![input],
        vec![ParameterMode::Take],
        vec![],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![input],
            vec![],
            Terminator::TagSwitch {
                input,
                cases: vec![
                    (
                        0,
                        Edge {
                            target: BlockId(1),
                            arguments: vec![],
                        },
                    ),
                    (
                        1,
                        Edge {
                            target: BlockId(2),
                            arguments: vec![],
                        },
                    ),
                ],
            },
        ),
        block(
            1,
            vec![],
            vec![
                instruction(InstructionKind::VariantPayload {
                    input,
                    output: owner,
                    variant: 0,
                }),
                instruction(InstructionKind::SharedDrop { input: owner }),
            ],
            Terminator::Return(vec![]),
        ),
        block(
            2,
            vec![],
            vec![
                instruction(InstructionKind::VariantPayload {
                    input,
                    output: weak,
                    variant: 1,
                }),
                instruction(InstructionKind::SharedDrop { input: weak }),
            ],
            Terminator::Return(vec![]),
        ),
    ];
    let proof =
        kir::verify_shared_affine(&source, &source.roots()[..1], p, &Default::default()).unwrap();
    let exits = proof.ownership("f").unwrap().exit_summaries();
    assert_eq!(exits.len(), 2);
    assert!(
        exits
            .iter()
            .all(|exit| { exit.retained_allocations == 0 && exit.returned_allocations == 0 })
    );
}

fn changed_variant_install_program(
    source: &SourceTypes,
    reinitialize: bool,
    mode: ParameterMode,
) -> Program {
    let parent = value(0, ty(source, 0));
    let incoming = value(1, ty(source, 1));
    let next = value(2, parent.ty);
    let old = value(3, incoming.ty);
    let restored = value(4, parent.ty);
    let taken = value(5, incoming.ty);
    let remainder = value(6, parent.ty);
    let empty = value(7, ty(source, 2));
    let text = value(8, ty(source, 12));
    let mut body = if reinitialize {
        vec![
            instruction(InstructionKind::OwnerFieldTake {
                parent_in: parent,
                parent_out: next,
                output: old,
                path: vec![0],
            }),
            dropped(old),
            instruction(InstructionKind::OwnerFieldInit {
                parent_in: next,
                parent_out: restored,
                incoming,
                path: vec![0],
            }),
        ]
    } else {
        vec![instruction(InstructionKind::OwnerFieldReplace {
            parent_in: parent,
            parent_out: next,
            incoming,
            path: vec![0],
        })]
    };
    let installed = if reinitialize { restored } else { next };
    let mut p = program(
        source,
        vec![parent, incoming],
        vec![mode, ParameterMode::Take],
        vec![],
        vec![],
        vec![],
    );
    if mode != ParameterMode::Take {
        p.functions[0].blocks[0].instructions = body;
        return p;
    }
    body.extend([
        instruction(InstructionKind::OwnerFieldTake {
            parent_in: installed,
            parent_out: remainder,
            output: taken,
            path: vec![0],
        }),
        dropped(remainder),
    ]);
    p.functions[0].blocks = vec![
        block(
            0,
            vec![parent, incoming],
            body,
            Terminator::TagSwitch {
                input: taken,
                cases: vec![
                    (
                        0,
                        Edge {
                            target: BlockId(1),
                            arguments: vec![],
                        },
                    ),
                    (
                        1,
                        Edge {
                            target: BlockId(2),
                            arguments: vec![],
                        },
                    ),
                ],
            },
        ),
        block(
            1,
            vec![],
            vec![instruction(InstructionKind::VariantPayload {
                input: taken,
                output: empty,
                variant: 0,
            })],
            Terminator::Return(vec![]),
        ),
        block(
            2,
            vec![],
            vec![
                instruction(InstructionKind::VariantPayload {
                    input: taken,
                    output: text,
                    variant: 1,
                }),
                dropped(text),
            ],
            Terminator::Return(vec![]),
        ),
    ];
    p
}

#[test]
fn same_nominal_field_install_tracks_new_tag_and_restores_borrowed_record() {
    let source = guarded_payload_source();
    for reinitialize in [false, true] {
        for mode in [ParameterMode::Take, ParameterMode::InOut, ParameterMode::In] {
            let p = changed_variant_install_program(&source, reinitialize, mode);
            if mode == ParameterMode::In {
                assert!(verify(&source, p).is_err());
                continue;
            }
            let proof = verify(&source, p.clone()).unwrap();
            let exits = proof.ownership("f").unwrap().exit_summaries();
            assert!(exits.iter().all(|exit| {
                exit.retained_allocations == 0
                    && exit.returned_allocations == 0
                    && exit.pending_jobs == 0
            }));
            assert!(kir::verify(p, &Default::default()).is_err());
        }
    }
}

#[test]
fn installing_new_case_does_not_initialize_an_unrelated_copy_field_hole() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice, marker i64 }",
        &["Box", "Choice", "LocalShared[Box]"],
    );
    let parent = value(0, ty(&source, 0));
    let incoming = value(1, ty(&source, 1));
    let without_marker = value(2, parent.ty);
    let marker = value(3, Type::I64);
    let installed = value(4, parent.ty);
    let read = value(5, Type::I64);
    let restored = value(6, parent.ty);
    let prefix = vec![
        instruction(InstructionKind::OwnerFieldTake {
            parent_in: parent,
            parent_out: without_marker,
            output: marker,
            path: vec![1],
        }),
        instruction(InstructionKind::OwnerFieldReplace {
            parent_in: without_marker,
            parent_out: installed,
            incoming,
            path: vec![0],
        }),
    ];
    let mut missing = prefix.clone();
    missing.extend([
        instruction(InstructionKind::OwnerRecordField {
            output: read,
            record: installed,
            field: 1,
        }),
        dropped(installed),
    ]);
    assert!(
        verify(
            &source,
            program(
                &source,
                vec![parent, incoming],
                vec![ParameterMode::Take; 2],
                vec![],
                missing,
                vec![],
            ),
        )
        .is_err()
    );
    let mut complete = prefix;
    complete.extend([
        instruction(InstructionKind::OwnerFieldInit {
            parent_in: installed,
            parent_out: restored,
            incoming: marker,
            path: vec![1],
        }),
        instruction(InstructionKind::OwnerRecordField {
            output: read,
            record: restored,
            field: 1,
        }),
        dropped(restored),
    ]);
    let proof = verify(
        &source,
        program(
            &source,
            vec![parent, incoming],
            vec![ParameterMode::Take; 2],
            vec![],
            complete,
            vec![],
        ),
    )
    .unwrap();
    assert_exit(&proof, 0);
}

fn add_function(program: &mut Program, mut function: Function, name: &str) {
    function.name = name.into();
    program.source_interfaces.insert(
        name.into(),
        SourceInterface {
            signature_origin: SignatureOrigin::Explicit,
            declared_effects: None,
            export_allowed: false,
        },
    );
    program.functions.push(function);
}

fn modular_identity(source: &SourceTypes, root: usize) -> Program {
    let input = value(0, ty(source, root));
    let argument = value(1, input.ty);
    let output = value(2, input.ty);
    let returned = value(3, input.ty);
    let mut p = program(
        source,
        vec![input],
        vec![ParameterMode::Take],
        vec![input.ty],
        vec![
            moved(input, argument),
            instruction(InstructionKind::Call {
                callee: "identity".into(),
                arguments: vec![argument],
                outputs: vec![output],
            }),
            moved(output, returned),
        ],
        vec![returned],
    );
    add_function(
        &mut p,
        transfer(source, root).functions.remove(0),
        "identity",
    );
    p
}

#[test]
fn intrinsic_inputs_and_modular_results_cover_every_declared_case() {
    for family in ["Local", "Atomic"] {
        for operation in ["Upgrade", "Unwrap"] {
            let name = format!("{family}{operation}[Payload]");
            let source = source("record Payload { text Text }", &[&name]);
            let identity = verify(&source, transfer(&source, 0)).unwrap();
            let contract = identity.ownership("f").unwrap().source_inputs()[0].shape();
            assert_eq!(contract.alternative_count(), 2);
            let mut expected: Vec<_> = contract
                .alternatives()
                .iter()
                .map(|shape| shape.leaf_count())
                .collect();
            expected.sort_unstable();
            let p = modular_identity(&source, 0);
            let proof = verify(&source, p.clone()).unwrap();
            for name in ["f", "identity"] {
                let certificate = proof.ownership(name).unwrap();
                assert_eq!(
                    certificate.source_inputs()[0].shape().alternative_count(),
                    2
                );
                let mut actual: Vec<_> = certificate
                    .exit_summaries()
                    .iter()
                    .map(|exit| exit.returned_allocations)
                    .collect();
                actual.sort_unstable();
                actual.dedup();
                let mut distinct = expected.clone();
                distinct.dedup();
                assert_eq!(actual, distinct);
                assert!(
                    certificate
                        .exit_summaries()
                        .iter()
                        .all(|exit| exit.retained_allocations == 0)
                );
            }
            assert!(kir::verify(p, &Default::default()).is_err());
            let mut invalid = transfer(&source, 0);
            invalid.functions[0].input_modes[0] = ParameterMode::Copy;
            assert!(verify(&source, invalid).is_err());
        }
    }
}

#[test]
fn intrinsic_borrowed_input_modes_remain_complete_across_calls() {
    for family in ["Local", "Atomic"] {
        for operation in ["Upgrade", "Unwrap"] {
            let name = format!("{family}{operation}[Text]");
            let source = source("", &[&name]);
            let input = value(0, ty(&source, 0));
            for mode in [ParameterMode::In, ParameterMode::InOut] {
                let mut p = program(
                    &source,
                    vec![input],
                    vec![ParameterMode::Take],
                    vec![],
                    vec![
                        instruction(InstructionKind::Call {
                            callee: "inspect".into(),
                            arguments: vec![input],
                            outputs: vec![],
                        }),
                        dropped(input),
                    ],
                    vec![],
                );
                let inspect = program(&source, vec![input], vec![mode], vec![], vec![], vec![])
                    .functions
                    .remove(0);
                add_function(&mut p, inspect, "inspect");
                let proof = verify(&source, p.clone()).unwrap();
                assert!(
                    proof
                        .ownership("f")
                        .unwrap()
                        .exit_summaries()
                        .iter()
                        .all(
                            |exit| exit.returned_allocations == 0 && exit.retained_allocations == 0
                        )
                );
                assert_eq!(
                    proof.ownership("inspect").unwrap().source_inputs()[0].kind(),
                    if mode == ParameterMode::In {
                        khan::ownership::InputKind::Shared
                    } else {
                        khan::ownership::InputKind::Exclusive
                    },
                );
                p.functions[1].blocks[0].instructions.push(dropped(input));
                assert!(verify(&source, p).is_err());
            }
        }
    }
}

#[test]
fn intrinsic_producer_to_callee_to_all_arm_cleanup_is_closed() {
    for family in ["Local", "Atomic"] {
        let roots = [
            format!("{family}Upgrade[Payload]"),
            format!("{family}Weak[Payload]"),
            format!("{family}Unwrap[Payload]"),
            format!("{family}Shared[Payload]"),
            "Payload".into(),
        ];
        let source = source(
            "record Payload { text Text }",
            &roots.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        for (unwrap, input_root, outcome_root, success_root) in [(false, 1, 0, 3), (true, 3, 2, 4)]
        {
            let mut p = consumed_outcome_program(
                &source,
                ty(&source, input_root),
                ty(&source, outcome_root),
                ty(&source, success_root),
                unwrap,
                ParameterMode::Take,
            );
            let produced = value(1, ty(&source, outcome_root));
            let argument = value(4, produced.ty);
            let result = value(5, produced.ty);
            p.functions[0].blocks[0].instructions.extend([
                moved(produced, argument),
                instruction(InstructionKind::Call {
                    callee: "identity".into(),
                    arguments: vec![argument],
                    outputs: vec![result],
                }),
            ]);
            if let Terminator::TagSwitch { input, .. } = &mut p.functions[0].blocks[0].terminator {
                *input = result;
            }
            for block in &mut p.functions[0].blocks[1..] {
                for instruction in &mut block.instructions {
                    match &mut instruction.kind {
                        InstructionKind::VariantPayload { input, .. } if *input == produced => {
                            *input = result;
                        }
                        InstructionKind::OwnerDrop { owner, .. } if *owner == produced => {
                            *owner = result;
                        }
                        _ => {}
                    }
                }
            }
            add_function(
                &mut p,
                transfer(&source, outcome_root).functions.remove(0),
                "identity",
            );
            let proof = verify(&source, p.clone()).unwrap();
            let exits = proof.ownership("f").unwrap().exit_summaries();
            assert!(exits.len() >= 2);
            assert!(
                exits
                    .iter()
                    .all(|exit| exit.returned_allocations == 0 && exit.retained_allocations == 0)
            );
            let mut leaked = p;
            leaked.functions[0].blocks[1].instructions.pop();
            assert!(verify(&source, leaked).is_err());
        }
    }
}

#[test]
fn modular_ordinary_and_nested_guarded_results_use_all_declared_shapes() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice, tail AtomicWeak[i64] }",
        &["Choice", "Box", "AtomicWeak[i64]"],
    );
    for (root, expected) in [(0, vec![0, 1]), (1, vec![1, 2]), (2, vec![1])] {
        let proof = verify(&source, modular_identity(&source, root)).unwrap();
        let mut counts: Vec<_> = proof
            .ownership("f")
            .unwrap()
            .exit_summaries()
            .iter()
            .map(|exit| exit.returned_allocations)
            .collect();
        counts.sort_unstable();
        counts.dedup();
        assert_eq!(counts, expected);
    }
}

#[test]
fn ungrounded_direct_and_mutual_recursion_do_not_grant_declared_result_authority() {
    let source = source("", &["AtomicUpgrade[Text]"]);
    let recursive = modular_identity(&source, 0).functions.remove(0);
    let mut direct = modular_identity(&source, 0);
    direct.functions[1] = recursive.clone();
    direct.functions[1].name = "identity".into();
    assert!(verify(&source, direct.clone()).is_err());
    let mut mutual = direct;
    if let InstructionKind::Call { callee, .. } =
        &mut mutual.functions[1].blocks[0].instructions[1].kind
    {
        *callee = "other".into();
    }
    add_function(&mut mutual, recursive, "other");
    assert!(verify(&source, mutual).is_err());
}

#[test]
fn mutable_nested_storage_replaces_zero_and_nonzero_leaf_cases_together() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice }",
        &["Box", "Choice"],
    );
    let parent = value(0, ty(&source, 0));
    let incoming = value(1, ty(&source, 1));
    let argument = value(2, incoming.ty);
    let next = value(2, parent.ty);
    let mut p = program(
        &source,
        vec![parent, incoming],
        vec![ParameterMode::Take; 2],
        vec![],
        vec![
            moved(incoming, argument),
            instruction(InstructionKind::Call {
                callee: "replace".into(),
                arguments: vec![parent, argument],
                outputs: vec![],
            }),
            dropped(parent),
        ],
        vec![],
    );
    let replace = program(
        &source,
        vec![parent, incoming],
        vec![ParameterMode::InOut, ParameterMode::Take],
        vec![],
        vec![instruction(InstructionKind::OwnerFieldReplace {
            parent_in: parent,
            parent_out: next,
            incoming,
            path: vec![0],
        })],
        vec![],
    )
    .functions
    .remove(0);
    add_function(&mut p, replace, "replace");
    let proof = verify(&source, p.clone()).unwrap();
    assert_eq!(
        proof.ownership("replace").unwrap().source_inputs()[0]
            .shape()
            .alternative_count(),
        2
    );
    assert!(
        proof
            .ownership("f")
            .unwrap()
            .exit_summaries()
            .iter()
            .all(|exit| exit.returned_allocations == 0 && exit.retained_allocations == 0)
    );
    p.functions[0].input_modes[0] = ParameterMode::In;
    assert!(verify(&source, p).is_err());
}

#[test]
fn modular_call_preflight_rejects_mutable_aliases_and_missing_explicit_moves() {
    let source = source("", &["AtomicWeak[i64]"]);
    let owner = value(0, ty(&source, 0));
    for modes in [
        vec![ParameterMode::InOut, ParameterMode::In],
        vec![ParameterMode::InOut; 2],
        vec![ParameterMode::Take, ParameterMode::In],
    ] {
        let second = value(1, owner.ty);
        let mut p = program(
            &source,
            vec![owner],
            vec![ParameterMode::Take],
            vec![],
            vec![
                instruction(InstructionKind::Call {
                    callee: "aliases".into(),
                    arguments: vec![owner, owner],
                    outputs: vec![],
                }),
                dropped(owner),
            ],
            vec![],
        );
        let body = if modes[0] == ParameterMode::Take {
            vec![dropped(owner)]
        } else {
            vec![]
        };
        let callee = program(&source, vec![owner, second], modes, vec![], body, vec![])
            .functions
            .remove(0);
        add_function(&mut p, callee, "aliases");
        assert!(verify(&source, p).is_err());
    }
}

fn modular_returned_loan_program(source: &SourceTypes, projected: bool) -> Program {
    let owner = value(0, ty(source, if projected { 0 } else { 1 }));
    let weak = value(1, ty(source, 2));
    let argument = value(2, ty(source, 1));
    let view = value(3, ty(source, 3));
    let result = value(4, weak.ty);
    let sibling = value(5, weak.ty);
    let mut body = Vec::new();
    if projected {
        body.extend([
            instruction(InstructionKind::ViewBorrow {
                output: sibling,
                input: owner,
                path: vec![1],
                mode: ParameterMode::In,
            }),
            instruction(InstructionKind::FieldProjectBegin {
                output: argument,
                record: owner,
                field: 0,
                mode: ParameterMode::InOut,
                region: 7,
            }),
        ]);
    }
    body.extend([
        instruction(InstructionKind::Call {
            callee: "borrow_and_retain".into(),
            arguments: vec![if projected { argument } else { owner }, weak],
            outputs: vec![view, result],
        }),
        instruction(InstructionKind::ViewEnd {
            input: view,
            conditional: false,
        }),
        dropped(result),
    ]);
    if projected {
        body.extend([
            instruction(InstructionKind::FieldProjectEnd {
                projection: argument,
                region: 7,
            }),
            instruction(InstructionKind::ViewEnd {
                input: sibling,
                conditional: false,
            }),
        ]);
    }
    body.extend([dropped(owner), dropped(weak)]);
    let mut p = program(
        source,
        vec![owner, weak],
        vec![ParameterMode::Take; 2],
        vec![],
        body,
        vec![],
    );
    let parent = value(0, ty(source, 1));
    let weak = value(1, ty(source, 2));
    let view = value(2, ty(source, 3));
    let retained = value(3, weak.ty);
    let returned = value(4, weak.ty);
    let mut callee = program(
        source,
        vec![parent, weak],
        vec![ParameterMode::InOut, ParameterMode::In],
        vec![view.ty, weak.ty],
        vec![
            instruction(InstructionKind::ViewBorrow {
                output: view,
                input: parent,
                path: vec![1],
                mode: ParameterMode::In,
            }),
            instruction(InstructionKind::WeakRetain {
                input: weak,
                output: retained,
            }),
            moved(retained, returned),
        ],
        vec![view, returned],
    )
    .functions
    .remove(0);
    callee.result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::RecordField(1)],
        mode: ParameterMode::In,
    });
    add_function(&mut p, callee, "borrow_and_retain");
    p
}

#[test]
fn mutable_poststates_owned_results_and_returned_loans_compose_atomically() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice, text Text } record Outer { inner Box, sibling AtomicWeak[i64] }",
        &["Outer", "Box", "AtomicWeak[i64]", "Text"],
    );
    for projected in [false, true] {
        let p = modular_returned_loan_program(&source, projected);
        let proof = verify(&source, p.clone()).unwrap();
        let caller = proof.ownership("f").unwrap();
        assert!(
            caller
                .exit_summaries()
                .iter()
                .all(|exit| exit.returned_allocations == 0
                    && exit.retained_allocations == 0
                    && exit.returned_borrows.is_empty())
        );
        let callee = proof.ownership("borrow_and_retain").unwrap();
        assert!(
            callee
                .exit_summaries()
                .iter()
                .all(|exit| exit.returned_allocations == 1)
        );
        assert_source_relation(
            &proof,
            "borrow_and_retain",
            0,
            &[LoanPathStep::RecordField(1)],
            khan::ownership::LoanKind::Shared,
            0,
        );
        let mut missing_end = p;
        missing_end.functions[0].blocks[0].instructions.retain(|instruction|
            !matches!(instruction.kind, InstructionKind::ViewEnd { input, .. } if input.id == ValueId(3)));
        assert!(verify(&source, missing_end).is_err());
    }
}

#[test]
fn returned_loan_relationship_must_hold_for_every_mutable_poststate() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { choice Choice, text Text } record Outer { inner Box, sibling AtomicWeak[i64] }",
        &["Outer", "Box", "AtomicWeak[i64]", "Text"],
    );
    let p = modular_returned_loan_program(&source, true);
    let mut wrong_path = p.clone();
    wrong_path.functions[1].result_loans[0]
        .as_mut()
        .unwrap()
        .path = vec![LoanPathStep::RecordField(0)];
    assert!(verify(&source, wrong_path).is_err());
    let mut wrong_permission = p.clone();
    wrong_permission.functions[1].result_loans[0]
        .as_mut()
        .unwrap()
        .mode = ParameterMode::InOut;
    assert!(verify(&source, wrong_permission).is_err());
    let mut expired_region = p;
    expired_region.functions[0].blocks[0]
        .instructions
        .swap(3, 5);
    assert!(verify(&source, expired_region).is_err());
}

#[test]
fn cloned_source_only_call_does_not_authorize_public_kernel_verification() {
    let source = source("", &["AtomicWeak[i64]"]);
    let input = value(0, Type::I64);
    let result = value(1, Type::I64);
    let mut p = program(
        &source,
        vec![input],
        vec![ParameterMode::Copy],
        vec![Type::I64.into()],
        vec![instruction(InstructionKind::Call {
            callee: "copy_identity".into(),
            arguments: vec![input],
            outputs: vec![result],
        })],
        vec![result],
    );
    let copy_identity = program(
        &source,
        vec![input],
        vec![ParameterMode::Copy],
        vec![Type::I64.into()],
        vec![],
        vec![input],
    )
    .functions
    .remove(0);
    add_function(&mut p, copy_identity, "copy_identity");
    let proof = verify(&source, p).unwrap();
    let certificate = proof.ownership("f").unwrap();
    assert!(certificate.source_inputs().is_empty());
    let cloned = certificate.program().clone();
    assert!(
        cloned
            .blocks
            .iter()
            .flat_map(|block| &block.operations)
            .any(|operation| matches!(operation, khan::ownership::Op::SourceAffineCall { .. }))
    );
    assert!(khan::ownership::verify(&cloned, &Default::default()).is_err());
}

#[test]
fn modular_contract_exhaustion_and_foreign_source_roots_fail_closed() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { left Choice, right Choice }",
        &["Box"],
    );
    let p = modular_identity(&source, 0);
    let proof = verify(&source, p.clone()).unwrap();
    let mut returned: Vec<_> = proof
        .ownership("f")
        .unwrap()
        .exit_summaries()
        .iter()
        .map(|exit| exit.returned_allocations)
        .collect();
    returned.sort_unstable();
    returned.dedup();
    assert_eq!(returned, vec![0, 1, 2]);
    for limits in [
        kir::VerificationLimits {
            max_steps: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_values: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
    ] {
        assert!(kir::verify_shared_affine(&source, source.roots(), p.clone(), &limits).is_err());
    }
    let foreign = shared_source_types::compile(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Box { left Choice, right Choice }",
        &["Box"], &SourceTypeLimits::default(),
    ).unwrap();
    assert!(kir::verify_shared_affine(&source, foreign.roots(), p, &Default::default(),).is_err());
}

#[test]
fn fresh_primitive_buffer_supports_source_bound_mutable_calls_without_returned_loan_profile() {
    let source = source("", &["i64"]);
    let length = value(0, Type::I64);
    let buffer = value(1, Type::BufferI64);
    let observed_length = value(2, Type::I64);
    let mut caller = program(
        &source,
        vec![length],
        vec![ParameterMode::Copy],
        vec![],
        vec![
            instruction(InstructionKind::BufferNew {
                output: buffer,
                length,
            }),
            instruction(InstructionKind::Call {
                callee: "inspect".into(),
                arguments: vec![buffer],
                outputs: vec![],
            }),
            instruction(InstructionKind::BufferLen {
                output: observed_length,
                buffer,
            }),
            instruction(InstructionKind::BufferDrop {
                buffer,
                conditional: false,
            }),
        ],
        vec![],
    );
    caller.profile = LanguageProfile::RowEffectsExperiment0;
    let borrowed = value(0, Type::BufferI64);
    let mut callee = program(
        &source,
        vec![borrowed],
        vec![ParameterMode::InOut],
        vec![],
        vec![instruction(InstructionKind::BufferLen {
            output: value(1, Type::I64),
            buffer: borrowed,
        })],
        vec![],
    )
    .functions
    .remove(0);
    callee.name = "inspect".into();
    caller.functions.push(callee);
    caller
        .source_interfaces
        .insert("inspect".into(), caller.source_interfaces["f"].clone());
    let proof = verify(&source, caller).unwrap();
    assert_exit(&proof, 0);
}

#[test]
fn mutable_source_handle_poststates_join_called_and_unchanged_cfg_paths() {
    for (declarations, root) in [
        ("", "AtomicWeak[i64]"),
        ("record Pair { left Bytes, right Bytes }", "Pair"),
    ] {
        let source = source(declarations, &[root]);
        let handle = value(0, ty(&source, 0));
        let condition = value(1, Type::Bool);
        for mode in [ParameterMode::InOut, ParameterMode::Take] {
            for both_call in [false, true] {
                let call = instruction(InstructionKind::Call {
                    callee: "identity".into(),
                    arguments: vec![handle],
                    outputs: vec![],
                });
                let mut p = program(
                    &source,
                    vec![handle, condition],
                    vec![mode, ParameterMode::Copy],
                    vec![],
                    vec![],
                    vec![],
                );
                p.functions[0].blocks = vec![
                    block(
                        0,
                        vec![handle, condition],
                        vec![],
                        Terminator::Branch {
                            condition,
                            then_edge: Edge {
                                target: BlockId(1),
                                arguments: vec![],
                            },
                            else_edge: Edge {
                                target: BlockId(2),
                                arguments: vec![],
                            },
                        },
                    ),
                    block(
                        1,
                        vec![],
                        vec![call.clone()],
                        Terminator::Jump(Edge {
                            target: BlockId(3),
                            arguments: vec![],
                        }),
                    ),
                    block(
                        2,
                        vec![],
                        if both_call { vec![call] } else { vec![] },
                        Terminator::Jump(Edge {
                            target: BlockId(3),
                            arguments: vec![],
                        }),
                    ),
                    block(
                        3,
                        vec![],
                        if mode == ParameterMode::Take {
                            vec![dropped(handle)]
                        } else {
                            vec![]
                        },
                        Terminator::Return(vec![]),
                    ),
                ];
                let mut callee = program(
                    &source,
                    vec![handle],
                    vec![ParameterMode::InOut],
                    vec![],
                    vec![],
                    vec![],
                )
                .functions
                .remove(0);
                callee.name = "identity".into();
                p.functions.push(callee);
                p.source_interfaces
                    .insert("identity".into(), p.source_interfaces["f"].clone());
                if mode == ParameterMode::Take && !both_call {
                    let mut dropped_in_one_branch = p.clone();
                    dropped_in_one_branch.functions[0].blocks[1].instructions =
                        vec![dropped(handle)];
                    assert!(verify(&source, dropped_in_one_branch).is_err());
                }
                let proof = verify(&source, p).unwrap();
                for exit in proof.ownership("f").unwrap().exit_summaries() {
                    assert_eq!(exit.retained_allocations, 0);
                    assert_eq!(exit.returned_allocations, 0);
                    assert_eq!(exit.pending_jobs, 0);
                }
            }
        }
    }
}

#[test]
fn mutable_source_calls_preserve_loop_carried_storage_without_claiming_termination() {
    let source = source("", &["AtomicWeak[i64]"]);
    let handle = value(0, ty(&source, 0));
    let condition = value(1, Type::Bool);
    let mut p = program(
        &source,
        vec![handle, condition],
        vec![ParameterMode::InOut, ParameterMode::Copy],
        vec![],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![handle, condition],
            vec![],
            Terminator::Branch {
                condition,
                then_edge: Edge {
                    target: BlockId(1),
                    arguments: vec![],
                },
                else_edge: Edge {
                    target: BlockId(2),
                    arguments: vec![],
                },
            },
        ),
        block(
            1,
            vec![],
            vec![instruction(InstructionKind::Call {
                callee: "identity".into(),
                arguments: vec![handle],
                outputs: vec![],
            })],
            Terminator::Jump(Edge {
                target: BlockId(0),
                arguments: vec![handle, condition],
            }),
        ),
        block(2, vec![], vec![], Terminator::Return(vec![])),
    ];
    let mut callee = program(
        &source,
        vec![handle],
        vec![ParameterMode::InOut],
        vec![],
        vec![],
        vec![],
    )
    .functions
    .remove(0);
    callee.name = "identity".into();
    p.functions.push(callee);
    p.source_interfaces
        .insert("identity".into(), p.source_interfaces["f"].clone());
    let proof = verify(&source, p).unwrap();
    for exit in proof.ownership("f").unwrap().exit_summaries() {
        assert_eq!(exit.retained_allocations, 0);
        assert_eq!(exit.returned_allocations, 0);
        assert_eq!(exit.pending_jobs, 0);
    }
}

fn payload_borrow(input: Value, output: Value) -> Instruction {
    instruction(InstructionKind::SharedPayloadBorrow { input, output })
}

fn end_view(input: Value) -> Instruction {
    instruction(InstructionKind::ViewEnd {
        input,
        conditional: false,
    })
}

fn payload_read(input: Value, output: Value, text: bool) -> Instruction {
    if input.ty == Type::BufferI64.into() {
        instruction(InstructionKind::BufferLen {
            output,
            buffer: input,
        })
    } else {
        instruction(InstructionKind::OctetOperation {
            operation: if text {
                khan::octets::Operation::TextLen
            } else {
                khan::octets::Operation::BytesLen
            },
            input,
            indices: vec![],
            output: Some(output),
        })
    }
}

#[test]
fn authenticated_payload_views_read_text_bytes_and_buffer_for_both_strong_families() {
    for family in ["LocalShared", "AtomicShared"] {
        for payload in ["Text", "Bytes", "Buffer<i64>"] {
            let handle = format!("{family}[{payload}]");
            let source = source("", &[&handle, payload]);
            let owner = value(0, ty(&source, 0));
            let view = value(1, ty(&source, 1));
            let child = value(2, view.ty);
            let moved_child = value(3, view.ty);
            let index = value(6, Type::I64);
            for mode in [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut] {
                let mut body = vec![
                    payload_borrow(owner, view),
                    payload_read(view, value(4, Type::I64), payload == "Text"),
                    instruction(InstructionKind::ViewBorrow {
                        input: view,
                        output: child,
                        path: vec![],
                        mode: ParameterMode::In,
                    }),
                    instruction(InstructionKind::ViewMove {
                        input: child,
                        output: moved_child,
                        mode: ParameterMode::In,
                    }),
                    payload_read(moved_child, value(5, Type::I64), payload == "Text"),
                    if view.ty == Type::BufferI64.into() {
                        instruction(InstructionKind::BufferGet {
                            output: value(7, Type::I64),
                            buffer: moved_child,
                            index,
                        })
                    } else {
                        instruction(InstructionKind::OctetOperation {
                            operation: if payload == "Text" {
                                khan::octets::Operation::TextByte
                            } else {
                                khan::octets::Operation::BytesByte
                            },
                            input: moved_child,
                            indices: vec![index],
                            output: Some(value(7, Type::I64)),
                        })
                    },
                    end_view(moved_child),
                    end_view(view),
                ];
                if mode == ParameterMode::Take {
                    body.push(instruction(InstructionKind::SharedDrop { input: owner }));
                }
                let p = program(
                    &source,
                    vec![owner, index],
                    vec![mode, ParameterMode::Copy],
                    vec![],
                    body,
                    vec![],
                );
                let proof = verify(&source, p.clone()).unwrap();
                assert_exit(&proof, 0);
                let raw = proof.ownership("f").unwrap().program().clone();
                assert!(
                    raw.blocks
                        .iter()
                        .flat_map(|b| &b.operations)
                        .any(|op| matches!(op, khan::ownership::Op::SharedPayloadBorrow { .. }))
                );
                assert!(khan::ownership::verify(&raw, &Default::default()).is_err());
                assert!(kir::verify(p, &Default::default()).is_err());
            }
        }
    }
}

#[test]
fn payload_record_descendants_use_payload_paths_and_read_copy_fields() {
    let source = source(
        "record Inner { text Text, marker i64 } record Payload { inner Inner, bytes Bytes }",
        &[
            "LocalShared[Payload]",
            "AtomicShared[Payload]",
            "Payload",
            "Text",
        ],
    );
    for root in [0, 1] {
        let owner = value(0, ty(&source, root));
        let payload = value(1, ty(&source, 2));
        let text = value(2, ty(&source, 3));
        let inner_ty = match source
            .context()
            .definition_of(payload.ty.data().unwrap())
            .unwrap()
        {
            TypeDefinition::Record { fields, .. } => {
                source.context().ground_type(fields[0].ty).unwrap()
            }
            _ => unreachable!(),
        };
        let inner = value(3, inner_ty);
        let p = program(
            &source,
            vec![owner],
            vec![ParameterMode::Take],
            vec![],
            vec![
                payload_borrow(owner, payload),
                instruction(InstructionKind::ViewBorrow {
                    input: payload,
                    output: inner,
                    path: vec![0],
                    mode: ParameterMode::In,
                }),
                instruction(InstructionKind::OwnerRecordField {
                    output: value(4, Type::I64),
                    record: inner,
                    field: 1,
                }),
                instruction(InstructionKind::ViewBorrow {
                    input: payload,
                    output: text,
                    path: vec![0, 0],
                    mode: ParameterMode::In,
                }),
                payload_read(text, value(5, Type::I64), true),
                end_view(text),
                end_view(inner),
                end_view(payload),
                dropped(owner),
            ],
            vec![],
        );
        assert_exit(&verify(&source, p.clone()).unwrap(), 0);
        let mut early_end = p.clone();
        early_end.functions[0].blocks[0].instructions.swap(5, 7);
        assert!(verify(&source, early_end).is_err());
        let mut wrong_path = p;
        if let InstructionKind::ViewBorrow { path, .. } =
            &mut wrong_path.functions[0].blocks[0].instructions[3].kind
        {
            *path = vec![1, 0];
        }
        assert!(verify(&source, wrong_path).is_err());
    }
}

#[test]
fn payload_views_keep_nested_strong_pins_and_lexical_regions() {
    let source = source(
        "record Payload { child AtomicShared[Text] } record Box { handle LocalShared[Payload] }",
        &[
            "Box",
            "LocalShared[Payload]",
            "Payload",
            "AtomicShared[Text]",
            "Text",
        ],
    );
    let owner = value(0, ty(&source, 0));
    let handle = value(1, ty(&source, 1));
    let payload = value(2, ty(&source, 2));
    let child = value(3, ty(&source, 3));
    let text = value(4, ty(&source, 4));
    let p = program(
        &source,
        vec![owner],
        vec![ParameterMode::Take],
        vec![],
        vec![
            instruction(InstructionKind::FieldProjectBegin {
                record: owner,
                output: handle,
                field: 0,
                mode: ParameterMode::In,
                region: 7,
            }),
            payload_borrow(handle, payload),
            instruction(InstructionKind::ViewBorrow {
                input: payload,
                output: child,
                path: vec![0],
                mode: ParameterMode::In,
            }),
            payload_borrow(child, text),
            payload_read(text, value(5, Type::I64), true),
            end_view(text),
            end_view(child),
            end_view(payload),
            instruction(InstructionKind::FieldProjectEnd {
                projection: handle,
                region: 7,
            }),
            dropped(owner),
        ],
        vec![],
    );
    let proof = verify(&source, p.clone()).unwrap();
    assert_exit(&proof, 0);
    for op in proof
        .ownership("f")
        .unwrap()
        .program()
        .blocks
        .iter()
        .flat_map(|b| &b.operations)
    {
        if let khan::ownership::Op::SharedPayloadBorrow { region, .. } = op {
            assert_eq!(*region, khan::ownership::Region(7));
        }
    }
    for premature in [0, 1, 2] {
        let mut invalid = p.clone();
        let end = match premature {
            0 => invalid.functions[0].blocks[0].instructions.remove(8),
            1 => end_view(payload),
            _ => dropped(owner),
        };
        invalid.functions[0].blocks[0].instructions.insert(4, end);
        assert!(verify(&source, invalid).is_err());
    }
}

#[test]
fn payload_view_of_local_strong_owner_allows_unrelated_handle_release_not_origin_release() {
    let source = source("", &["LocalShared[Text]", "Text"]);
    let input = value(0, ty(&source, 1));
    let handle = value(1, ty(&source, 0));
    let retained = value(2, handle.ty);
    let view = value(3, input.ty);
    let p = program(
        &source,
        vec![input],
        vec![ParameterMode::Take],
        vec![],
        vec![
            instruction(InstructionKind::SharedNew {
                input,
                output: handle,
            }),
            payload_borrow(handle, view),
            instruction(InstructionKind::SharedRetain {
                input: handle,
                output: retained,
            }),
            instruction(InstructionKind::SharedDrop { input: retained }),
            payload_read(view, value(4, Type::I64), true),
            end_view(view),
            instruction(InstructionKind::SharedDrop { input: handle }),
        ],
        vec![],
    );
    assert_exit(&verify(&source, p.clone()).unwrap(), 0);
    let mut release_origin = p;
    release_origin.functions[0].blocks[0].instructions[3] =
        instruction(InstructionKind::SharedDrop { input: handle });
    assert!(verify(&source, release_origin).is_err());
}

#[test]
fn payload_reads_admit_copy_and_selected_variants_but_refuse_weak_and_wrong_types() {
    let source = source(
        "enum Choice { A Text, B Bytes }",
        &[
            "LocalWeak[Text]",
            "AtomicWeak[Text]",
            "LocalShared[i64]",
            "AtomicShared[Choice]",
            "LocalShared[Text]",
            "Text",
            "Bytes",
            "Choice",
        ],
    );
    for root in 0..5 {
        let input = value(0, ty(&source, root));
        let output = value(
            1,
            match root {
                0 | 1 => ty(&source, 5),
                2 => Type::I64,
                3 => ty(&source, 7),
                _ => ty(&source, 6),
            },
        );
        let p = program(
            &source,
            vec![input],
            vec![ParameterMode::In],
            vec![],
            if root == 2 {
                vec![payload_borrow(input, output)]
            } else {
                vec![payload_borrow(input, output), end_view(output)]
            },
            vec![],
        );
        assert_eq!(verify(&source, p).is_ok(), matches!(root, 2 | 3));
    }
    let foreign = self::source("", &["LocalShared[Text]", "Text"]);
    let input = value(0, ty(&foreign, 0));
    let view = value(1, ty(&foreign, 1));
    let p = program(
        &foreign,
        vec![input],
        vec![ParameterMode::In],
        vec![],
        vec![payload_borrow(input, view), end_view(view)],
        vec![],
    );
    let other = self::source("", &["LocalShared[Text]", "Text"]);
    assert!(kir::verify_shared_affine(&other, foreign.roots(), p, &Default::default()).is_err());
}

#[test]
fn payload_views_refuse_mutation_exclusive_reborrow_owner_extraction_and_moves() {
    let source = source(
        "record Payload { text Text, marker i64 }",
        &[
            "AtomicShared[Buffer<i64>]",
            "LocalShared[Payload]",
            "Payload",
            "Text",
        ],
    );
    let handle = value(0, ty(&source, 0));
    let buffer = value(1, Type::BufferI64);
    let index = value(2, Type::I64);
    let child = value(3, buffer.ty);
    for misuse in [
        instruction(InstructionKind::BufferSet {
            buffer,
            index,
            value: index,
        }),
        instruction(InstructionKind::BufferMove {
            input: buffer,
            output: child,
        }),
        instruction(InstructionKind::BufferDrop {
            buffer,
            conditional: false,
        }),
        instruction(InstructionKind::ViewBorrow {
            input: buffer,
            output: child,
            path: vec![],
            mode: ParameterMode::InOut,
        }),
        instruction(InstructionKind::ViewMove {
            input: buffer,
            output: child,
            mode: ParameterMode::InOut,
        }),
    ] {
        assert!(
            verify(
                &source,
                program(
                    &source,
                    vec![handle, index],
                    vec![ParameterMode::In, ParameterMode::Copy],
                    vec![],
                    vec![payload_borrow(handle, buffer), misuse, end_view(buffer)],
                    vec![],
                )
            )
            .is_err()
        );
    }
    let owner = value(0, ty(&source, 1));
    let payload = value(1, ty(&source, 2));
    let next = value(2, payload.ty);
    for (field, output_ty) in [(0, ty(&source, 3)), (1, Type::I64)] {
        let extracted = value(3, output_ty);
        let p = program(
            &source,
            vec![owner],
            vec![ParameterMode::In],
            vec![],
            vec![
                payload_borrow(owner, payload),
                instruction(InstructionKind::OwnerFieldTake {
                    parent_in: payload,
                    parent_out: next,
                    output: extracted,
                    path: vec![field],
                }),
                end_view(next),
            ],
            vec![],
        );
        assert!(verify(&source, p).is_err());
    }
}

#[test]
fn payload_views_cross_only_source_bound_readonly_calls_and_returns() {
    let source = source("", &["AtomicShared[Text]", "Text"]);
    let owner = value(0, ty(&source, 0));
    let payload = value(1, ty(&source, 1));
    let reborrow = value(2, payload.ty);
    let mut p = program(
        &source,
        vec![owner],
        vec![ParameterMode::In],
        vec![],
        vec![
            payload_borrow(owner, payload),
            instruction(InstructionKind::ViewBorrow {
                input: payload,
                output: reborrow,
                path: vec![],
                mode: ParameterMode::In,
            }),
            instruction(InstructionKind::Call {
                callee: "inspect".into(),
                arguments: vec![reborrow],
                outputs: vec![],
            }),
            end_view(reborrow),
            end_view(payload),
        ],
        vec![],
    );
    let input = value(0, payload.ty);
    let callee = program(
        &source,
        vec![input],
        vec![ParameterMode::In],
        vec![],
        vec![payload_read(input, value(1, Type::I64), true)],
        vec![],
    )
    .functions
    .remove(0);
    add_function(&mut p, callee, "inspect");
    let proof = verify(&source, p.clone()).unwrap();
    assert_exit(&proof, 0);
    assert!(kir::verify(p, &Default::default()).is_err());
    let mut returned = program(
        &source,
        vec![owner],
        vec![ParameterMode::In],
        vec![payload.ty],
        vec![payload_borrow(owner, payload)],
        vec![payload],
    );
    returned.functions[0].result_loans = vec![Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }],
        mode: ParameterMode::In,
    })];
    let proof = verify(&source, returned.clone()).unwrap();
    let raw = proof.ownership("f").unwrap().program();
    assert!(
        raw.blocks
            .iter()
            .flat_map(|block| &block.operations)
            .any(|operation| {
                matches!(
                    operation,
                    khan::ownership::Op::ReturnSourceBorrowedResults { .. }
                )
            })
    );
    assert!(khan::ownership::verify(raw, &Default::default()).is_err());
    assert!(kir::verify(returned, &Default::default()).is_err());
}

#[test]
fn payload_views_preserve_retained_cfg_controls_and_reject_small_budgets() {
    let source = source("", &["LocalShared[Bytes]", "Bytes"]);
    let owner = value(0, ty(&source, 0));
    let payload = value(1, ty(&source, 1));
    let joined = value(2, payload.ty);
    let mut p = program(
        &source,
        vec![owner],
        vec![ParameterMode::Take],
        vec![],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![owner],
            vec![payload_borrow(owner, payload)],
            Terminator::Jump(Edge {
                target: BlockId(1),
                arguments: vec![payload],
            }),
        ),
        block(
            1,
            vec![joined],
            vec![
                payload_read(joined, value(3, Type::I64), false),
                end_view(joined),
                dropped(owner),
            ],
            Terminator::Return(vec![]),
        ),
    ];
    assert_exit(&verify(&source, p.clone()).unwrap(), 0);
    for limits in [
        kir::VerificationLimits {
            max_steps: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_values: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
    ] {
        assert!(kir::verify_shared_affine(&source, source.roots(), p.clone(), &limits).is_err());
    }
}

#[test]
fn payload_octet_subviews_preserve_origin_and_end_before_payload_parent() {
    for payload_name in ["Text", "Bytes"] {
        let handle_name = format!("AtomicShared[{payload_name}]");
        let source = source("", &[&handle_name, payload_name]);
        let owner = value(0, ty(&source, 0));
        let payload = value(1, ty(&source, 1));
        let slice = value(2, payload.ty);
        let index = value(3, Type::I64);
        let p = program(
            &source,
            vec![owner, index],
            vec![ParameterMode::In, ParameterMode::Copy],
            vec![],
            vec![
                payload_borrow(owner, payload),
                instruction(InstructionKind::OctetProjectBegin {
                    input: payload,
                    output: slice,
                    start: index,
                    end: index,
                    region: 9,
                }),
                payload_read(slice, value(4, Type::I64), payload_name == "Text"),
                instruction(InstructionKind::OctetProjectEnd {
                    projection: slice,
                    region: 9,
                }),
                end_view(payload),
            ],
            vec![],
        );
        assert_exit(&verify(&source, p.clone()).unwrap(), 0);
        let mut early_parent_end = p;
        early_parent_end.functions[0].blocks[0]
            .instructions
            .swap(3, 4);
        assert!(verify(&source, early_parent_end).is_err());
    }
}

#[test]
fn payload_record_selected_alternatives_keep_common_immutable_fields_readable() {
    let source = source(
        "enum Choice { A Text, B Bytes } record Payload { choice Choice, text Text, marker i64 }",
        &["LocalShared[Payload]", "Payload", "Text"],
    );
    let owner = value(0, ty(&source, 0));
    let payload = value(1, ty(&source, 1));
    let text = value(2, ty(&source, 2));
    let p = program(
        &source,
        vec![owner],
        vec![ParameterMode::In],
        vec![],
        vec![
            payload_borrow(owner, payload),
            instruction(InstructionKind::OwnerRecordField {
                record: payload,
                field: 2,
                output: value(3, Type::I64),
            }),
            instruction(InstructionKind::ViewBorrow {
                input: payload,
                output: text,
                path: vec![1],
                mode: ParameterMode::In,
            }),
            payload_read(text, value(4, Type::I64), true),
            end_view(text),
            end_view(payload),
        ],
        vec![],
    );
    let proof = verify(&source, p).unwrap();
    assert_eq!(
        source
            .context()
            .shared_payload_projection(owner.ty.data().unwrap(), Default::default())
            .unwrap()
            .payload()
            .alternative_count(),
        2,
    );
    for exit in proof.ownership("f").unwrap().exit_summaries() {
        assert_eq!(exit.retained_allocations, 0);
        assert_eq!(exit.returned_allocations, 0);
    }
}

fn returned_payload_program(
    source: &SourceTypes,
    family: SharedHandleFamily,
    mode: ParameterMode,
    record: bool,
    forward: bool,
) -> Program {
    let handle = value(0, ty(source, 0));
    let payload = value(1, ty(source, 1));
    let forwarded = value(2, payload.ty);
    let child = value(
        3,
        if record {
            ty(source, 2).into()
        } else {
            payload.ty
        },
    );
    let length = value(4, Type::I64);
    let mut body = vec![instruction(InstructionKind::Call {
        callee: "borrow_payload".into(),
        arguments: vec![handle],
        outputs: vec![payload],
    })];
    if forward {
        body.push(instruction(InstructionKind::Call {
            callee: "forward_payload".into(),
            arguments: vec![payload],
            outputs: vec![forwarded],
        }));
    }
    body.push(instruction(InstructionKind::ViewBorrow {
        input: if forward { forwarded } else { payload },
        output: child,
        path: if record { vec![0] } else { vec![] },
        mode: ParameterMode::In,
    }));
    body.push(payload_read(
        child,
        length,
        matches!(
            source.context().definition_of(child.ty.data().unwrap()),
            Ok(TypeDefinition::OwnedText)
        ),
    ));
    body.push(end_view(child));
    if forward {
        body.push(end_view(forwarded));
    }
    body.extend([end_view(payload), dropped(handle)]);
    let mut p = program(
        source,
        vec![handle],
        vec![ParameterMode::Take],
        vec![Type::I64.into()],
        body,
        vec![length],
    );
    let mut callee = program(
        source,
        vec![handle],
        vec![mode],
        vec![payload.ty],
        vec![payload_borrow(handle, payload)],
        vec![payload],
    )
    .functions
    .remove(0);
    callee.result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::SharedPayload { family }],
        mode: ParameterMode::In,
    });
    add_function(&mut p, callee, "borrow_payload");
    if forward {
        let input = value(0, payload.ty);
        let output = value(1, payload.ty);
        let mut callee = program(
            source,
            vec![input],
            vec![ParameterMode::In],
            vec![output.ty],
            vec![instruction(InstructionKind::ViewBorrow {
                input,
                output,
                path: vec![],
                mode: ParameterMode::In,
            })],
            vec![output],
        )
        .functions
        .remove(0);
        callee.result_loans[0] = Some(ResultLoan {
            input: 0,
            path: vec![],
            mode: ParameterMode::In,
        });
        add_function(&mut p, callee, "forward_payload");
    }
    p
}

#[test]
fn returned_payload_matrix_reads_actual_results_and_releases_all_caller_pins() {
    for (prefix, family) in [
        ("Local", SharedHandleFamily::LocalStrong),
        ("Atomic", SharedHandleFamily::AtomicStrong),
    ] {
        for payload in ["Text", "Bytes", "Buffer<i64>", "Payload"] {
            let handle = format!("{prefix}Shared[{payload}]");
            let source = source(
                "record Payload { text Text, marker i64 }",
                &[&handle, payload, "Text"],
            );
            for mode in [ParameterMode::In, ParameterMode::InOut] {
                for forward in [false, true] {
                    let p = returned_payload_program(
                        &source,
                        family,
                        mode,
                        payload == "Payload",
                        forward,
                    );
                    let proof = verify(&source, p.clone()).unwrap();
                    assert_exit(&proof, 0);
                    assert_source_relation(
                        &proof,
                        "borrow_payload",
                        0,
                        &[LoanPathStep::SharedPayload { family }],
                        khan::ownership::LoanKind::Shared,
                        0,
                    );
                    let raw = proof.ownership("borrow_payload").unwrap().program();
                    assert!(khan::ownership::verify(raw, &Default::default()).is_err());
                    assert!(kir::verify(p, &Default::default()).is_err());
                }
            }
        }
    }
}

#[test]
fn returned_payload_body_ordinal_family_permission_and_type_must_match() {
    let source = source("", &["AtomicShared[Text]", "Text", "Bytes"]);
    let handle = value(0, ty(&source, 0));
    let other = value(1, handle.ty);
    let payload = value(2, ty(&source, 1));
    let mut p = program(
        &source,
        vec![handle, other],
        vec![ParameterMode::In; 2],
        vec![payload.ty],
        vec![payload_borrow(handle, payload)],
        vec![payload],
    );
    p.functions[0].result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }],
        mode: ParameterMode::In,
    });
    let proof = verify(&source, p.clone()).unwrap();
    assert_source_relation(
        &proof,
        "f",
        0,
        &[LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }],
        khan::ownership::LoanKind::Shared,
        0,
    );
    let mut wrong_ordinal = p.clone();
    wrong_ordinal.functions[0].result_loans[0]
        .as_mut()
        .unwrap()
        .input = 1;
    assert!(verify(&source, wrong_ordinal).is_err());
    let mut wrong_body = p.clone();
    wrong_body.functions[0].blocks[0].instructions[0] = payload_borrow(other, payload);
    assert!(verify(&source, wrong_body).is_err());
    for family in [
        SharedHandleFamily::LocalStrong,
        SharedHandleFamily::LocalWeak,
        SharedHandleFamily::AtomicWeak,
    ] {
        let mut wrong_family = p.clone();
        wrong_family.functions[0].result_loans[0]
            .as_mut()
            .unwrap()
            .path = vec![LoanPathStep::SharedPayload { family }];
        assert!(verify(&source, wrong_family).is_err());
    }
    let mut exclusive = p.clone();
    exclusive.functions[0].input_modes[0] = ParameterMode::InOut;
    exclusive.functions[0].result_loans[0]
        .as_mut()
        .unwrap()
        .mode = ParameterMode::InOut;
    assert!(verify(&source, exclusive).is_err());
    let mut taken = p.clone();
    taken.functions[0].input_modes[0] = ParameterMode::Take;
    assert!(verify(&source, taken).is_err());
    let mut wrong_type = p.clone();
    wrong_type.functions[0].outputs[0] = ty(&source, 2).into();
    assert!(verify(&source, wrong_type).is_err());
    let mut extra_field = p.clone();
    extra_field.functions[0].result_loans[0]
        .as_mut()
        .unwrap()
        .path
        .push(LoanPathStep::RecordField(0));
    assert!(verify(&source, extra_field).is_err());
    for limits in [
        kir::VerificationLimits {
            max_steps: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
        kir::VerificationLimits {
            max_values: 1,
            ..Default::default()
        },
    ] {
        assert!(kir::verify_shared_affine(&source, source.roots(), p.clone(), &limits).is_err());
    }
}

#[test]
fn returned_payload_composes_record_steps_before_after_and_nested_boundaries() {
    let source = source(
        "record Payload { child AtomicShared[Text], text Text } record Box { handle LocalShared[Payload] }",
        &[
            "Box",
            "LocalShared[Payload]",
            "Payload",
            "AtomicShared[Text]",
            "Text",
        ],
    );
    let owner = value(0, ty(&source, 0));
    let handle = value(1, ty(&source, 1));
    let payload = value(2, ty(&source, 2));
    let child = value(3, ty(&source, 3));
    let text = value(4, ty(&source, 4));
    for nested in [false, true] {
        let mut body = vec![
            instruction(InstructionKind::ViewBorrow {
                input: owner,
                output: handle,
                path: vec![0],
                mode: ParameterMode::In,
            }),
            payload_borrow(handle, payload),
        ];
        let mut path = vec![
            LoanPathStep::RecordField(0),
            LoanPathStep::SharedPayload {
                family: SharedHandleFamily::LocalStrong,
            },
        ];
        if nested {
            body.extend([
                instruction(InstructionKind::ViewBorrow {
                    input: payload,
                    output: child,
                    path: vec![0],
                    mode: ParameterMode::In,
                }),
                payload_borrow(child, text),
            ]);
            path.extend([
                LoanPathStep::RecordField(0),
                LoanPathStep::SharedPayload {
                    family: SharedHandleFamily::AtomicStrong,
                },
            ]);
        } else {
            body.push(instruction(InstructionKind::ViewBorrow {
                input: payload,
                output: text,
                path: vec![1],
                mode: ParameterMode::In,
            }));
            path.push(LoanPathStep::RecordField(1));
        }
        let mut callee = program(
            &source,
            vec![owner],
            vec![ParameterMode::InOut],
            vec![text.ty],
            body,
            vec![text],
        )
        .functions
        .remove(0);
        callee.result_loans[0] = Some(ResultLoan {
            input: 0,
            path: path.clone(),
            mode: ParameterMode::In,
        });
        let returned = value(5, text.ty);
        let length = value(6, Type::I64);
        let mut p = program(
            &source,
            vec![owner],
            vec![ParameterMode::Take],
            vec![Type::I64.into()],
            vec![
                instruction(InstructionKind::Call {
                    callee: "nested".into(),
                    arguments: vec![owner],
                    outputs: vec![returned],
                }),
                payload_read(returned, length, true),
                end_view(returned),
                dropped(owner),
            ],
            vec![length],
        );
        add_function(&mut p, callee, "nested");
        let proof = verify(&source, p.clone()).unwrap();
        assert_exit(&proof, 0);
        assert_source_relation(
            &proof,
            "nested",
            0,
            &path,
            khan::ownership::LoanKind::Shared,
            0,
        );
        let mut wrong_field = p;
        wrong_field.functions[1].result_loans[0]
            .as_mut()
            .unwrap()
            .path[0] = LoanPathStep::RecordField(1);
        assert!(verify(&source, wrong_field).is_err());
    }
}

#[test]
fn readonly_payload_forwarding_keeps_actual_parent_and_refuses_mutable_arguments() {
    let source = source("", &["AtomicShared[Text]", "Text"]);
    let p = returned_payload_program(
        &source,
        SharedHandleFamily::AtomicStrong,
        ParameterMode::In,
        false,
        true,
    );
    let mut early_parent = p.clone();
    early_parent.functions[0].blocks[0].instructions.swap(4, 5);
    assert!(verify(&source, early_parent).is_err());
    let mut mutable = p.clone();
    mutable.functions[2].input_modes[0] = ParameterMode::InOut;
    assert!(verify(&source, mutable).is_err());
    let mut consuming = p.clone();
    consuming.functions[2].input_modes[0] = ParameterMode::Take;
    assert!(verify(&source, consuming).is_err());
    let mut missing_pin = p;
    missing_pin.functions[0].blocks[0]
        .instructions
        .insert(2, dropped(value(0, ty(&source, 0))));
    assert!(verify(&source, missing_pin).is_err());
}

#[test]
fn returned_payload_call_preserves_actual_lexical_argument_region() {
    let source = source(
        "record Box { handle AtomicShared[Text] }",
        &["Box", "AtomicShared[Text]", "Text"],
    );
    let owner = value(0, ty(&source, 0));
    let handle = value(1, ty(&source, 1));
    let payload = value(2, ty(&source, 2));
    let length = value(3, Type::I64);
    let mut p = program(
        &source,
        vec![owner],
        vec![ParameterMode::Take],
        vec![Type::I64.into()],
        vec![
            instruction(InstructionKind::FieldProjectBegin {
                record: owner,
                output: handle,
                field: 0,
                mode: ParameterMode::In,
                region: 7,
            }),
            instruction(InstructionKind::Call {
                callee: "borrow".into(),
                arguments: vec![handle],
                outputs: vec![payload],
            }),
            payload_read(payload, length, true),
            end_view(payload),
            instruction(InstructionKind::FieldProjectEnd {
                projection: handle,
                region: 7,
            }),
            dropped(owner),
        ],
        vec![length],
    );
    let input = value(0, handle.ty);
    let output = value(1, payload.ty);
    let mut callee = program(
        &source,
        vec![input],
        vec![ParameterMode::In],
        vec![output.ty],
        vec![payload_borrow(input, output)],
        vec![output],
    )
    .functions
    .remove(0);
    callee.result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }],
        mode: ParameterMode::In,
    });
    add_function(&mut p, callee, "borrow");
    assert_exit(&verify(&source, p.clone()).unwrap(), 0);
    let mut expired_parent = p.clone();
    expired_parent.functions[0].blocks[0]
        .instructions
        .swap(3, 4);
    assert!(verify(&source, expired_parent).is_err());
    let mut wrong_region = p;
    wrong_region.functions[0].blocks[0].instructions[4] =
        instruction(InstructionKind::FieldProjectEnd {
            projection: handle,
            region: 8,
        });
    assert!(verify(&source, wrong_region).is_err());
}

#[test]
fn returned_payload_poststates_allow_unrelated_mutation_but_reject_origin_overlap() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text } record Other { choice Choice, text Text }",
        &["AtomicShared[Text]", "Text", "Other"],
    );
    let handle = value(0, ty(&source, 0));
    let other = value(1, ty(&source, 2));
    let payload = value(2, ty(&source, 1));
    let length = value(3, Type::I64);
    let mut p = program(
        &source,
        vec![handle, other],
        vec![ParameterMode::Take; 2],
        vec![Type::I64.into()],
        vec![
            instruction(InstructionKind::Call {
                callee: "borrow".into(),
                arguments: vec![handle, other],
                outputs: vec![payload],
            }),
            instruction(InstructionKind::Call {
                callee: "mutate".into(),
                arguments: vec![other],
                outputs: vec![],
            }),
            payload_read(payload, length, true),
            end_view(payload),
            dropped(other),
            dropped(handle),
        ],
        vec![length],
    );
    let mut callee = program(
        &source,
        vec![handle, other],
        vec![ParameterMode::In, ParameterMode::InOut],
        vec![payload.ty],
        vec![payload_borrow(handle, payload)],
        vec![payload],
    )
    .functions
    .remove(0);
    callee.result_loans[0] = Some(ResultLoan {
        input: 0,
        path: vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }],
        mode: ParameterMode::In,
    });
    add_function(&mut p, callee, "borrow");
    let mutate = program(
        &source,
        vec![other],
        vec![ParameterMode::InOut],
        vec![],
        vec![],
        vec![],
    )
    .functions
    .remove(0);
    add_function(&mut p, mutate, "mutate");
    let proof = verify(&source, p.clone()).unwrap();
    for exit in proof.ownership("f").unwrap().exit_summaries() {
        assert_eq!(exit.retained_allocations, 0);
        assert_eq!(exit.returned_allocations, 0);
        assert_eq!(exit.pending_jobs, 0);
    }
    let overlap = program(
        &source,
        vec![handle],
        vec![ParameterMode::InOut],
        vec![],
        vec![],
        vec![],
    )
    .functions
    .remove(0);
    add_function(&mut p, overlap, "overlap");
    p.functions[0].blocks[0].instructions[1] = instruction(InstructionKind::Call {
        callee: "overlap".into(),
        arguments: vec![handle],
        outputs: vec![],
    });
    assert!(verify(&source, p).is_err());
}

#[test]
fn record_only_return_from_payload_argument_keeps_actual_caller_storage_chain() {
    let source = source(
        "record Payload { text Text, marker i64 }",
        &["LocalShared[Payload]", "Payload", "Text"],
    );
    let mut p = returned_payload_program(
        &source,
        SharedHandleFamily::LocalStrong,
        ParameterMode::In,
        true,
        true,
    );
    let forwarded = value(2, ty(&source, 2));
    p.functions[0].blocks[0].instructions[1] = instruction(InstructionKind::Call {
        callee: "forward_payload".into(),
        arguments: vec![value(1, ty(&source, 1))],
        outputs: vec![forwarded],
    });
    p.functions[0].blocks[0].instructions[2] = instruction(InstructionKind::ViewBorrow {
        input: forwarded,
        output: value(3, forwarded.ty),
        path: vec![],
        mode: ParameterMode::In,
    });
    p.functions[0].blocks[0].instructions[5] = end_view(forwarded);
    let input = value(0, ty(&source, 1));
    let output = value(1, forwarded.ty);
    p.functions[2].outputs = vec![output.ty];
    p.functions[2].result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::RecordField(0)];
    p.functions[2].blocks[0].instructions[0] = instruction(InstructionKind::ViewBorrow {
        input,
        output,
        path: vec![0],
        mode: ParameterMode::In,
    });
    p.functions[2].blocks[0].terminator = Terminator::Return(vec![output]);
    let proof = verify(&source, p.clone()).unwrap();
    assert_exit(&proof, 0);
    assert_source_relation(
        &proof,
        "forward_payload",
        0,
        &[LoanPathStep::RecordField(0)],
        khan::ownership::LoanKind::Shared,
        0,
    );
    let mut early_parent = p;
    early_parent.functions[0].blocks[0].instructions.swap(5, 6);
    assert!(verify(&source, early_parent).is_err());
}

#[test]
fn payload_result_signatures_admit_immutable_variants_but_refuse_weak_and_copy_targets() {
    for (declarations, handle_name, payload_name, mode) in [
        ("", "AtomicWeak[Text]", "Text", ParameterMode::In),
        ("", "LocalShared[i64]", "i64", ParameterMode::Copy),
        (
            "enum Choice { Left Text, Right Bytes }",
            "AtomicShared[Choice]",
            "Choice",
            ParameterMode::In,
        ),
    ] {
        let source = source(declarations, &[handle_name, payload_name]);
        let handle = value(0, ty(&source, 0));
        let payload = value(1, ty(&source, 1));
        let mut p = program(
            &source,
            vec![handle],
            vec![ParameterMode::In],
            vec![payload.ty],
            vec![payload_borrow(handle, payload)],
            vec![payload],
        );
        p.functions[0].result_loans[0] = Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::SharedPayload {
                family: if handle_name.starts_with("Local") {
                    SharedHandleFamily::LocalStrong
                } else {
                    SharedHandleFamily::AtomicStrong
                },
            }],
            mode,
        });
        assert_eq!(verify(&source, p).is_ok(), payload_name == "Choice");
    }
}

#[test]
fn returned_payload_origin_uses_signature_ordinal_including_copy_inputs() {
    let source = source("", &["AtomicShared[Text]", "Text"]);
    let scalar = value(0, Type::I64);
    let handle = value(1, ty(&source, 0));
    let payload = value(2, ty(&source, 1));
    for mode in [ParameterMode::In, ParameterMode::InOut] {
        let mut p = program(
            &source,
            vec![scalar, handle],
            vec![ParameterMode::Copy, mode],
            vec![payload.ty],
            vec![payload_borrow(handle, payload)],
            vec![payload],
        );
        let path = vec![LoanPathStep::SharedPayload {
            family: SharedHandleFamily::AtomicStrong,
        }];
        p.functions[0].result_loans[0] = Some(ResultLoan {
            input: 1,
            path: path.clone(),
            mode: ParameterMode::In,
        });
        let proof = verify(&source, p).unwrap();
        assert_source_relation(&proof, "f", 1, &path, khan::ownership::LoanKind::Shared, 0);
    }
}

#[test]
fn returned_payload_origins_survive_borrowed_owner_cfg_rebinding() {
    for (prefix, family) in [
        ("Local", SharedHandleFamily::LocalStrong),
        ("Atomic", SharedHandleFamily::AtomicStrong),
    ] {
        let strong = format!("{prefix}Shared[Text]");
        let declaration = format!("record Box {{ handle {strong} }}");
        let source = source(&declaration, &[&strong, "Text", "Box"]);
        for record in [false, true] {
            for mode in [ParameterMode::In, ParameterMode::InOut] {
                let original = value(0, ty(&source, if record { 2 } else { 0 }));
                let alternate = value(1, original.ty);
                let rebound = value(10, original.ty);
                let rebound_alternate = value(11, alternate.ty);
                let handle = value(12, ty(&source, 0));
                let payload = value(13, ty(&source, 1));
                let mut path = Vec::new();
                let mut body = Vec::new();
                let input = if record {
                    path.push(LoanPathStep::RecordField(0));
                    body.push(instruction(InstructionKind::ViewBorrow {
                        input: rebound,
                        output: handle,
                        path: vec![0],
                        mode: ParameterMode::In,
                    }));
                    handle
                } else {
                    rebound
                };
                path.push(LoanPathStep::SharedPayload { family });
                body.push(payload_borrow(input, payload));
                let mut p = program(
                    &source,
                    vec![original, alternate],
                    vec![mode; 2],
                    vec![payload.ty],
                    vec![],
                    vec![],
                );
                p.functions[0].result_loans[0] = Some(ResultLoan {
                    input: 0,
                    path: path.clone(),
                    mode: ParameterMode::In,
                });
                p.functions[0].blocks = vec![
                    block(
                        0,
                        vec![original, alternate],
                        vec![],
                        Terminator::Jump(Edge {
                            target: BlockId(1),
                            arguments: vec![original, alternate],
                        }),
                    ),
                    block(
                        1,
                        vec![rebound, rebound_alternate],
                        body,
                        Terminator::Return(vec![payload]),
                    ),
                ];
                let proof = verify(&source, p.clone()).unwrap();
                assert_source_relation(&proof, "f", 0, &path, khan::ownership::LoanKind::Shared, 0);
                assert!(
                    khan::ownership::verify(
                        proof.ownership("f").unwrap().program(),
                        &Default::default(),
                    )
                    .is_err()
                );
                assert!(kir::verify(p.clone(), &Default::default()).is_err());

                // Rebinding a same-typed alternate into the same SSA parameter must
                // not turn its storage into the annotated original input.
                if let Terminator::Jump(edge) = &mut p.functions[0].blocks[0].terminator {
                    edge.arguments.swap(0, 1);
                }
                assert!(verify(&source, p.clone()).is_err());

                // The swapped CFG itself is legal when the annotation names its
                // actual original input, rather than merely matching its type.
                p.functions[0].result_loans[0].as_mut().unwrap().input = 1;
                let proof = verify(&source, p.clone()).unwrap();
                assert_source_relation(&proof, "f", 1, &path, khan::ownership::LoanKind::Shared, 0);
                assert!(
                    khan::ownership::verify(
                        proof.ownership("f").unwrap().program(),
                        &Default::default(),
                    )
                    .is_err()
                );
                assert!(kir::verify(p, &Default::default()).is_err());
            }
        }
    }
}

#[test]
fn returned_payload_descendant_stays_live_while_original_input_is_cfg_rebound() {
    for (prefix, family) in [
        ("Local", SharedHandleFamily::LocalStrong),
        ("Atomic", SharedHandleFamily::AtomicStrong),
    ] {
        let strong = format!("{prefix}Shared[Payload]");
        let declaration =
            format!("record Payload {{ text Text }} record Box {{ handle {strong} }}");
        let source = source(&declaration, &[&strong, "Payload", "Text", "Box"]);
        for record in [false, true] {
            for mode in [ParameterMode::In, ParameterMode::InOut] {
                let original = value(0, ty(&source, if record { 3 } else { 0 }));
                let handle = value(1, ty(&source, 0));
                let payload = value(2, ty(&source, 1));
                let text = value(3, ty(&source, 2));
                let rebound = value(10, original.ty);
                let mut path = Vec::new();
                let mut body = Vec::new();
                let input = if record {
                    path.push(LoanPathStep::RecordField(0));
                    body.push(instruction(InstructionKind::ViewBorrow {
                        input: original,
                        output: handle,
                        path: vec![0],
                        mode: ParameterMode::In,
                    }));
                    handle
                } else {
                    original
                };
                body.extend([
                    payload_borrow(input, payload),
                    instruction(InstructionKind::ViewBorrow {
                        input: payload,
                        output: text,
                        path: vec![0],
                        mode: ParameterMode::In,
                    }),
                ]);
                path.extend([
                    LoanPathStep::SharedPayload { family },
                    LoanPathStep::RecordField(0),
                ]);
                let mut p = program(
                    &source,
                    vec![original],
                    vec![mode],
                    vec![text.ty],
                    vec![],
                    vec![],
                );
                p.functions[0].result_loans[0] = Some(ResultLoan {
                    input: 0,
                    path: path.clone(),
                    mode: ParameterMode::In,
                });
                p.functions[0].blocks = vec![
                    block(
                        0,
                        vec![original],
                        body,
                        Terminator::Jump(Edge {
                            target: BlockId(1),
                            arguments: vec![original],
                        }),
                    ),
                    block(
                        1,
                        vec![rebound],
                        vec![payload_read(text, value(11, Type::I64), true)],
                        Terminator::Return(vec![text]),
                    ),
                ];
                let proof = verify(&source, p.clone()).unwrap();
                assert_source_relation(&proof, "f", 0, &path, khan::ownership::LoanKind::Shared, 0);
                assert!(
                    khan::ownership::verify(
                        proof.ownership("f").unwrap().program(),
                        &Default::default(),
                    )
                    .is_err()
                );
                assert!(kir::verify(p, &Default::default()).is_err());
            }
        }
    }
}

#[test]
fn ordinary_record_field_source_return_survives_original_input_cfg_rebinding() {
    for prefix in ["Local", "Atomic"] {
        let declaration = format!("record Box {{ handle {prefix}Shared[Text], text Text }}");
        let source = source(&declaration, &["Box", "Text"]);
        for mode in [ParameterMode::In, ParameterMode::InOut] {
            for borrow_before_edge in [false, true] {
                let original = value(0, ty(&source, 0));
                let rebound = value(10, original.ty);
                let text = value(11, ty(&source, 1));
                let borrow = instruction(InstructionKind::ViewBorrow {
                    input: if borrow_before_edge {
                        original
                    } else {
                        rebound
                    },
                    output: text,
                    path: vec![1],
                    mode: ParameterMode::In,
                });
                let mut p = program(
                    &source,
                    vec![original],
                    vec![mode],
                    vec![text.ty],
                    vec![],
                    vec![],
                );
                let path = vec![LoanPathStep::RecordField(1)];
                p.functions[0].result_loans[0] = Some(ResultLoan {
                    input: 0,
                    path: path.clone(),
                    mode: ParameterMode::In,
                });
                let mut after_edge = Vec::new();
                if !borrow_before_edge {
                    after_edge.push(borrow.clone());
                }
                after_edge.push(payload_read(text, value(12, Type::I64), true));
                p.functions[0].blocks = vec![
                    block(
                        0,
                        vec![original],
                        if borrow_before_edge {
                            vec![borrow]
                        } else {
                            vec![]
                        },
                        Terminator::Jump(Edge {
                            target: BlockId(1),
                            arguments: vec![original],
                        }),
                    ),
                    block(1, vec![rebound], after_edge, Terminator::Return(vec![text])),
                ];
                let proof = verify(&source, p.clone()).unwrap();
                assert_source_relation(&proof, "f", 0, &path, khan::ownership::LoanKind::Shared, 0);
                for exit in proof.ownership("f").unwrap().exit_summaries() {
                    assert!(
                        exit.returned_borrows.is_empty(),
                        "source-only returns must not duplicate legacy returned-loan facts"
                    );
                }
                assert!(
                    khan::ownership::verify(
                        proof.ownership("f").unwrap().program(),
                        &Default::default(),
                    )
                    .is_err()
                );
                assert!(kir::verify(p, &Default::default()).is_err());
            }
        }
    }
}

#[test]
fn owned_source_results_keep_signature_ordinals_across_copy_gaps() {
    let source = source(
        "",
        &[
            "LocalShared[i64]",
            "LocalWeak[i64]",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
        ],
    );
    for root in 0..4 {
        let scalar = value(40, Type::I64);
        let owner = value(2, ty(&source, root));
        let output = value(90, owner.ty);
        let p = program(
            &source,
            vec![scalar, owner],
            vec![ParameterMode::Copy, ParameterMode::Take],
            vec![scalar.ty, owner.ty],
            vec![moved(owner, output)],
            vec![scalar, output],
        );
        let proof = verify(&source, p).unwrap();
        assert_owned_results(&proof, "f", &[(1, owner.ty, &[1])]);
    }
}

#[test]
fn retained_and_downgraded_source_results_follow_actual_shared_reborrows() {
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[i64]");
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&strong_name, &weak_name]);
        for mode in [ParameterMode::Take, ParameterMode::In, ParameterMode::InOut] {
            let scalar = value(0, Type::I64);
            let strong = value(1, ty(&source, 0));
            let gap = value(2, Type::Bool);
            let weak = value(3, ty(&source, 1));
            let strong_view = value(4, strong.ty);
            let weak_view = value(5, weak.ty);
            let retained = value(6, strong.ty);
            let downgraded = value(7, weak.ty);
            let weak_retained = value(8, weak.ty);
            let empty = value(9, weak.ty);
            let strong_out = value(10, strong.ty);
            let downgraded_out = value(11, weak.ty);
            let weak_out = value(12, weak.ty);
            let empty_out = value(13, weak.ty);
            let mut body = vec![
                instruction(InstructionKind::ViewBorrow {
                    input: strong,
                    output: strong_view,
                    path: vec![],
                    mode: ParameterMode::In,
                }),
                instruction(InstructionKind::ViewBorrow {
                    input: weak,
                    output: weak_view,
                    path: vec![],
                    mode: ParameterMode::In,
                }),
                instruction(InstructionKind::SharedRetain {
                    input: strong_view,
                    output: retained,
                }),
                instruction(InstructionKind::SharedDowngrade {
                    input: strong_view,
                    output: downgraded,
                }),
                instruction(InstructionKind::WeakRetain {
                    input: weak_view,
                    output: weak_retained,
                }),
                instruction(InstructionKind::WeakEmpty { output: empty }),
                end_view(weak_view),
                end_view(strong_view),
            ];
            if mode == ParameterMode::Take {
                body.extend([dropped(strong), dropped(weak)]);
            }
            body.extend([
                moved(retained, strong_out),
                moved(downgraded, downgraded_out),
                moved(weak_retained, weak_out),
                moved(empty, empty_out),
            ]);
            let p = program(
                &source,
                vec![scalar, strong, gap, weak],
                vec![ParameterMode::Copy, mode, ParameterMode::Copy, mode],
                vec![scalar.ty, strong.ty, weak.ty, weak.ty, weak.ty],
                body,
                vec![scalar, strong_out, downgraded_out, weak_out, empty_out],
            );
            let proof = verify(&source, p).unwrap();
            assert_owned_results(
                &proof,
                "f",
                &[
                    (1, strong.ty, &[1]),
                    (2, weak.ty, &[1]),
                    (3, weak.ty, &[3]),
                    (4, weak.ty, &[]),
                ],
            );
        }
    }
}

#[test]
fn fresh_owned_results_do_not_depend_on_unrelated_live_inputs_or_copy_payloads() {
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[i64]");
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&strong_name, &weak_name]);
        let scalar = value(0, Type::I64);
        let unrelated = value(1, ty(&source, 0));
        let strong = value(2, unrelated.ty);
        let weak = value(3, ty(&source, 1));
        let strong_out = value(4, strong.ty);
        let weak_out = value(5, weak.ty);
        let p = program(
            &source,
            vec![scalar, unrelated],
            vec![ParameterMode::Copy, ParameterMode::In],
            vec![strong.ty, weak.ty],
            vec![
                instruction(InstructionKind::SharedNew {
                    input: scalar,
                    output: strong,
                }),
                instruction(InstructionKind::WeakEmpty { output: weak }),
                moved(strong, strong_out),
                moved(weak, weak_out),
            ],
            vec![strong_out, weak_out],
        );
        assert_owned_results(
            &verify(&source, p).unwrap(),
            "f",
            &[(0, strong.ty, &[]), (1, weak.ty, &[])],
        );
    }
}

#[test]
fn shared_new_owned_text_and_record_results_keep_consumed_payload_dependencies() {
    for prefix in ["Local", "Atomic"] {
        for payload_name in ["Text", "Payload"] {
            let strong_name = format!("{prefix}Shared[{payload_name}]");
            let source = source(
                "record Payload { text Text, bytes Bytes }",
                &[payload_name, &strong_name],
            );
            let scalar = value(0, Type::I64);
            let payload = value(1, ty(&source, 0));
            let strong = value(2, ty(&source, 1));
            let output = value(3, strong.ty);
            let p = program(
                &source,
                vec![scalar, payload],
                vec![ParameterMode::Copy, ParameterMode::Take],
                vec![strong.ty],
                vec![
                    instruction(InstructionKind::SharedNew {
                        input: payload,
                        output: strong,
                    }),
                    moved(strong, output),
                ],
                vec![output],
            );
            assert_owned_results(&verify(&source, p).unwrap(), "f", &[(0, strong.ty, &[1])]);
        }
    }
}

#[test]
fn returned_upgrade_and_unwrap_results_preserve_dependencies_in_every_selected_arm() {
    for prefix in ["Local", "Atomic"] {
        for payload_name in ["Text", "Marker"] {
            let roots = [
                format!("{prefix}Weak[{payload_name}]"),
                format!("{prefix}Shared[{payload_name}]"),
                format!("{prefix}Upgrade[{payload_name}]"),
                format!("{prefix}Unwrap[{payload_name}]"),
                payload_name.into(),
            ];
            let source = source(
                "record Marker { code i64 }",
                &roots.iter().map(String::as_str).collect::<Vec<_>>(),
            );
            for unwrap in [false, true] {
                let scalar = value(0, Type::I64);
                let input = value(1, ty(&source, usize::from(unwrap)));
                let outcome = value(2, ty(&source, if unwrap { 3 } else { 2 }));
                let output = value(3, outcome.ty);
                let p = program(
                    &source,
                    vec![scalar, input],
                    vec![
                        ParameterMode::Copy,
                        if unwrap {
                            ParameterMode::Take
                        } else {
                            ParameterMode::In
                        },
                    ],
                    vec![outcome.ty],
                    vec![
                        instruction(if unwrap {
                            InstructionKind::SharedUnwrap {
                                input,
                                output: outcome,
                            }
                        } else {
                            InstructionKind::SharedUpgrade {
                                input,
                                output: outcome,
                            }
                        }),
                        moved(outcome, output),
                    ],
                    vec![output],
                );
                let proof = verify(&source, p).unwrap();
                assert_owned_results(&proof, "f", &[(0, outcome.ty, &[1])]);
                let variants: std::collections::BTreeSet<_> = proof
                    .ownership("f")
                    .unwrap()
                    .exit_summaries()
                    .iter()
                    .map(|exit| {
                        exit.source_owned_results[0]
                            .shape()
                            .active_variant()
                            .unwrap()
                    })
                    .collect();
                assert_eq!(variants, [0, 1].into());
            }
        }
    }
}

#[test]
fn outcome_payload_extraction_distinguishes_dependent_success_from_independent_empty_weak() {
    for prefix in ["Local", "Atomic"] {
        let roots = [
            format!("{prefix}Weak[Text]"),
            format!("{prefix}Shared[Text]"),
            format!("{prefix}Upgrade[Text]"),
            format!("{prefix}Unwrap[Text]"),
            "Text".into(),
        ];
        let source = source("", &roots.iter().map(String::as_str).collect::<Vec<_>>());
        for unwrap in [false, true] {
            let input = value(0, ty(&source, usize::from(unwrap)));
            let outcome = value(1, ty(&source, if unwrap { 3 } else { 2 }));
            let success = value(2, ty(&source, if unwrap { 4 } else { 1 }));
            let failure = value(3, ty(&source, 1));
            let rebuilt = value(4, failure.ty);
            let success_weak = value(5, ty(&source, 0));
            let failure_weak = value(6, success_weak.ty);
            let success_out = value(7, success_weak.ty);
            let failure_out = value(8, success_weak.ty);
            let mut successful = vec![instruction(InstructionKind::VariantPayload {
                input: outcome,
                output: success,
                variant: 0,
            })];
            let strong = if unwrap {
                successful.push(instruction(InstructionKind::SharedNew {
                    input: success,
                    output: rebuilt,
                }));
                rebuilt
            } else {
                success
            };
            successful.extend([
                instruction(InstructionKind::SharedDowngrade {
                    input: strong,
                    output: success_weak,
                }),
                dropped(strong),
                moved(success_weak, success_out),
            ]);
            let mut failed = if unwrap {
                vec![
                    instruction(InstructionKind::VariantPayload {
                        input: outcome,
                        output: failure,
                        variant: 1,
                    }),
                    instruction(InstructionKind::SharedDowngrade {
                        input: failure,
                        output: failure_weak,
                    }),
                    dropped(failure),
                ]
            } else {
                vec![
                    dropped(outcome),
                    instruction(InstructionKind::WeakEmpty {
                        output: failure_weak,
                    }),
                ]
            };
            failed.push(moved(failure_weak, failure_out));
            let mut p = program(
                &source,
                vec![input],
                vec![if unwrap {
                    ParameterMode::Take
                } else {
                    ParameterMode::In
                }],
                vec![success_out.ty],
                vec![],
                vec![],
            );
            p.functions[0].blocks = vec![
                block(
                    0,
                    vec![input],
                    vec![instruction(if unwrap {
                        InstructionKind::SharedUnwrap {
                            input,
                            output: outcome,
                        }
                    } else {
                        InstructionKind::SharedUpgrade {
                            input,
                            output: outcome,
                        }
                    })],
                    Terminator::TagSwitch {
                        input: outcome,
                        cases: vec![
                            (
                                0,
                                Edge {
                                    target: BlockId(1),
                                    arguments: vec![],
                                },
                            ),
                            (
                                1,
                                Edge {
                                    target: BlockId(2),
                                    arguments: vec![],
                                },
                            ),
                        ],
                    },
                ),
                block(1, vec![], successful, Terminator::Return(vec![success_out])),
                block(2, vec![], failed, Terminator::Return(vec![failure_out])),
            ];
            let proof = verify(&source, p).unwrap();
            let mut observed = std::collections::BTreeSet::new();
            for exit in proof.ownership("f").unwrap().exit_summaries() {
                let [result] = exit.source_owned_results.as_slice() else {
                    panic!("one owned weak result per selected outcome");
                };
                assert_eq!(result.result_ordinal(), 0);
                assert_eq!(result.shape().ground_type(), success_out.ty.data().unwrap());
                observed.insert(result.input_dependencies().to_vec());
            }
            let expected = if unwrap {
                vec![vec![0]]
            } else {
                vec![vec![], vec![0]]
            };
            assert_eq!(observed, expected.into_iter().collect());
        }
    }
}

#[test]
fn record_pack_and_field_extraction_publish_storage_dependencies_not_leaf_representatives() {
    for prefix in ["Local", "Atomic"] {
        let declaration = format!(
            "record Pair {{ left {prefix}Shared[i64], right {prefix}Weak[i64], marker i64 }}"
        );
        let strong_name = format!("{prefix}Shared[i64]");
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source(&declaration, &["Pair", &strong_name, &weak_name]);
        let strong = value(0, ty(&source, 1));
        let scalar = value(1, Type::I64);
        let weak = value(2, ty(&source, 2));
        let pair = value(3, ty(&source, 0));
        let output = value(4, pair.ty);
        let p = program(
            &source,
            vec![strong, scalar, weak],
            vec![
                ParameterMode::Take,
                ParameterMode::Copy,
                ParameterMode::Take,
            ],
            vec![pair.ty],
            vec![
                instruction(InstructionKind::OwnerRecordConstruct {
                    output: pair,
                    fields: vec![strong, weak, scalar],
                }),
                moved(pair, output),
            ],
            vec![output],
        );
        assert_owned_results(&verify(&source, p).unwrap(), "f", &[(0, pair.ty, &[0, 2])]);

        let parent = value(1, pair.ty);
        let remainder = value(2, parent.ty);
        let extracted = value(3, weak.ty);
        let output = value(4, extracted.ty);
        let p = program(
            &source,
            vec![strong, parent],
            vec![ParameterMode::In, ParameterMode::Take],
            vec![extracted.ty],
            vec![
                instruction(InstructionKind::OwnerFieldTake {
                    parent_in: parent,
                    parent_out: remainder,
                    output: extracted,
                    path: vec![1],
                }),
                dropped(remainder),
                moved(extracted, output),
            ],
            vec![output],
        );
        assert_owned_results(&verify(&source, p).unwrap(), "f", &[(0, weak.ty, &[1])]);
    }
}

#[test]
fn changed_variant_install_and_reinitialization_preserve_incoming_and_sibling_dependencies() {
    for prefix in ["Local", "Atomic"] {
        let weak_name = format!("{prefix}Weak[i64]");
        let declaration = format!(
            "enum Choice {{ Left {weak_name}, Right {weak_name} }} record Box {{ choice Choice, tail Text }}"
        );
        let source = source(&declaration, &["Box", "Choice", &weak_name]);
        for reinitialize in [false, true] {
            let parent = value(0, ty(&source, 0));
            let scalar = value(1, Type::I64);
            let weak = value(2, ty(&source, 2));
            let incoming = value(3, ty(&source, 1));
            let hole = value(4, parent.ty);
            let old = value(5, incoming.ty);
            let installed = value(6, parent.ty);
            let output = value(7, parent.ty);
            let mut body = vec![instruction(InstructionKind::VariantConstruct {
                output: incoming,
                payload: weak,
                variant: 1,
            })];
            if reinitialize {
                body.extend([
                    instruction(InstructionKind::OwnerFieldTake {
                        parent_in: parent,
                        parent_out: hole,
                        output: old,
                        path: vec![0],
                    }),
                    dropped(old),
                    instruction(InstructionKind::OwnerFieldInit {
                        parent_in: hole,
                        parent_out: installed,
                        incoming,
                        path: vec![0],
                    }),
                ]);
            } else {
                body.push(instruction(InstructionKind::OwnerFieldReplace {
                    parent_in: parent,
                    parent_out: installed,
                    incoming,
                    path: vec![0],
                }));
            }
            body.push(moved(installed, output));
            let p = program(
                &source,
                vec![parent, scalar, weak],
                vec![
                    ParameterMode::Take,
                    ParameterMode::Copy,
                    ParameterMode::Take,
                ],
                vec![parent.ty],
                body,
                vec![output],
            );
            let proof = verify(&source, p).unwrap();
            assert_owned_results(&proof, "f", &[(0, parent.ty, &[0, 2])]);
        }
    }
}

#[test]
fn source_call_owned_results_and_mutable_poststates_conservatively_include_actual_readonly_inputs()
{
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[i64]");
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&strong_name, &weak_name]);
        let scalar = value(0, Type::I64);
        let mutable = value(1, ty(&source, 1));
        let readonly = value(2, ty(&source, 0));
        let other = value(3, mutable.ty);
        let retained = value(4, readonly.ty);
        let retained_out = value(5, retained.ty);
        let mutable_out = value(6, mutable.ty);
        let mut p = program(
            &source,
            vec![scalar, mutable, readonly, other],
            vec![
                ParameterMode::Copy,
                ParameterMode::Take,
                ParameterMode::In,
                ParameterMode::In,
            ],
            vec![retained.ty, mutable.ty],
            vec![
                instruction(InstructionKind::Call {
                    callee: "retain_and_maybe_replace".into(),
                    arguments: vec![scalar, mutable, readonly, other],
                    outputs: vec![retained],
                }),
                moved(retained, retained_out),
                moved(mutable, mutable_out),
            ],
            vec![retained_out, mutable_out],
        );
        let callee = program(
            &source,
            vec![scalar, mutable, readonly, other],
            vec![
                ParameterMode::Copy,
                ParameterMode::InOut,
                ParameterMode::In,
                ParameterMode::In,
            ],
            vec![retained.ty],
            vec![
                instruction(InstructionKind::SharedRetain {
                    input: readonly,
                    output: retained,
                }),
                moved(retained, retained_out),
            ],
            vec![retained_out],
        )
        .functions
        .remove(0);
        add_function(&mut p, callee, "retain_and_maybe_replace");
        let proof = verify(&source, p).unwrap();
        // Inspection exposes the actual body dependency in the callee, but its
        // shape-wide call contract does not claim that precise correlation.
        assert_owned_results(
            &proof,
            "retain_and_maybe_replace",
            &[(0, retained.ty, &[2])],
        );
        assert_owned_results(
            &proof,
            "f",
            &[(0, retained.ty, &[1, 2, 3]), (1, mutable.ty, &[1, 2, 3])],
        );
    }
}

#[test]
fn no_argument_source_calls_produce_independent_owned_results() {
    for prefix in ["Local", "Atomic"] {
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&weak_name]);
        let unrelated = value(0, ty(&source, 0));
        let fresh = value(1, unrelated.ty);
        let output = value(2, fresh.ty);
        let mut p = program(
            &source,
            vec![unrelated],
            vec![ParameterMode::In],
            vec![fresh.ty],
            vec![
                instruction(InstructionKind::Call {
                    callee: "fresh".into(),
                    arguments: vec![],
                    outputs: vec![fresh],
                }),
                moved(fresh, output),
            ],
            vec![output],
        );
        let callee = program(
            &source,
            vec![],
            vec![],
            vec![fresh.ty],
            vec![
                instruction(InstructionKind::WeakEmpty { output: fresh }),
                moved(fresh, output),
            ],
            vec![output],
        )
        .functions
        .remove(0);
        add_function(&mut p, callee, "fresh");
        let proof = verify(&source, p).unwrap();
        assert_owned_results(&proof, "f", &[(0, fresh.ty, &[])]);
        assert_owned_results(&proof, "fresh", &[(0, fresh.ty, &[])]);
    }
}

#[test]
fn source_cfg_edge_permutations_preserve_original_owned_input_ordinals() {
    for prefix in ["Local", "Atomic"] {
        let weak_name = format!("{prefix}Weak[i64]");
        let source = source("", &[&weak_name]);
        let first = value(0, ty(&source, 0));
        let scalar = value(1, Type::I64);
        let second = value(2, first.ty);
        let condition = value(3, Type::Bool);
        let left_first = value(4, first.ty);
        let left_second = value(5, second.ty);
        let right_first = value(6, first.ty);
        let right_second = value(7, second.ty);
        let joined_first = value(8, first.ty);
        let joined_second = value(9, second.ty);
        let first_out = value(10, first.ty);
        let second_out = value(11, second.ty);
        let mut p = program(
            &source,
            vec![first, scalar, second, condition],
            vec![
                ParameterMode::Take,
                ParameterMode::Copy,
                ParameterMode::Take,
                ParameterMode::Copy,
            ],
            vec![first.ty, second.ty],
            vec![],
            vec![],
        );
        p.functions[0].blocks = vec![
            block(
                0,
                vec![first, scalar, second, condition],
                vec![],
                Terminator::Branch {
                    condition,
                    then_edge: Edge {
                        target: BlockId(1),
                        arguments: vec![],
                    },
                    else_edge: Edge {
                        target: BlockId(2),
                        arguments: vec![],
                    },
                },
            ),
            block(
                1,
                vec![],
                vec![moved(first, left_first), moved(second, left_second)],
                Terminator::Jump(Edge {
                    target: BlockId(3),
                    arguments: vec![left_first, left_second],
                }),
            ),
            block(
                2,
                vec![],
                vec![moved(first, right_first), moved(second, right_second)],
                Terminator::Jump(Edge {
                    target: BlockId(3),
                    arguments: vec![right_second, right_first],
                }),
            ),
            block(
                3,
                vec![joined_first, joined_second],
                vec![
                    moved(joined_first, first_out),
                    moved(joined_second, second_out),
                ],
                Terminator::Return(vec![first_out, second_out]),
            ),
        ];
        let proof = verify(&source, p).unwrap();
        let mut permutations = std::collections::BTreeSet::new();
        for exit in proof.ownership("f").unwrap().exit_summaries() {
            let mut facts: Vec<_> = exit
                .source_owned_results
                .iter()
                .map(|result| {
                    (
                        result.result_ordinal(),
                        result.input_dependencies().to_vec(),
                    )
                })
                .collect();
            facts.sort();
            permutations.insert(facts);
        }
        assert_eq!(
            permutations,
            [
                vec![(0, vec![0]), (1, vec![2])],
                vec![(0, vec![2]), (1, vec![0])],
            ]
            .into(),
        );
    }
}

#[test]
fn source_loop_owned_results_keep_original_input_dependencies_after_mutable_calls() {
    let source = source("", &["AtomicWeak[i64]"]);
    let condition = value(0, Type::Bool);
    let handle = value(1, ty(&source, 0));
    let output = value(2, handle.ty);
    let mut p = program(
        &source,
        vec![condition, handle],
        vec![ParameterMode::Copy, ParameterMode::Take],
        vec![handle.ty],
        vec![],
        vec![],
    );
    p.functions[0].blocks = vec![
        block(
            0,
            vec![condition, handle],
            vec![],
            Terminator::Branch {
                condition,
                then_edge: Edge {
                    target: BlockId(1),
                    arguments: vec![],
                },
                else_edge: Edge {
                    target: BlockId(2),
                    arguments: vec![],
                },
            },
        ),
        block(
            1,
            vec![],
            vec![instruction(InstructionKind::Call {
                callee: "inspect".into(),
                arguments: vec![handle],
                outputs: vec![],
            })],
            Terminator::Jump(Edge {
                target: BlockId(0),
                arguments: vec![condition, handle],
            }),
        ),
        block(
            2,
            vec![],
            vec![moved(handle, output)],
            Terminator::Return(vec![output]),
        ),
    ];
    let callee = program(
        &source,
        vec![handle],
        vec![ParameterMode::InOut],
        vec![],
        vec![],
        vec![],
    )
    .functions
    .remove(0);
    add_function(&mut p, callee, "inspect");
    assert_owned_results(&verify(&source, p).unwrap(), "f", &[(0, handle.ty, &[1])]);
}

#[test]
fn mixed_owned_and_borrowed_source_results_require_both_exit_transactions() {
    for (prefix, family) in [
        ("Local", SharedHandleFamily::LocalStrong),
        ("Atomic", SharedHandleFamily::AtomicStrong),
    ] {
        let strong_name = format!("{prefix}Shared[Text]");
        let source = source("", &[&strong_name, "Text"]);
        for mode in [ParameterMode::In, ParameterMode::InOut] {
            let scalar = value(0, Type::I64);
            let owner = value(1, ty(&source, 0));
            let other = value(2, owner.ty);
            let retained = value(3, owner.ty);
            let payload = value(4, ty(&source, 1));
            let output = value(5, owner.ty);
            let shared = value(6, owner.ty);
            let mut p = program(
                &source,
                vec![scalar, owner, other],
                vec![ParameterMode::Copy, mode, mode],
                vec![scalar.ty, payload.ty, owner.ty],
                vec![
                    instruction(InstructionKind::ViewBorrow {
                        input: owner,
                        output: shared,
                        path: vec![],
                        mode: ParameterMode::In,
                    }),
                    instruction(InstructionKind::SharedRetain {
                        input: shared,
                        output: retained,
                    }),
                    end_view(shared),
                    payload_borrow(owner, payload),
                    moved(retained, output),
                ],
                vec![scalar, payload, output],
            );
            let path = vec![LoanPathStep::SharedPayload { family }];
            p.functions[0].result_loans[1] = Some(ResultLoan {
                input: 1,
                path: path.clone(),
                mode: ParameterMode::In,
            });
            let mut invalid = p.clone();
            invalid.functions[0].result_loans[1].as_mut().unwrap().input = 2;
            assert!(verify(&source, invalid).is_err());
            let proof = verify(&source, p).unwrap();
            assert_owned_results(&proof, "f", &[(2, owner.ty, &[1])]);
            assert_source_relation(&proof, "f", 1, &path, khan::ownership::LoanKind::Shared, 0);
            for exit in proof.ownership("f").unwrap().exit_summaries() {
                assert!(exit.returned_borrows.is_empty());
            }
        }
    }
}

#[test]
fn cloned_owned_source_exit_never_authorizes_raw_or_executable_verification_even_unreachable() {
    use khan::ownership as o;

    let source = source("", &["AtomicWeak[i64]"]);
    let fresh = value(0, ty(&source, 0));
    let output = value(1, fresh.ty);
    let p = program(
        &source,
        vec![],
        vec![],
        vec![fresh.ty],
        vec![
            instruction(InstructionKind::WeakEmpty { output: fresh }),
            moved(fresh, output),
        ],
        vec![output],
    );
    assert!(kir::verify(p.clone(), &Default::default()).is_err());
    let proof = verify(&source, p).unwrap();
    assert_owned_results(&proof, "f", &[(0, fresh.ty, &[])]);
    let raw = proof.ownership("f").unwrap().program().clone();
    let exit = raw
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .find(|op| matches!(op, o::Op::ReturnSourceOwnedResults { .. }))
        .unwrap()
        .clone();
    assert!(o::verify(&raw, &Default::default()).is_err());
    assert!(o::verify_with_inputs(&raw, &[], &Default::default()).is_err());
    assert!(o::verify_with_typed_inputs(&raw, &[], &Default::default()).is_err());
    let unreachable = o::OwnershipProgram {
        entry: o::BlockId(0),
        blocks: vec![
            o::BasicBlock {
                id: o::BlockId(0),
                operations: vec![],
                terminator: o::Terminator::Return,
            },
            o::BasicBlock {
                id: o::BlockId(1),
                operations: vec![exit],
                terminator: o::Terminator::Return,
            },
        ],
    };
    assert!(o::verify(&unreachable, &Default::default()).is_err());
    assert!(o::verify_with_inputs(&unreachable, &[], &Default::default()).is_err());
    assert!(o::verify_with_typed_inputs(&unreachable, &[], &Default::default()).is_err());
}

#[test]
fn retained_field_views_depend_on_the_owner_not_the_lexical_projection_region() {
    for prefix in ["Local", "Atomic"] {
        for weak in [false, true] {
            let handle_name = format!("{prefix}{}[i64]", if weak { "Weak" } else { "Shared" });
            let declaration = format!("record Box {{ handle {handle_name} }}");
            let source = source(&declaration, &["Box", &handle_name]);
            for scoped in [false, true] {
                let owner = value(0, ty(&source, 0));
                let view = value(1, ty(&source, 1));
                let retained = value(2, view.ty);
                let output = value(3, retained.ty);
                let mut p = program(
                    &source,
                    vec![owner],
                    vec![ParameterMode::Take],
                    vec![output.ty],
                    vec![
                        instruction(if scoped {
                            InstructionKind::FieldProjectBegin {
                                record: owner,
                                output: view,
                                field: 0,
                                mode: ParameterMode::In,
                                region: 7,
                            }
                        } else {
                            InstructionKind::ViewBorrow {
                                input: owner,
                                output: view,
                                path: vec![0],
                                mode: ParameterMode::In,
                            }
                        }),
                        instruction(InstructionKind::Call {
                            callee: "retain".into(),
                            arguments: vec![view],
                            outputs: vec![retained],
                        }),
                        if scoped {
                            instruction(InstructionKind::FieldProjectEnd {
                                projection: view,
                                region: 7,
                            })
                        } else {
                            end_view(view)
                        },
                        dropped(owner),
                        moved(retained, output),
                    ],
                    vec![output],
                );
                let input = value(0, view.ty);
                let retained = value(1, input.ty);
                let output = value(2, input.ty);
                let callee = program(
                    &source,
                    vec![input],
                    vec![ParameterMode::In],
                    vec![output.ty],
                    vec![
                        instruction(if weak {
                            InstructionKind::WeakRetain {
                                input,
                                output: retained,
                            }
                        } else {
                            InstructionKind::SharedRetain {
                                input,
                                output: retained,
                            }
                        }),
                        moved(retained, output),
                    ],
                    vec![output],
                )
                .functions
                .remove(0);
                add_function(&mut p, callee, "retain");
                assert_owned_results(&verify(&source, p).unwrap(), "f", &[(0, output.ty, &[0])]);
            }
        }
    }
}

#[test]
fn source_fresh_primitive_buffer_results_also_use_the_owned_exit_inventory() {
    let source = source("", &["i64"]);
    let length = value(0, Type::I64);
    let buffer = value(1, Type::BufferI64);
    let output = value(2, buffer.ty);
    let p = program(
        &source,
        vec![length],
        vec![ParameterMode::Copy],
        vec![length.ty, buffer.ty],
        vec![
            instruction(InstructionKind::BufferNew {
                output: buffer,
                length,
            }),
            instruction(InstructionKind::BufferMove {
                input: buffer,
                output,
            }),
        ],
        vec![length, output],
    );
    assert_owned_results(&verify(&source, p).unwrap(), "f", &[(1, buffer.ty, &[])]);
}

#[test]
fn source_consuming_octet_conversions_preserve_original_input_lifetime_dependencies() {
    use khan::octets::Operation;

    let source = source("", &["Text", "Bytes"]);
    for (operation, input_root, output_root) in
        [(Operation::Encode, 0, 1), (Operation::Decode, 1, 0)]
    {
        for copy_gap in [false, true] {
            let scalar = value(0, Type::I64);
            let input = value(1, ty(&source, input_root));
            let consumed = value(2, input.ty);
            let converted = value(3, ty(&source, output_root));
            let output = value(4, converted.ty);
            let mut parameters = vec![];
            let mut modes = vec![];
            let mut outputs = vec![];
            let mut returned = vec![];
            if copy_gap {
                parameters.push(scalar);
                modes.push(ParameterMode::Copy);
                outputs.push(scalar.ty);
                returned.push(scalar);
            }
            parameters.push(input);
            modes.push(ParameterMode::Take);
            outputs.push(output.ty);
            returned.push(output);
            let p = program(
                &source,
                parameters,
                modes,
                outputs,
                vec![
                    moved(input, consumed),
                    instruction(InstructionKind::OctetOperation {
                        operation,
                        input: consumed,
                        indices: vec![],
                        output: Some(converted),
                    }),
                    moved(converted, output),
                ],
                returned,
            );
            let mut reused = p.clone();
            reused.functions[0].blocks[0]
                .instructions
                .insert(2, dropped(consumed));
            assert!(verify(&source, reused).is_err());
            let proof = verify(&source, p).unwrap();
            let ordinal = usize::from(copy_gap);
            assert_owned_results(&proof, "f", &[(ordinal, output.ty, &[ordinal])]);
            let certificate = proof.ownership("f").unwrap();
            assert_eq!(
                certificate.source_inputs()[0].shape().alternatives()[0].ground_type(),
                input.ty.data().unwrap()
            );
            assert!(khan::ownership::verify(certificate.program(), &Default::default()).is_err());
        }
    }
}

#[test]
fn owned_source_take_call_results_follow_actual_arguments_across_copy_input_gaps() {
    let source = source(
        "record Empty { marker i64 } enum Choice { Empty Empty, Full Text }",
        &[
            "LocalShared[i64]",
            "LocalWeak[i64]",
            "AtomicShared[i64]",
            "AtomicWeak[i64]",
            "Choice",
        ],
    );
    for root in 0..5 {
        let mut p = modular_identity(&source, root);
        let scalar = value(100, Type::I64);
        p.functions[0].inputs.insert(0, scalar.ty);
        p.functions[0].input_modes.insert(0, ParameterMode::Copy);
        p.functions[0].blocks[0].parameters.insert(0, scalar);
        let proof = verify(&source, p).unwrap();
        assert_owned_results(&proof, "f", &[(0, ty(&source, root).into(), &[1])]);
        assert_owned_results(&proof, "identity", &[(0, ty(&source, root).into(), &[0])]);
    }
}

#[test]
fn shared_new_packed_record_results_union_every_consumed_payload_input() {
    for prefix in ["Local", "Atomic"] {
        let strong_name = format!("{prefix}Shared[Payload]");
        let source = source(
            "record Payload { text Text, bytes Bytes }",
            &["Payload", &strong_name, "Text", "Bytes"],
        );
        let text = value(0, ty(&source, 2));
        let scalar = value(1, Type::I64);
        let bytes = value(2, ty(&source, 3));
        let payload = value(3, ty(&source, 0));
        let strong = value(4, ty(&source, 1));
        let output = value(5, strong.ty);
        let p = program(
            &source,
            vec![text, scalar, bytes],
            vec![
                ParameterMode::Take,
                ParameterMode::Copy,
                ParameterMode::Take,
            ],
            vec![strong.ty],
            vec![
                instruction(InstructionKind::OwnerRecordConstruct {
                    output: payload,
                    fields: vec![text, bytes],
                }),
                instruction(InstructionKind::SharedNew {
                    input: payload,
                    output: strong,
                }),
                moved(strong, output),
            ],
            vec![output],
        );
        assert_owned_results(
            &verify(&source, p).unwrap(),
            "f",
            &[(0, strong.ty, &[0, 2])],
        );
    }
}
