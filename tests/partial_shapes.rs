use khan::ast::Type;
use khan::type_context::*;

fn record(raw: &mut RawTypeTable, name: &str, children: &[usize]) -> usize {
    let index = raw.types.len();
    raw.types.push(TypeDefinition::Record {
        identity: NominalIdentity {
            source_digest: [71; 32],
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
    let pair = record(&mut raw, "CopyPair", &[0, 2]);
    let root = record(&mut raw, "Root", &[pair, 5, empty]);
    TypeContext::validate(&raw, &TypeContextLimits::default())
        .unwrap()
        .ownership_shape(Type::Defined(root), Default::default())
        .unwrap()
}

fn budget() -> PathBudget {
    PathBudget::new(PathLimits::default()).unwrap()
}

#[test]
fn copy_holes_and_empty_subrecords_are_real_initialization_facts() {
    let shape = fixture();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let marker = shape.record_path(&[0, 0], &mut b).unwrap();
    let sibling = shape.record_path(&[0, 1], &mut b).unwrap();
    let empty = shape.record_path(&[2], &mut b).unwrap();
    let full = InitializedPaths::new(shape, true, &mut b).unwrap();
    let hole = full.with_path(&marker, false, &mut b).unwrap();
    assert!(!hole.is_initialized(&root, &mut b).unwrap());
    assert!(!hole.is_initialized(&marker, &mut b).unwrap());
    assert!(hole.is_initialized(&sibling, &mut b).unwrap());
    assert!(hole.is_initialized(&empty, &mut b).unwrap());
    let empty_hole = hole.with_path(&empty, false, &mut b).unwrap();
    assert!(!empty_hole.is_initialized(&empty, &mut b).unwrap());
    assert_eq!(empty_hole.with_path(&empty, true, &mut b).unwrap(), hole);
    assert_eq!(hole.with_path(&marker, true, &mut b).unwrap(), full);
}

#[test]
fn ancestor_updates_erase_descendant_exceptions() {
    let shape = fixture();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let pair = shape.record_path(&[0], &mut b).unwrap();
    let left = shape.record_path(&[0, 0], &mut b).unwrap();
    let right = shape.record_path(&[0, 1], &mut b).unwrap();
    let empty = InitializedPaths::new(shape, false, &mut b).unwrap();
    let partial = empty.with_path(&left, true, &mut b).unwrap();
    assert!(partial.is_initialized(&left, &mut b).unwrap());
    assert!(!partial.is_initialized(&right, &mut b).unwrap());
    assert!(!partial.is_initialized(&pair, &mut b).unwrap());
    assert!(!partial.is_initialized(&root, &mut b).unwrap());
    assert_eq!(partial.with_path(&pair, false, &mut b).unwrap(), empty);
    let pair_full = partial.with_path(&pair, true, &mut b).unwrap();
    assert!(pair_full.is_initialized(&pair, &mut b).unwrap());
    assert!(pair_full.is_initialized(&right, &mut b).unwrap());
    assert_eq!(pair_full.metadata_entries(), 1);
}

#[test]
fn initializing_every_declared_field_completes_a_subtree() {
    let shape = fixture();
    let mut b = budget();
    let pair = shape.record_path(&[0], &mut b).unwrap();
    let left = shape.record_path(&[0, 0], &mut b).unwrap();
    let right = shape.record_path(&[0, 1], &mut b).unwrap();
    let init = InitializedPaths::new(shape, false, &mut b)
        .unwrap()
        .with_path(&left, true, &mut b)
        .unwrap()
        .with_path(&right, true, &mut b)
        .unwrap();
    assert!(init.is_initialized(&pair, &mut b).unwrap());
}

#[test]
fn checked_paths_bind_exact_root_and_context() {
    let shape = fixture();
    let mut b = budget();
    let path = shape.record_path(&[0, 0], &mut b).unwrap();
    assert_eq!(path.indices(), &[0, 0]);
    assert_eq!(path.target().ground_type(), Type::I64);
    assert!(shape.record_path(&[0, 8], &mut b).is_err());
    assert!(shape.record_path(&[1, 0], &mut b).is_err());
    let foreign = fixture();
    let state = InitializedPaths::new(foreign, true, &mut b).unwrap();
    assert!(matches!(
        state.with_path(&path, false, &mut b),
        Err(TypeContextError::ForeignTypeId)
    ));
    let child = path.target().record_path(&[], &mut b).unwrap();
    let state = InitializedPaths::new(shape, true, &mut b).unwrap();
    assert!(matches!(
        state.is_initialized(&child, &mut b),
        Err(TypeContextError::ForeignTypeId)
    ));
}

#[test]
fn exponential_copy_dag_remains_uniform_and_one_path_stays_bounded() {
    let mut raw = RawTypeTable::legacy();
    let mut child = 0;
    for depth in 0..80 {
        child = record(&mut raw, &format!("D{depth}"), &[child, child]);
    }
    let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let shape = context
        .ownership_shape(Type::Defined(child), Default::default())
        .unwrap();
    let hash = shape.canonical_hash();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let leaf = shape.record_path(&vec![1; 80], &mut b).unwrap();
    let full = InitializedPaths::new(shape.clone(), true, &mut b).unwrap();
    assert_eq!(full.metadata_entries(), 0);
    assert!(full.is_initialized(&root, &mut b).unwrap());
    let hole = full.with_path(&leaf, false, &mut b).unwrap();
    assert_eq!(hole.metadata_entries(), 1);
    assert!(!hole.is_initialized(&root, &mut b).unwrap());
    assert!(hole.metadata_bytes() < 4096);
    assert!(b.work_used() < 100000);
    assert_eq!(shape.canonical_hash(), hash);
    assert_eq!(OWNERSHIP_SHAPE_VERSION, "whole-record-ownership-v1");
}

#[test]
fn exhausted_updates_preserve_the_original_facts() {
    let shape = fixture();
    let mut b = budget();
    let left = shape.record_path(&[0, 0], &mut b).unwrap();
    let right = shape.record_path(&[0, 1], &mut b).unwrap();
    let full = InitializedPaths::new(shape, true, &mut b).unwrap();
    let hole = full.with_path(&left, false, &mut b).unwrap();
    let original = hole.clone();
    let mut low = PathBudget::new(PathLimits {
        max_exceptions: 1,
        ..Default::default()
    })
    .unwrap();
    assert!(hole.with_path(&right, false, &mut low).is_err());
    assert_eq!(hole, original);
    assert!(hole.is_initialized(&right, &mut b).unwrap());
    let mut low = PathBudget::new(PathLimits {
        max_work: 1,
        ..Default::default()
    })
    .unwrap();
    assert!(hole.is_initialized(&right, &mut low).is_err());
    assert_eq!(hole, original);
    let mut low = PathBudget::new(PathLimits {
        max_metadata_bytes: 1,
        ..Default::default()
    })
    .unwrap();
    assert!(hole.with_path(&right, false, &mut low).is_err());
    assert_eq!(hole, original);
}

#[test]
fn repeated_toggles_do_not_accumulate_initialization_history() {
    let shape = fixture();
    let mut b = budget();
    let marker = shape.record_path(&[0, 0], &mut b).unwrap();
    let mut init = InitializedPaths::new(shape, true, &mut b).unwrap();
    let full = init.clone();
    for _ in 0..100 {
        init = init.with_path(&marker, false, &mut b).unwrap();
        assert_eq!(init.metadata_entries(), 1);
        init = init.with_path(&marker, true, &mut b).unwrap();
        assert_eq!(init, full);
    }
}

#[test]
fn tagged_union_descriptors_do_not_gain_record_path_authority() {
    let mut raw = RawTypeTable::legacy();
    raw.types.push(TypeDefinition::TaggedUnion {
        identity: NominalIdentity {
            source_digest: [71; 32],
            declaration: "U".into(),
            arguments: vec![],
        },
        variants: vec![Variant {
            name: "A".into(),
            fields: vec![Field {
                name: "buffer".into(),
                ty: 5,
            }],
        }],
    });
    let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    assert!(
        context
            .ownership_shape(Type::Defined(6), Default::default())
            .is_err()
    );
}

#[test]
fn record_prefix_overlap_is_context_bound_and_charged() {
    let shape = fixture();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let parent = shape.record_path(&[0], &mut b).unwrap();
    let left = shape.record_path(&[0, 0], &mut b).unwrap();
    let right = shape.record_path(&[0, 1], &mut b).unwrap();
    assert!(root.overlaps(&left, &mut b).unwrap());
    assert!(left.overlaps(&parent, &mut b).unwrap());
    assert!(!left.overlaps(&right, &mut b).unwrap());
    let foreign = fixture().record_path(&[0, 0], &mut b).unwrap();
    assert!(matches!(
        left.overlaps(&foreign, &mut b),
        Err(TypeContextError::ForeignTypeId)
    ));
    let mut low = PathBudget::new(PathLimits {
        max_work: 1,
        ..Default::default()
    })
    .unwrap();
    assert!(left.overlaps(&right, &mut low).is_err());
}

#[test]
fn sparse_updates_match_an_independent_logical_leaf_oracle() {
    let shape = fixture();
    let mut b = budget();
    let paths = [vec![], vec![0], vec![0, 0], vec![0, 1], vec![1], vec![2]];
    // Handwritten logical storage includes the empty record as a value.
    let leaves = [vec![0, 0], vec![0, 1], vec![1], vec![2]];
    let checked: Vec<_> = paths
        .iter()
        .map(|p| shape.record_path(p, &mut b).unwrap())
        .collect();
    let mut oracle = [true; 4];
    let mut state = InitializedPaths::new(shape, true, &mut b).unwrap();
    let mut random = 47u64;
    for _ in 0..200 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let update = (random >> 32) as usize % paths.len();
        let present = random & 1 != 0;
        for (leaf, fact) in leaves.iter().zip(&mut oracle) {
            if leaf.starts_with(&paths[update]) {
                *fact = present;
            }
        }
        state = state.with_path(&checked[update], present, &mut b).unwrap();
        for (path, checked) in paths.iter().zip(&checked) {
            let complete = leaves
                .iter()
                .zip(oracle)
                .filter(|(leaf, _)| leaf.starts_with(path))
                .all(|(_, fact)| fact);
            assert_eq!(
                state.is_initialized(checked, &mut b).unwrap(),
                complete,
                "path {path:?}"
            );
        }
    }
}

#[test]
fn maximum_record_depth_uses_iterative_bounded_paths_on_normal_thread() {
    let mut raw = RawTypeTable::legacy();
    let mut child = 0;
    for depth in 0..255 {
        child = record(&mut raw, &format!("Depth{depth}"), &[child]);
    }
    let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
    let shape = context
        .ownership_shape(Type::Defined(child), Default::default())
        .unwrap();
    let mut b = budget();
    let path = shape.record_path(&vec![0; 255], &mut b).unwrap();
    let root = shape.record_path(&[], &mut b).unwrap();
    let state = InitializedPaths::new(shape.clone(), true, &mut b)
        .unwrap()
        .with_path(&path, false, &mut b)
        .unwrap();
    assert!(!state.is_initialized(&root, &mut b).unwrap());
    assert!(shape.record_path(&vec![0; 256], &mut b).is_err());
    assert_eq!(state.metadata_entries(), 1);
}

#[test]
fn zero_exception_budget_accepts_uniform_values_but_rejects_a_hole() {
    let shape = fixture();
    let mut b = budget();
    let root = shape.record_path(&[], &mut b).unwrap();
    let field = shape.record_path(&[0], &mut b).unwrap();
    let mut zero = PathBudget::new(PathLimits {
        max_exceptions: 0,
        ..Default::default()
    })
    .unwrap();
    let state = InitializedPaths::new(shape, true, &mut zero).unwrap();
    assert!(state.is_initialized(&root, &mut zero).unwrap());
    assert!(state.with_path(&field, false, &mut zero).is_err());
    assert!(state.is_initialized(&field, &mut b).unwrap());
}
