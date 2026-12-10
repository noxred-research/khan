use khan::ast::Type;
use khan::type_context::*;

fn record(raw: &mut RawTypeTable, name: &str, children: &[usize]) -> usize {
    let index = raw.types.len();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [83; 32],
            declaration: name.into(),
            arguments: vec![],
        },
        fields: children
            .iter()
            .enumerate()
            .map(|(i, ty)| Field {
                name: format!("f{i}"),
                ty: *ty,
            })
            .collect(),
    });
    index
}
fn fixture() -> OwnershipShape {
    let mut raw = RawTypeTable::legacy();
    let empty = record(&mut raw, "Empty", &[]);
    let pair = record(&mut raw, "Pair", &[0, 2]);
    let root = record(&mut raw, "Root", &[pair, empty, 5]);
    TypeContext::validate(&raw, &TypeContextLimits::default())
        .unwrap()
        .ownership_shape(Type::Defined(root), Default::default())
        .unwrap()
}
fn budget() -> PathBudget {
    PathBudget::new(PathLimits::default()).unwrap()
}

#[test]
fn fieldwise_restore_matches_uniform_initialization() {
    let shape = fixture();
    let mut b = budget();
    let full = InitializedPaths::new(shape.clone(), true, &mut b).unwrap();
    let mut filled = InitializedPaths::new(shape.clone(), false, &mut b).unwrap();
    for indices in [vec![0, 0], vec![0, 1], vec![1], vec![2]] {
        let path = shape.record_path(&indices, &mut b).unwrap();
        filled = filled.with_path(&path, true, &mut b).unwrap();
    }
    let root = shape.record_path(&[], &mut b).unwrap();
    assert!(filled.is_initialized(&root, &mut b).unwrap());
    // Baseline exposes the current representation-versus-meaning limitation.
    assert_ne!(filled, full);
    assert!(filled.semantic_equal(&full, &mut b).unwrap());
}

// This hand-authored oracle describes four logical values. It deliberately
// does not use ownership leaf enumeration (which omits Copy/empty values).
const LEAVES: [&[usize]; 4] = [&[0, 0], &[0, 1], &[1], &[2]];
fn assigned(shape: &OwnershipShape, bits: u8, default: bool) -> InitializedPaths {
    let mut b = budget();
    let mut state = InitializedPaths::new(shape.clone(), default, &mut b).unwrap();
    for (i, indices) in LEAVES.iter().enumerate() {
        let path = shape.record_path(indices, &mut b).unwrap();
        state = state
            .with_path(&path, bits & (1 << i) != 0, &mut b)
            .unwrap();
    }
    state
}
#[test]
fn independent_boolean_oracle_checks_both_histories_and_all_pairs() {
    let shape = fixture();
    let root = shape.record_path(&[], &mut budget()).unwrap();
    let pair = shape.record_path(&[0], &mut budget()).unwrap();
    let states: Vec<_> = (0..16)
        .flat_map(|bits| [false, true].map(|default| (bits, assigned(&shape, bits, default))))
        .collect();
    for (a_bits, a) in &states {
        assert_eq!(
            a.is_initialized(&root, &mut budget()).unwrap(),
            *a_bits == 15
        );
        assert_eq!(a.is_empty(&root, &mut budget()).unwrap(), *a_bits == 0);
        assert_eq!(
            a.is_initialized(&pair, &mut budget()).unwrap(),
            *a_bits & 3 == 3
        );
        assert_eq!(a.is_empty(&pair, &mut budget()).unwrap(), *a_bits & 3 == 0);
        for (b_bits, b) in &states {
            assert_eq!(
                a.semantic_equal(b, &mut budget()).unwrap(),
                a_bits == b_bits,
                "logical assignments {a_bits}/{b_bits}"
            );
        }
    }
}
#[test]
fn nested_override_is_partial_not_empty_and_subtree_restores_siblings() {
    let shape = fixture();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let pair = shape.record_path(&[0], &mut b).unwrap();
    let right = shape.record_path(&[0, 1], &mut b).unwrap();
    let empty = shape.record_path(&[1], &mut b).unwrap();
    let full = InitializedPaths::new(shape.clone(), true, &mut b).unwrap();
    let partial = full
        .with_path(&pair, false, &mut b)
        .unwrap()
        .with_path(&right, true, &mut b)
        .unwrap();
    assert!(!partial.is_initialized(&pair, &mut b).unwrap());
    assert!(!partial.is_empty(&pair, &mut b).unwrap());
    let snapshot = partial.subtree(&pair, &mut b).unwrap();
    let child_root = pair.target().record_path(&[], &mut b).unwrap();
    let child_left = pair.target().record_path(&[0], &mut b).unwrap();
    let child_right = pair.target().record_path(&[1], &mut b).unwrap();
    assert!(!snapshot.is_initialized(&child_root, &mut b).unwrap());
    assert!(snapshot.is_empty(&child_left, &mut b).unwrap());
    assert!(snapshot.is_initialized(&child_right, &mut b).unwrap());
    let cleared = partial.with_path(&pair, false, &mut b).unwrap();
    assert!(cleared.is_empty(&pair, &mut b).unwrap());
    let restored = cleared.with_subtree(&pair, &snapshot, &mut b).unwrap();
    assert!(restored.semantic_equal(&partial, &mut b).unwrap());
    assert!(restored.is_initialized(&empty, &mut b).unwrap());
    assert!(!restored.is_empty(&root, &mut b).unwrap());
    let whole = restored.subtree(&root, &mut b).unwrap();
    assert_eq!(whole, restored);
    let replacement = restored.with_subtree(&root, &full, &mut b).unwrap();
    assert_eq!(replacement, full);
}
#[test]
fn subtree_installation_matches_independent_splice_oracle() {
    let shape = fixture();
    let pair = shape.record_path(&[0], &mut budget()).unwrap();
    for parent_bits in 0..16u8 {
        for child_bits in 0..4u8 {
            let parent = assigned(&shape, parent_bits, false);
            let mut child =
                InitializedPaths::new(pair.target().clone(), true, &mut budget()).unwrap();
            for i in 0..2 {
                let path = pair.target().record_path(&[i], &mut budget()).unwrap();
                child = child
                    .with_path(&path, child_bits & (1 << i) != 0, &mut budget())
                    .unwrap();
            }
            let joined = parent.with_subtree(&pair, &child, &mut budget()).unwrap();
            let expected = assigned(&shape, (parent_bits & 12) | child_bits, true);
            assert!(joined.semantic_equal(&expected, &mut budget()).unwrap());
            let detached = joined.subtree(&pair, &mut budget()).unwrap();
            assert!(detached.semantic_equal(&child, &mut budget()).unwrap());
        }
    }
}
#[test]
fn initialized_empty_record_and_its_hole_are_distinct() {
    let shape = fixture();
    let empty = shape.record_path(&[1], &mut budget()).unwrap();
    let full = InitializedPaths::new(shape, true, &mut budget()).unwrap();
    let hole = full.with_path(&empty, false, &mut budget()).unwrap();
    assert!(!full.semantic_equal(&hole, &mut budget()).unwrap());
    let detached = hole.subtree(&empty, &mut budget()).unwrap();
    let root = empty.target().record_path(&[], &mut budget()).unwrap();
    assert!(detached.is_empty(&root, &mut budget()).unwrap());
    assert!(!detached.is_initialized(&root, &mut budget()).unwrap());
    assert_eq!(
        hole.with_subtree(
            &empty,
            &full.subtree(&empty, &mut budget()).unwrap(),
            &mut budget()
        )
        .unwrap(),
        full
    );
}
#[test]
fn same_hash_foreign_context_and_wrong_nominal_target_reject() {
    let shape = fixture();
    let foreign = fixture();
    assert_eq!(shape.canonical_hash(), foreign.canonical_hash());
    let full = InitializedPaths::new(shape.clone(), true, &mut budget()).unwrap();
    let other = InitializedPaths::new(foreign.clone(), true, &mut budget()).unwrap();
    let path = shape.record_path(&[0], &mut budget()).unwrap();
    let wrong_root = foreign.record_path(&[0], &mut budget()).unwrap();
    assert!(matches!(
        full.semantic_equal(&other, &mut budget()),
        Err(TypeContextError::ForeignTypeId)
    ));
    assert!(matches!(
        full.subtree(&wrong_root, &mut budget()),
        Err(TypeContextError::ForeignTypeId)
    ));
    assert!(matches!(
        full.is_empty(&wrong_root, &mut budget()),
        Err(TypeContextError::ForeignTypeId)
    ));
    assert!(matches!(
        full.with_subtree(
            &path,
            &other.subtree(&wrong_root, &mut budget()).unwrap(),
            &mut budget()
        ),
        Err(TypeContextError::ForeignTypeId)
    ));
    assert!(matches!(
        full.with_subtree(&path, &full, &mut budget()),
        Err(TypeContextError::ForeignTypeId)
    ));
    let primitive = shape.record_path(&[0, 0], &mut budget()).unwrap();
    assert!(primitive.target().record_path(&[0], &mut budget()).is_err());
}
#[test]
fn cumulative_work_and_staging_failures_preserve_both_inputs() {
    let shape = fixture();
    let pair = shape.record_path(&[0], &mut budget()).unwrap();
    let outside = shape.record_path(&[1], &mut budget()).unwrap();
    let a = assigned(&shape, 13, false);
    let child = a.subtree(&pair, &mut budget()).unwrap();
    let original_a = a.clone();
    let original_child = child.clone();
    let mut measured = budget();
    a.semantic_equal(&a, &mut measured).unwrap();
    let mut cumulative = PathBudget::new(PathLimits {
        max_work: measured.work_used() * 2 - 1,
        ..Default::default()
    })
    .unwrap();
    assert!(a.semantic_equal(&a, &mut cumulative).unwrap());
    assert!(a.semantic_equal(&a, &mut cumulative).is_err());
    for limits in [
        PathLimits {
            max_work: 1,
            ..Default::default()
        },
        PathLimits {
            max_metadata_bytes: 1,
            ..Default::default()
        },
        PathLimits {
            max_exceptions: 0,
            ..Default::default()
        },
    ] {
        assert!(
            a.semantic_equal(&a, &mut PathBudget::new(limits).unwrap())
                .is_err()
        );
        assert!(
            a.is_empty(&pair, &mut PathBudget::new(limits).unwrap())
                .is_err()
        );
        assert!(
            a.subtree(&pair, &mut PathBudget::new(limits).unwrap())
                .is_err()
        );
        assert!(
            a.with_subtree(&pair, &child, &mut PathBudget::new(limits).unwrap())
                .is_err()
        );
    }
    let mut coexist = PathBudget::new(PathLimits {
        max_metadata_bytes: a.metadata_bytes() + child.metadata_bytes(),
        ..Default::default()
    })
    .unwrap();
    assert!(a.with_subtree(&pair, &child, &mut coexist).is_err());
    let full = InitializedPaths::new(shape, true, &mut budget()).unwrap();
    let retained = full.with_path(&outside, false, &mut budget()).unwrap();
    let empty_copy = InitializedPaths::new(pair.target().clone(), false, &mut budget()).unwrap();
    let limited = PathBudget::new(PathLimits {
        max_exceptions: 2,
        ..Default::default()
    })
    .unwrap();
    // Both a parent sibling hole and two incoming child overrides coexist.
    let incoming = empty_copy
        .with_path(
            &pair.target().record_path(&[0], &mut budget()).unwrap(),
            true,
            &mut budget(),
        )
        .unwrap()
        .with_path(
            &pair.target().record_path(&[1], &mut budget()).unwrap(),
            true,
            &mut budget(),
        )
        .unwrap();
    assert!(
        retained
            .with_subtree(&pair, &incoming, &mut limited.clone())
            .is_err()
    );
    assert_eq!(a, original_a);
    assert_eq!(child, original_child);
}
#[test]
fn depth_255_binary_copy_dag_uses_only_sparse_exception_ranges() {
    let mut raw = RawTypeTable::legacy();
    let mut child = 0;
    for depth in 0..255 {
        child = record(&mut raw, &format!("Depth{depth}"), &[child, child]);
    }
    let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let shape = context
        .ownership_shape(Type::Defined(child), Default::default())
        .unwrap();
    let original_hash = shape.canonical_hash();
    let leaf = shape.record_path(&vec![1; 255], &mut budget()).unwrap();
    let subtree_path = shape.record_path(&vec![1; 128], &mut budget()).unwrap();
    let full = InitializedPaths::new(shape.clone(), true, &mut budget()).unwrap();
    let empty = InitializedPaths::new(shape.clone(), false, &mut budget()).unwrap();
    let hole = full.with_path(&leaf, false, &mut budget()).unwrap();
    let mut b = budget();
    assert!(!full.semantic_equal(&empty, &mut b).unwrap());
    assert!(!full.semantic_equal(&hole, &mut b).unwrap());
    let snapshot = hole.subtree(&subtree_path, &mut b).unwrap();
    assert_eq!(snapshot.metadata_entries(), 1);
    assert!(
        hole.with_subtree(&subtree_path, &snapshot, &mut b)
            .unwrap()
            .semantic_equal(&hole, &mut b)
            .unwrap()
    );
    assert!(b.work_used() < 20_000);
    assert!(b.metadata_peak() < 10_000);
    assert_eq!(shape.canonical_hash(), original_hash);
    assert!(shape.record_path(&vec![1; 256], &mut budget()).is_err());
    let mut extreme = PathBudget::new(PathLimits {
        max_work: usize::MAX,
        max_metadata_bytes: usize::MAX,
        max_exceptions: usize::MAX,
    })
    .unwrap();
    assert!(hole.semantic_equal(&hole, &mut extreme).unwrap());
}

#[test]
fn wide_restoration_requires_the_last_explicit_field() {
    let mut raw = RawTypeTable::legacy();
    let root_index = record(&mut raw, "Wide", &[0; 32]);
    let shape = TypeContext::validate(&raw, &TypeContextLimits::default())
        .unwrap()
        .ownership_shape(Type::Defined(root_index), Default::default())
        .unwrap();
    let full = InitializedPaths::new(shape.clone(), true, &mut budget()).unwrap();
    let mut restored = InitializedPaths::new(shape.clone(), false, &mut budget()).unwrap();
    for i in 0..31 {
        let path = shape.record_path(&[i], &mut budget()).unwrap();
        restored = restored.with_path(&path, true, &mut budget()).unwrap();
    }
    assert!(!restored.semantic_equal(&full, &mut budget()).unwrap());
    let last = shape.record_path(&[31], &mut budget()).unwrap();
    restored = restored.with_path(&last, true, &mut budget()).unwrap();
    assert_ne!(restored, full);
    assert!(restored.semantic_equal(&full, &mut budget()).unwrap());
}
