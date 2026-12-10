use khan::gpu::{self, BindingDescriptor, LaunchLimits, StorageData};
use khan::gpu_collectives::FaultKind;
use khan::gpu_transpose::{self as transpose, CheckedSource, Limits, SourceLimits};

const SOURCE: &str = include_str!("fixtures/transpose-f32.kh");
const FINITE_BITS: [u32; 14] = [
    0,
    0x8000_0000,
    1,
    0x8000_0001,
    0x007f_ffff,
    0x807f_ffff,
    0x0080_0000,
    0x8080_0000,
    0x7f7f_ffff,
    0xff7f_ffff,
    0x3f80_0000,
    0xbf80_0000,
    0x1234_5678,
    0x9234_5678,
];

fn checked(rows: u32, columns: u32) -> CheckedSource {
    transpose::compile(SOURCE, rows, columns, &SourceLimits::default()).unwrap()
}
fn descriptors(source: &CheckedSource) -> [BindingDescriptor; 2] {
    [731, 997].map(|identity| BindingDescriptor {
        identity,
        element_count: u64::from(source.logical_length()),
        byte_length: u64::from(source.logical_length()) * 4,
        byte_offset: 0,
        initialized: true,
    })
}
fn bits(buffer: &StorageData) -> Vec<u32> {
    match buffer {
        StorageData::F32(values) => values.iter().map(|value| value.to_bits()).collect(),
        _ => panic!("expected f32 storage"),
    }
}

#[test]
fn source_computes_independent_bit_transpose_and_preserves_every_input_bit() {
    for (rows, columns) in [
        (0, 0),
        (0, 17),
        (17, 0),
        (1, 1),
        (1, 19),
        (19, 1),
        (8, 8),
        (16, 24),
        (2, 3),
        (9, 13),
        (17, 9),
    ] {
        let source = checked(rows, columns);
        let input: Vec<u32> = (0..rows * columns)
            .map(|index| FINITE_BITS[index as usize % FINITE_BITS.len()])
            .collect();
        let mut expected = vec![0; input.len()];
        // Independent source-order oracle; do not use the checked host's permutation traversal.
        for row in 0..rows as usize {
            for column in 0..columns as usize {
                expected[column * rows as usize + row] = input[row * columns as usize + column];
            }
        }
        let mut buffers = [
            StorageData::F32(input.iter().copied().map(f32::from_bits).collect()),
            StorageData::F32(vec![f32::from_bits(0x7fc0_4321); input.len()]),
        ];
        let execution = transpose::evaluate(&source, &mut buffers).unwrap();
        assert_eq!(&*execution.initialized_outputs, &[1]);
        assert_eq!(bits(&buffers[0]), input);
        assert_eq!(bits(&buffers[1]), expected);
    }
}

#[test]
fn only_exact_ordered_f32_transpose_grammar_is_admitted() {
    let cases = [
        "kernel k(inout x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f32>, in y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(out x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(take x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(x f32, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<u32>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<i32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f64>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f16>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f32>) { x x tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout x Buffer<f32>) { x x tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { y x tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x x tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { other y tensor.transpose }",
        "kernel k(in x Buffer<f32>, in m Buffer<u32>, inout y Buffer<f32>) { x m y tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.reduce.sum }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y gpu.tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose drop }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose x y tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y 0u32 tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { if { x y tensor.transpose } }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { loop { x y tensor.transpose } }",
        "kernel k(in x Buffer<f32>[2,3], inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f32>, stride 2u32, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x offset y tensor.transpose }",
        "kernel k(in x Buffer<f32>, inout y Buffer<f32>) {}",
        "kernel 7bad(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
        "kernel k(in 7bad Buffer<f32>, inout y Buffer<f32>) { 7bad y tensor.transpose }",
        "record R { x u32 } kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
    ];
    for text in cases {
        assert!(
            transpose::compile(text, 2, 3, &SourceLimits::default()).is_err(),
            "admitted {text}"
        );
    }
    for text in [
        format!("{SOURCE}{SOURCE}"),
        format!("{SOURCE} trailing"),
        SOURCE.replace('}', ""),
    ] {
        assert!(transpose::compile(&text, 0, 3, &SourceLimits::default()).is_err());
    }
    // No new operation enters either old source gate.
    assert!(gpu::compile(SOURCE, &Default::default(), &Default::default()).is_err());
    assert!(khan::gpu_collective_source::compile(SOURCE, 6, &Default::default()).is_err());
}

#[test]
fn source_and_host_admission_budgets_remain_independent() {
    for configure in [
        (|l: &mut SourceLimits| l.gpu.source.max_source_bytes = 1) as fn(&mut SourceLimits),
        |l| l.gpu.source.max_tokens = 1,
        |l| l.gpu.source.max_stack_items = 1,
        |l| l.gpu.max_instructions = 0,
        |l| l.gpu.max_storage_bindings = 1,
        |l| l.gpu.numeric_mode = gpu::NumericMode::Strict,
        |l| l.host.max_elements = 5,
        |l| l.host.max_tensors = 1,
        |l| l.host.max_steps = 0,
        |l| l.host.max_tile_lanes = 63,
        |l| l.host.max_work = 1,
        |l| l.host.max_work = transpose::MAX_REFERENCE_WORK + 1,
        |l| l.host.max_scratch_bytes = 1,
        |l| l.host.max_staging_bytes = 1,
    ] {
        let mut limits = SourceLimits::default();
        configure(&mut limits);
        assert!(transpose::compile(SOURCE, 2, 3, &limits).is_err());
    }
    let mut limits = SourceLimits::default();
    limits.gpu.max_artifact_bytes = 1;
    let source = transpose::compile(SOURCE, 0, 3, &limits).unwrap();
    assert!(transpose::emit(&source, &Limits::default()).is_err());
    let mut widened = SourceLimits::default();
    widened.gpu.source.max_source_bytes = usize::MAX;
    let huge = format!(
        "#{}\n{SOURCE}",
        "x".repeat(SourceLimits::default().gpu.source.max_source_bytes)
    );
    assert!(transpose::compile(&huge, 1, 1, &widened).is_err());
}

#[test]
fn target_planning_charges_ragged_physical_work_and_complete_retained_private_peak() {
    let source = checked(9, 13);
    let bindings = descriptors(&source);
    let plan = transpose::plan(
        &source,
        &bindings,
        &LaunchLimits::default(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(plan.dispatch(), [2, 2, 1]);
    assert_eq!(plan.physical_work(), 256);
    assert_eq!(plan.private_peak_bytes(), 9 * 13 * 4 + 24);
    assert_eq!(plan.private_resources(), 4);
    assert_eq!(plan.total_physical_bytes(), 9 * 13 * 12 + 24);
    // Admit exact caller caps, then independently narrow each live cost below its requirement.
    let exact = Limits {
        max_rows: 9,
        max_columns: 13,
        max_logical_length: 117,
        max_workgroup_storage_bytes: 544,
        max_storage_binding_bytes: 468,
        max_workgroups_per_dimension: 2,
        max_passes: 1,
        max_resources: 4,
        max_work: 256,
        max_private_bytes: 492,
        max_total_bytes: 1428,
        max_artifact_bytes: 16_384,
    };
    let launch = LaunchLimits {
        max_buffer_bytes: 468,
        max_storage_binding_bytes: 468,
        max_total_bytes: 1428,
        min_storage_offset_alignment: 256,
        max_workgroups_per_dimension: 2,
    };
    transpose::plan(&source, &bindings, &launch, &exact).unwrap();
    for configure in [
        (|l: &mut Limits| l.max_rows -= 1) as fn(&mut Limits),
        |l| l.max_columns -= 1,
        |l| l.max_logical_length -= 1,
        |l| l.max_workgroup_storage_bytes -= 1,
        |l| l.max_storage_binding_bytes -= 1,
        |l| l.max_workgroups_per_dimension -= 1,
        |l| l.max_passes -= 1,
        |l| l.max_resources -= 1,
        |l| l.max_work -= 1,
        |l| l.max_private_bytes -= 1,
        |l| l.max_total_bytes -= 1,
    ] {
        let mut limits = exact.clone();
        configure(&mut limits);
        assert!(transpose::plan(&source, &bindings, &launch, &limits).is_err());
    }
    for configure in [
        (|l: &mut LaunchLimits| l.max_buffer_bytes -= 1) as fn(&mut LaunchLimits),
        |l| l.max_storage_binding_bytes -= 1,
        |l| l.max_total_bytes -= 1,
        |l| l.max_workgroups_per_dimension -= 1,
        |l| l.min_storage_offset_alignment = 0,
        |l| l.min_storage_offset_alignment = 3,
    ] {
        let mut limits = launch.clone();
        configure(&mut limits);
        assert!(transpose::plan(&source, &bindings, &limits, &exact).is_err());
    }
    let artifact = transpose::emit(&source, &exact).unwrap();
    let mut exact_bytes = exact.clone();
    exact_bytes.max_artifact_bytes = artifact.package_bytes().len();
    transpose::emit(&source, &exact_bytes).unwrap();
    exact_bytes.max_artifact_bytes -= 1;
    assert!(transpose::emit(&source, &exact_bytes).is_err());
}

#[test]
fn empty_shapes_need_no_private_storage_or_dispatch_but_keep_all_other_checks() {
    for (rows, columns) in [(0, 0), (0, 17), (17, 0), (0, transpose::MAX_DIMENSION)] {
        let source = checked(rows, columns);
        let limits = Limits {
            max_passes: 0,
            max_resources: 0,
            max_work: 0,
            max_private_bytes: 0,
            max_total_bytes: 0,
            ..Limits::default()
        };
        let launch = LaunchLimits {
            max_buffer_bytes: 16,
            max_storage_binding_bytes: 4,
            max_total_bytes: 0,
            max_workgroups_per_dimension: 1,
            ..LaunchLimits::default()
        };
        let plan = transpose::plan(&source, &descriptors(&source), &launch, &limits).unwrap();
        assert_eq!(plan.shape(), [rows, columns]);
        assert_eq!(plan.output_shape(), [columns, rows]);
        assert_eq!(plan.dispatch(), [0, 0, 0]);
        assert_eq!(plan.private_peak_bytes(), 0);
        assert_eq!(plan.total_physical_bytes(), 0);
        assert_eq!(plan.private_resources(), 0);
        assert_eq!(plan.physical_work(), 0);
        transpose::emit(&source, &limits).unwrap();
        if rows > 0 {
            let narrow = Limits {
                max_rows: rows - 1,
                ..limits.clone()
            };
            assert!(transpose::emit(&source, &narrow).is_err());
        }
        if columns > 0 {
            let narrow = Limits {
                max_columns: columns - 1,
                ..limits.clone()
            };
            assert!(transpose::emit(&source, &narrow).is_err());
        }
        for configure in [
            (|l: &mut Limits| l.max_workgroup_storage_bytes = 543) as fn(&mut Limits),
            |l| l.max_storage_binding_bytes = 3,
            |l| l.max_workgroups_per_dimension = 0,
        ] {
            let mut narrow = limits.clone();
            configure(&mut narrow);
            assert!(transpose::emit(&source, &narrow).is_err());
        }
        for configure in [
            (|l: &mut LaunchLimits| l.max_buffer_bytes = 15) as fn(&mut LaunchLimits),
            |l| l.max_storage_binding_bytes = 3,
            |l| l.max_workgroups_per_dimension = 0,
        ] {
            let mut narrow = launch.clone();
            configure(&mut narrow);
            assert!(transpose::plan(&source, &descriptors(&source), &narrow, &limits).is_err());
        }
    }
    for shape in [
        (0, transpose::MAX_DIMENSION + 1),
        (transpose::MAX_DIMENSION + 1, 0),
        (u32::MAX, u32::MAX),
        (1025, 1024),
    ] {
        assert!(transpose::compile(SOURCE, shape.0, shape.1, &SourceLimits::default()).is_err());
    }
    let mut stress = SourceLimits::default();
    stress.host.max_work = transpose::MAX_REFERENCE_WORK;
    // Caller widening cannot admit dimensions or products outside fixed target caps.
    stress.host.max_elements = u64::MAX;
    assert!(transpose::compile(SOURCE, 1025, 1024, &stress).is_err());
    let boundary = transpose::compile(SOURCE, 1024, 1024, &stress).unwrap();
    let boundary_plan = transpose::emit(&boundary, &Limits::default()).unwrap();
    assert_eq!(boundary_plan.plan().logical_length(), 1_048_576);
    assert_eq!(boundary_plan.plan().dispatch(), [128, 128, 1]);
}

#[test]
fn malformed_descriptors_and_cpu_bindings_reject_even_for_empty_shapes() {
    for (rows, columns) in [(0, 3), (2, 3)] {
        let source = checked(rows, columns);
        let bindings = descriptors(&source);
        assert!(
            transpose::plan(
                &source,
                &bindings[..1],
                &LaunchLimits::default(),
                &Limits::default()
            )
            .is_err()
        );
        for index in 0..2 {
            for configure in [
                (|b: &mut BindingDescriptor| b.initialized = false) as fn(&mut BindingDescriptor),
                |b| b.element_count += 1,
                |b| b.byte_length += 4,
                |b| b.byte_offset = 256,
                |b| b.byte_offset = u64::MAX,
                |b| b.element_count = u64::MAX,
            ] {
                let mut invalid = bindings.clone();
                configure(&mut invalid[index]);
                assert!(
                    transpose::plan(
                        &source,
                        &invalid,
                        &LaunchLimits::default(),
                        &Limits::default()
                    )
                    .is_err()
                );
            }
        }
        let mut alias = bindings.clone();
        alias[1].identity = alias[0].identity;
        assert!(
            transpose::plan(
                &source,
                &alias,
                &LaunchLimits::default(),
                &Limits::default()
            )
            .is_err()
        );
        let length = source.logical_length() as usize;
        for mut buffers in [
            vec![
                StorageData::U32(vec![0; length]),
                StorageData::F32(vec![0.0; length]),
            ],
            vec![
                StorageData::F32(vec![0.0; length]),
                StorageData::F32(vec![0.0; length + 1]),
            ],
            vec![StorageData::F32(vec![0.0; length])],
        ] {
            let before = buffers.clone();
            let failure = transpose::evaluate(&source, &mut buffers).unwrap_err();
            assert_eq!(&*failure.invalidated_outputs, &[1]);
            assert_eq!(buffers, before);
        }
    }
}

#[test]
fn device_fault_decoding_uses_source_keys_not_cpu_permutation_failure_order() {
    let source = checked(2, 3);
    let artifact = transpose::emit(&source, &Limits::default()).unwrap();
    for bad in [
        0x7f80_0000,
        0xff80_0000,
        0x7fc0_1234,
        0x7f80_0001,
        0xffc0_4321,
    ] {
        let input = [0x3f80_0000, bad, 0x4000_0000, bad, 0, 0x8000_0000];
        let mut buffers = [
            StorageData::F32(input.into_iter().map(f32::from_bits).collect()),
            StorageData::F32(vec![42.0; 6]),
        ];
        let failure = transpose::evaluate(&source, &mut buffers).unwrap_err();
        let host_fault = failure.fault.unwrap();
        assert_eq!(host_fault.logical_index, 3);
        assert_eq!(host_fault.kind, FaultKind::NonFinite);
        assert_eq!(&*failure.invalidated_outputs, &[1]);
        assert_eq!(bits(&buffers[0]), input);
        assert_eq!(bits(&buffers[1]), vec![42.0f32.to_bits(); 6]);
        let minimum_source_key = input
            .iter()
            .position(|bits| bits & 0x7f80_0000 == 0x7f80_0000)
            .unwrap() as u32;
        let device_fault = artifact
            .plan()
            .decode_fault(minimum_source_key)
            .unwrap()
            .unwrap();
        assert_eq!(device_fault.logical_index, 1);
        assert_eq!(device_fault.operation, 0);
        assert_eq!(device_fault.phase, "transpose_input");
        assert_eq!(device_fault.kind, FaultKind::NonFinite);
    }
    assert_eq!(artifact.plan().decode_fault(u32::MAX).unwrap(), None);
    for key in [0, 5] {
        assert_eq!(
            artifact
                .plan()
                .decode_fault(key)
                .unwrap()
                .unwrap()
                .logical_index,
            u64::from(key)
        );
    }
    for key in [6, 7, u32::MAX - 1] {
        assert!(artifact.plan().decode_fault(key).is_err());
    }
    let empty = transpose::emit(&checked(0, 3), &Limits::default()).unwrap();
    assert_eq!(empty.plan().decode_fault(u32::MAX).unwrap(), None);
    assert!(empty.plan().decode_fault(0).is_err());
}
