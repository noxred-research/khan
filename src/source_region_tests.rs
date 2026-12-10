use super::*;

struct Fixture {
    proof: crate::kir::VerifiedProgram,
    table: Rc<sr::Table>,
}
impl Fixture {
    fn new() -> Self {
        let checked = crate::compile_with_profile(
            "record Marker { marker i64 }
            enum Choice { Empty Marker, Full Text }
            record Pair { left LocalShared[i64], right LocalShared[i64] }
            fn retained(pad bool, in value LocalShared[i64])->LocalShared[i64] effects [trap] {
                value local.shared.retain[i64]
            }
            fn exchanged(flag bool, in left LocalShared[i64], in right LocalShared[i64])
                ->(LocalShared[i64],LocalShared[i64]) effects [trap] {
                flag if {
                    left local.shared.retain[i64] right local.shared.retain[i64]
                } else {
                    right local.shared.retain[i64] left local.shared.retain[i64]
                }
            }
            fn unchanged(inout value LocalShared[i64]) effects [] {}
            fn pair_unchanged(inout value Pair) effects [] {}
            fn choice_unchanged(inout value Choice) effects [] {}
            fn replace(inout value Pair, take incoming LocalShared[i64]) effects [] {
                value field.take Pair left drop incoming value field.init Pair left
            }
            fn identity(take choice Choice)->Choice effects [] {choice}
            fn pack_drop(in left LocalShared[i64], in right LocalShared[i64]) effects [trap] {
                left local.shared.retain[i64] right local.shared.retain[i64] record.new Pair drop
            }
            fn pack_trap(in left LocalShared[i64], in right LocalShared[i64]) effects [trap] {
                left local.shared.retain[i64] right local.shared.retain[i64] record.new Pair drop trap
            }
            fn independent(in value LocalShared[i64])->LocalWeak[i64] effects [allocation trap] {
                local.weak.empty[i64]
            }
            fn weak_unchanged(in value LocalWeak[i64]) effects [] {}
            fn payload_pair(in owner LocalShared[Choice])
                ->(i64,in owner.payload Choice,in owner.payload Choice) effects [] {
                7 owner local.shared.payload[Choice] owner local.shared.payload[Choice]
            }
            fn main() effects [] {}",
            &crate::Limits::default(),
            crate::check::LanguageProfile::SharedOwnershipExperiment0,
        ).unwrap();
        let proof = crate::kir::lower(&checked).unwrap();
        let table = proof.resource_ir().functions()["retained"]
            .certificate()
            .source_region_table()
            .unwrap()
            .clone();
        assert_eq!(table.phase, sr::Phase::Sealed);
        Self { proof, table }
    }
    fn ordinal(&self, name: &str) -> usize {
        self.proof
            .program()
            .functions
            .iter()
            .position(|function| function.name == name)
            .unwrap()
    }
    fn inputs(&self, name: &str) -> &[SourceAffineInput] {
        self.proof.resource_ir().functions()[name]
            .certificate()
            .source_inputs()
    }
    fn state(&self, regions: &[Region]) -> State {
        let mut state = State::new();
        state.source_authorized = true;
        state.symbolic_regions.enabled = true;
        state.symbolic_regions.safety = RegionSafetyLedger::new();
        state.symbolic_regions.table = Some(self.table.clone());
        for region in regions {
            apply(
                &mut state,
                Op::BeginRegion { region: *region },
                region.0 as u64,
            );
        }
        state
    }
    fn call(
        &self,
        name: &str,
        arguments: Vec<SourceAffineArgument>,
        results: Vec<(usize, Place, OwnershipAlternatives)>,
    ) -> Op {
        Op::SourceAffineCall {
            contract: SourceAffineCall::new_source(arguments, results, Vec::new())
                .bind_cursor(self.ordinal(name), &self.table),
        }
    }
}
fn location(node: u64) -> AllocationId {
    AllocationId::Source {
        node,
        event: 0,
        slot: 0,
    }
}
fn apply(state: &mut State, operation: Op, node: u64) {
    state
        .apply(&operation, location(node), &Default::default())
        .unwrap();
}
fn owner(state: &mut State, place: Place, region: Region, shape: &OwnershipShape, node: u64) {
    state
        .allocate_primitive(place, region, shape, location(node), &Default::default())
        .unwrap();
}

#[test]
fn checked_readonly_retain_substitutes_original_ordinal_and_scoped_root() {
    let fixture = Fixture::new();
    let input = &fixture.inputs("retained")[0];
    assert_eq!(input.ordinal, 1);
    let shape = &input.shape.alternatives()[0];
    let mut state = fixture.state(&[Region(1)]);
    owner(&mut state, Place(0), Region(1), shape, 10);
    apply(
        &mut state,
        fixture.call(
            "retained",
            vec![(
                1,
                Place(0),
                InputKind::Shared,
                input.shape.clone(),
                LoanId(10),
                Region(0),
            )],
            vec![(0, Place(1), input.shape.clone())],
        ),
        20,
    );
    assert_eq!(
        state.owner_region(state.live(Place(1)).unwrap()).unwrap(),
        Region(1)
    );
    assert!(state.loans.is_empty());
    let before = state.clone();
    let error = state
        .return_source_owned_results(
            &SourceOwnedResultExit::new(vec![(0, Place(1), input.shape.clone())]),
            location(21),
            &Default::default(),
        )
        .unwrap_err();
    assert_eq!(error.code, "O102");
    assert_eq!(state, before);
    apply(&mut state, Op::SharedDrop { place: Place(1) }, 22);
    apply(&mut state, Op::SharedDrop { place: Place(0) }, 23);
    apply(&mut state, Op::EndRegion { region: Region(1) }, 24);
}

#[test]
fn checked_joint_cases_preserve_exchanged_lifetimes_without_recombination() {
    let fixture = Fixture::new();
    let inputs = fixture.inputs("exchanged");
    let mut state = fixture.state(&[Region(1), Region(2)]);
    owner(
        &mut state,
        Place(0),
        Region(1),
        &inputs[0].shape.alternatives()[0],
        10,
    );
    owner(
        &mut state,
        Place(1),
        Region(2),
        &inputs[1].shape.alternatives()[0],
        11,
    );
    apply(
        &mut state,
        fixture.call(
            "exchanged",
            vec![
                (
                    1,
                    Place(0),
                    InputKind::Shared,
                    inputs[0].shape.clone(),
                    LoanId(10),
                    Region(0),
                ),
                (
                    2,
                    Place(1),
                    InputKind::Shared,
                    inputs[1].shape.clone(),
                    LoanId(11),
                    Region(0),
                ),
            ],
            vec![
                (0, Place(2), inputs[0].shape.clone()),
                (1, Place(3), inputs[1].shape.clone()),
            ],
        ),
        20,
    );
    let pairs: BTreeSet<_> = state
        .cases()
        .map(|case| {
            (
                case.owner_region(case.live(Place(2)).unwrap()).unwrap(),
                case.owner_region(case.live(Place(3)).unwrap()).unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        BTreeSet::from([(Region(1), Region(2)), (Region(2), Region(1))])
    );
}

#[test]
fn checked_inout_projection_keeps_enclosing_root_sibling_and_parent_control() {
    let fixture = Fixture::new();
    let pair = &fixture.inputs("pair_unchanged")[0].shape.alternatives()[0];
    let input = &fixture.inputs("unchanged")[0];
    let mut state = fixture.state(&[Region(1)]);
    owner(&mut state, Place(0), Region(1), pair, 10);
    let root = state.live(Place(0)).unwrap();
    let sibling = state.composites[&root]
        .leaves
        .iter()
        .find(|(path, _)| path == &[1])
        .unwrap()
        .1;
    let sibling_fact = state.allocations[&sibling].clone();
    apply(
        &mut state,
        Op::Project {
            from: Place(0),
            to: Place(1),
            field: 0,
            loan: LoanId(1),
            kind: LoanKind::Exclusive,
            region: Region(1),
        },
        11,
    );
    apply(
        &mut state,
        fixture.call(
            "unchanged",
            vec![(
                0,
                Place(1),
                InputKind::Exclusive,
                input.shape.clone(),
                LoanId(10),
                Region(1),
            )],
            Vec::new(),
        ),
        20,
    );
    assert_eq!(state.live(Place(0)).unwrap(), root);
    assert_eq!(state.owner_region(root).unwrap(), Region(1));
    assert_eq!(state.allocations[&sibling], sibling_fact);
    assert_eq!(state.views[&Place(1)].loan, LoanId(1));
    assert_eq!(state.loans[&LoanId(1)].region, Region(1));
    assert!(!state.loans.contains_key(&LoanId(10)));
    assert!(
        state.composites[&root]
            .leaves
            .iter()
            .all(|(_, leaf)| state.allocations[leaf].region == Region(1))
    );
}

#[test]
fn checked_zero_leaf_take_result_retains_root_without_inventing_leaf() {
    let fixture = Fixture::new();
    let input = &fixture.inputs("identity")[0];
    let selected = input
        .shape
        .alternatives()
        .iter()
        .find(|shape| shape.leaf_count() == 0)
        .unwrap();
    let mut state = fixture.state(&[Region(1)]);
    owner(&mut state, Place(0), Region(1), selected, 10);
    apply(
        &mut state,
        fixture.call(
            "identity",
            vec![(
                0,
                Place(0),
                InputKind::Owned,
                input.shape.clone(),
                LoanId(10),
                Region(0),
            )],
            vec![(0, Place(1), input.shape.clone())],
        ),
        20,
    );
    assert!(!state.owners.contains_key(&Place(0)));
    let root = state.live(Place(1)).unwrap();
    assert_eq!(state.owner_region(root).unwrap(), Region(1));
    assert!(state.allocations.is_empty());
    assert!(state.composites[&root].leaves.is_empty());
    assert_eq!(state.composites[&root].shape, *selected);
    let before = state.clone();
    assert_eq!(
        state
            .apply(
                &Op::EndRegion { region: Region(1) },
                location(21),
                &Default::default()
            )
            .unwrap_err()
            .code,
        "O102"
    );
    assert_eq!(state, before);
}

#[test]
fn checked_dropped_and_trapping_body_requirements_reject_unequal_actual_lifetimes_atomically() {
    let fixture = Fixture::new();
    for name in ["pack_drop", "pack_trap"] {
        let inputs = fixture.inputs(name);
        let mut state = fixture.state(&[Region(1), Region(2)]);
        owner(
            &mut state,
            Place(0),
            Region(1),
            &inputs[0].shape.alternatives()[0],
            10,
        );
        owner(
            &mut state,
            Place(1),
            Region(2),
            &inputs[1].shape.alternatives()[0],
            11,
        );
        let before = state.clone();
        let operation = fixture.call(
            name,
            vec![
                (
                    0,
                    Place(0),
                    InputKind::Shared,
                    inputs[0].shape.clone(),
                    LoanId(10),
                    Region(0),
                ),
                (
                    1,
                    Place(1),
                    InputKind::Shared,
                    inputs[1].shape.clone(),
                    LoanId(11),
                    Region(0),
                ),
            ],
            Vec::new(),
        );
        assert_eq!(
            state
                .apply(&operation, location(20), &Default::default())
                .unwrap_err()
                .code,
            "O102"
        );
        assert_eq!(state, before);
    }
}

#[test]
fn checked_call_arena_and_cursor_budget_fail_before_publication() {
    let fixture = Fixture::new();
    let foreign = Fixture::new();
    let input = &fixture.inputs("retained")[0];
    let mut state = fixture.state(&[Region(1)]);
    owner(
        &mut state,
        Place(0),
        Region(1),
        &input.shape.alternatives()[0],
        10,
    );
    let operation = fixture.call(
        "retained",
        vec![(
            1,
            Place(0),
            InputKind::Shared,
            input.shape.clone(),
            LoanId(10),
            Region(0),
        )],
        vec![(0, Place(1), input.shape.clone())],
    );
    let mut cursor = ResourceCursor {
        state,
        used_events: BTreeSet::new(),
        restored_slots: BTreeMap::new(),
        continuation_checkpoints: Vec::new(),
    };
    let before = cursor.state.clone();
    let event = SourceEvent {
        node: 100,
        event: 0,
    };
    assert_eq!(
        cursor
            .apply_source(
                &operation,
                event,
                &Default::default(),
                &mut CursorBudget::new(0, 0, 0)
            )
            .unwrap_err()
            .code,
        "O300"
    );
    assert_eq!(cursor.state, before);
    assert!(cursor.used_events.is_empty());
    let Op::SourceAffineCall { contract } = operation else {
        unreachable!()
    };
    let foreign_operation = Op::SourceAffineCall {
        contract: contract.bind_cursor(fixture.ordinal("retained"), &foreign.table),
    };
    assert_eq!(
        cursor
            .state
            .apply(&foreign_operation, location(20), &Default::default())
            .unwrap_err()
            .code,
        "O107"
    );
    assert_eq!(cursor.state, before);
}

#[test]
fn universal_input_lifetime_does_not_lengthen_invocation_control() {
    let limits = VerificationLimits::default();
    let mut budget = CursorBudget::new(1_000_000, 1_000_000, 64 * 1024 * 1024);
    let state = State::with_inputs(
        &[Input {
            place: Place(0),
            kind: InputKind::Shared,
            capabilities: Capabilities {
                transfer: false,
                share: false,
            },
        }],
        &limits,
    )
    .unwrap();
    let mut cursor = ResourceCursor::snapshot(&state, &mut budget).unwrap();
    cursor
        .seed_symbolic_lifetime(Place(0), Lifetime::Input(3), &mut budget)
        .unwrap();
    assert_eq!(
        cursor
            .symbolic_lifetime_maybe(Place(0), &mut budget)
            .unwrap(),
        Some(Lifetime::Input(3))
    );
    cursor
        .apply_source(
            &Op::BeginRegion { region: Region(1) },
            SourceEvent { node: 1, event: 0 },
            &limits,
            &mut budget,
        )
        .unwrap();
    cursor
        .apply_source(
            &Op::Borrow {
                place: Place(0),
                loan: LoanId(1),
                kind: LoanKind::Shared,
                region: Region(1),
            },
            SourceEvent { node: 2, event: 0 },
            &limits,
            &mut budget,
        )
        .unwrap();
    let returned = [(LoanId(1), Place(0), LoanKind::Shared)];
    cursor
        .validate_symbolic_returned_loans(&returned, Region(1), &mut budget)
        .unwrap();
    assert!(
        cursor
            .validate_symbolic_returned_loans(&returned, Region(0), &mut budget)
            .is_err()
    );
    assert!(
        cursor
            .symbolic_requirements(&mut budget)
            .unwrap()
            .is_empty()
    );
    assert!(cursor.symbolic_requirements_resolved(&mut budget).unwrap());
    let before = cursor.state.clone();
    assert!(
        cursor
            .seed_symbolic_lifetime(Place(0), Lifetime::FunctionRoot, &mut budget)
            .is_err()
    );
    assert_eq!(cursor.state, before);
}

#[test]
fn provisional_marker_equality_is_not_a_body_lifetime_proof() {
    let limits = VerificationLimits::default();
    let mut budget = CursorBudget::new(1_000_000, 1_000_000, 64 * 1024 * 1024);
    let state = State::with_inputs(
        &[Input {
            place: Place(0),
            kind: InputKind::Exclusive,
            capabilities: Capabilities {
                transfer: false,
                share: false,
            },
        }],
        &limits,
    )
    .unwrap();
    let mut cursor = ResourceCursor::snapshot(&state, &mut budget).unwrap();
    cursor
        .seed_symbolic_unresolved_lifetime(Place(0), &mut budget)
        .unwrap();
    assert_eq!(
        cursor
            .symbolic_lifetime_maybe(Place(0), &mut budget)
            .unwrap(),
        None
    );
    cursor
        .apply_source(
            &Op::BeginRegion { region: Region(1) },
            SourceEvent { node: 1, event: 0 },
            &limits,
            &mut budget,
        )
        .unwrap();
    cursor
        .apply_source(
            &Op::Borrow {
                place: Place(0),
                loan: LoanId(1),
                kind: LoanKind::Exclusive,
                region: Region(1),
            },
            SourceEvent { node: 2, event: 0 },
            &limits,
            &mut budget,
        )
        .unwrap();
    cursor
        .symbolic_call_inout_unresolved(
            (Place(0), Some(LoanId(1))),
            SourceEvent { node: 3, event: 0 },
            &limits,
            &mut budget,
        )
        .unwrap();
    assert!(!cursor.symbolic_requirements_resolved(&mut budget).unwrap());
}

#[test]
fn explicit_local_allocation_cannot_be_seeded_as_function_root() {
    let mut state = State::new();
    apply(&mut state, Op::BeginRegion { region: Region(1) }, 1);
    apply(
        &mut state,
        Op::Allocate {
            place: Place(0),
            region: Region(1),
            capabilities: Capabilities {
                transfer: false,
                share: false,
            },
        },
        2,
    );
    let mut budget = CursorBudget::new(1_000_000, 1_000_000, 64 * 1024 * 1024);
    let mut cursor = ResourceCursor::snapshot(&state, &mut budget).unwrap();
    let before = cursor.state.clone();
    assert!(
        cursor
            .seed_symbolic_lifetime(Place(0), Lifetime::FunctionRoot, &mut budget)
            .is_err()
    );
    assert!(
        cursor
            .symbolic_lifetime_maybe(Place(0), &mut budget)
            .is_err()
    );
    assert_eq!(cursor.state, before);
}

#[test]
fn independent_source_allocation_inside_view_scope_uses_function_root() {
    let fixture = Fixture::new();
    let input = &fixture.inputs("independent")[0];
    let output = &fixture.inputs("weak_unchanged")[0].shape;
    let mut state = fixture.state(&[Region(1)]);
    owner(
        &mut state,
        Place(0),
        Region(1),
        &input.shape.alternatives()[0],
        10,
    );
    apply(
        &mut state,
        Op::ViewBorrow {
            from: Place(0),
            to: Place(2),
            path: Vec::new(),
            loan: LoanId(1),
            kind: LoanKind::Shared,
            region: Region(1),
        },
        11,
    );
    apply(
        &mut state,
        fixture.call(
            "independent",
            vec![(
                0,
                Place(2),
                InputKind::Shared,
                input.shape.clone(),
                LoanId(10),
                Region(1),
            )],
            vec![(0, Place(1), output.clone())],
        ),
        20,
    );
    assert_eq!(
        state.owner_region(state.live(Place(1)).unwrap()).unwrap(),
        Region(0)
    );
    apply(
        &mut state,
        Op::EndView {
            place: Place(2),
            conditional: false,
        },
        23,
    );
    apply(&mut state, Op::SharedDrop { place: Place(0) }, 21);
    apply(&mut state, Op::EndRegion { region: Region(1) }, 22);
    assert!(state.owners.contains_key(&Place(1)));
}

#[test]
fn fresh_field_cannot_rebase_into_scoped_retained_inout_storage() {
    let fixture = Fixture::new();
    let inputs = fixture.inputs("replace");
    let mut state = fixture.state(&[Region(1)]);
    owner(
        &mut state,
        Place(0),
        Region(1),
        &inputs[0].shape.alternatives()[0],
        10,
    );
    owner(
        &mut state,
        Place(1),
        Region(0),
        &inputs[1].shape.alternatives()[0],
        11,
    );
    let operation = fixture.call(
        "replace",
        vec![
            (
                0,
                Place(0),
                InputKind::Exclusive,
                inputs[0].shape.clone(),
                LoanId(10),
                Region(0),
            ),
            (
                1,
                Place(1),
                InputKind::Owned,
                inputs[1].shape.clone(),
                LoanId(11),
                Region(0),
            ),
        ],
        Vec::new(),
    );
    let before = state.clone();
    assert_eq!(
        state
            .apply(&operation, location(20), &Default::default())
            .unwrap_err()
            .code,
        "O102"
    );
    assert_eq!(state, before);
    assert!(state.loans.is_empty());
}

#[test]
fn zero_leaf_inout_only_exit_preserves_selected_root_lifetime() {
    let fixture = Fixture::new();
    let input = &fixture.inputs("choice_unchanged")[0];
    let selected = input
        .shape
        .alternatives()
        .iter()
        .find(|shape| shape.leaf_count() == 0)
        .unwrap();
    let mut state = fixture.state(&[Region(1)]);
    owner(&mut state, Place(0), Region(1), selected, 10);
    let root = state.live(Place(0)).unwrap();
    apply(
        &mut state,
        fixture.call(
            "choice_unchanged",
            vec![(
                0,
                Place(0),
                InputKind::Exclusive,
                input.shape.clone(),
                LoanId(10),
                Region(0),
            )],
            Vec::new(),
        ),
        20,
    );
    assert_eq!(state.cases().count(), 1);
    assert_eq!(state.live(Place(0)).unwrap(), root);
    assert_eq!(state.owner_region(root).unwrap(), Region(1));
    assert_eq!(state.composites[&root].shape, *selected);
    assert!(state.allocations.is_empty());
}

#[test]
fn checked_borrowed_joint_payloads_preserve_selection_pin_and_original_ordinals() {
    let fixture = Fixture::new();
    let input = &fixture.inputs("payload_pair")[0];
    let certificate = fixture.proof.resource_ir().functions()["payload_pair"].certificate();
    let exit = certificate
        .program()
        .blocks
        .iter()
        .flat_map(|block| &block.operations)
        .find_map(|operation| match operation {
            Op::ReturnSourceBorrowedResults { contract } => Some(contract),
            _ => None,
        })
        .unwrap();
    assert_eq!(exit.result_ordinals(), &[1, 2]);
    let results = exit
        .results()
        .iter()
        .enumerate()
        .map(|(index, (_, ordinal, _, projection, kind))| {
            (
                *ordinal,
                Place(u32::try_from(index + 1).unwrap()),
                projection.clone(),
                LoanId(u32::try_from(index + 20).unwrap()),
                *kind,
                Region(1),
            )
        })
        .collect();
    let operation = Op::SourceAffineCall {
        contract: SourceAffineCall::new_source(
            vec![(
                0,
                Place(0),
                InputKind::Shared,
                input.shape.clone(),
                LoanId(10),
                Region(0),
            )],
            Vec::new(),
            results,
        )
        .with_source_result_ordinals(exit.result_ordinals().to_vec())
        .bind_cursor(fixture.ordinal("payload_pair"), &fixture.table),
    };
    let mut state = fixture.state(&[Region(1)]);
    owner(
        &mut state,
        Place(0),
        Region(1),
        &input.shape.alternatives()[0],
        10,
    );
    let root = state.live(Place(0)).unwrap();
    apply(&mut state, operation, 20);
    assert_eq!(state.cases().count(), 2);
    let mut tags = BTreeSet::new();
    for case in state.cases() {
        let left = &case.views[&Place(1)];
        let right = &case.views[&Place(2)];
        assert_eq!(left.root, root);
        assert_eq!(right.root, root);
        assert_eq!(left.shape, right.shape);
        assert_eq!(left.payload, right.payload);
        assert_eq!(case.loans[&left.loan].region, Region(1));
        assert_eq!(case.loans[&right.loan].region, Region(1));
        assert_eq!(case.allocations.len(), 1);
        tags.insert(left.shape.active_variant().unwrap());
    }
    assert_eq!(tags, BTreeSet::from([0, 1]));
}
