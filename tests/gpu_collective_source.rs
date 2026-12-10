use khan::gpu::{self, BindingDescriptor, GpuLimits, LaunchLimits, Schedule, StorageData};
use khan::gpu_collective_dag::{self as dag, CollectiveOperation};
use khan::gpu_collective_source::{self as source, CheckedSource, Limits};

const REDUCE: &str = include_str!("fixtures/collective-reduce.kh");
const SCAN: &str = include_str!("fixtures/collective-scan.kh");
const LENGTHS: [u32; 9] = [0, 1, 63, 64, 65, 4095, 4096, 4097, 262145];

fn stress_limits() -> Limits {
    let mut limits = Limits::default();
    limits.host.max_work = source::MAX_REFERENCE_WORK;
    limits
}
fn descriptors(checked: &CheckedSource) -> [BindingDescriptor; 2] {
    let mut bindings =
        [checked.logical_length(), checked.output_length()].map(|length| BindingDescriptor {
            identity: 0,
            element_count: u64::from(length),
            byte_length: u64::from(length) * 4,
            byte_offset: 0,
            initialized: true,
        });
    // Real caller identities need not equal compiler-local descriptor IDs.
    bindings[0].identity = 731;
    bindings[1].identity = 997;
    bindings
}

#[test]
fn real_source_fixtures_compute_modular_results_with_unchanged_inputs() {
    for (text, operation) in [
        (REDUCE, CollectiveOperation::Reduce),
        (SCAN, CollectiveOperation::Scan),
    ] {
        for length in LENGTHS {
            let checked = source::compile(text, length, &stress_limits()).unwrap();
            let input: Vec<u32> = (0..length)
                .map(|i| match i % 5 {
                    0 => u32::MAX,
                    1 => 1,
                    2 => 0x8000_0000,
                    3 => 0x8000_0001,
                    _ => i.wrapping_mul(0x9e37_79b9),
                })
                .collect();
            let mut total = 0u32;
            let mut expected = Vec::new();
            for &value in &input {
                if operation == CollectiveOperation::Scan {
                    expected.push(total);
                }
                total = total.wrapping_add(value);
            }
            if operation == CollectiveOperation::Reduce {
                expected.push(total);
            }
            let mut buffers = [
                StorageData::U32(input.clone()),
                StorageData::U32(vec![0xdead_beef; expected.len()]),
            ];
            source::evaluate(&checked, &mut buffers).unwrap();
            assert_eq!(buffers[0], StorageData::U32(input));
            assert_eq!(buffers[1], StorageData::U32(expected));
        }
    }
}

#[test]
fn source_identity_changes_do_not_change_modular_results() {
    for text in [REDUCE, SCAN] {
        let checked = source::compile(text, 3, &Limits::default()).unwrap();
        let renamed = "# distinct source\nkernel renamed(in a Buffer<u32>, inout b Buffer<u32>) { a b tensor.reduce.add.wrap }";
        let renamed = source::compile(renamed, 3, &Limits::default()).unwrap();
        let mut buffers = [
            StorageData::U32(vec![u32::MAX, 1, 9]),
            StorageData::U32(vec![77; checked.output_length() as usize]),
        ];
        source::evaluate(&checked, &mut buffers).unwrap();
        let expected = if checked.operation() == CollectiveOperation::Reduce {
            vec![9]
        } else {
            vec![0, u32::MAX, 0]
        };
        assert_eq!(buffers[1], StorageData::U32(expected));
        if checked.operation() == CollectiveOperation::Reduce {
            assert_ne!(checked.source_sha256(), renamed.source_sha256());
            let mut renamed_buffers = [
                StorageData::U32(vec![u32::MAX, 1, 9]),
                StorageData::U32(vec![0]),
            ];
            source::evaluate(&renamed, &mut renamed_buffers).unwrap();
            assert_eq!(buffers, renamed_buffers);
        }
    }
}

#[test]
fn unsupported_modes_types_shapes_words_alias_masks_control_and_declarations_reject() {
    let cases = [
        "kernel k(inout x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, in y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(out x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(take x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(x u32, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<i32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<f32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<bool>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u64>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>) { x x tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout x Buffer<u32>) { x x tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { y x tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x x tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { other y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.scan.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.scan.inclusive.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.mul.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y mask tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, in m Buffer<u32>, inout y Buffer<u32>) { x m y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap drop }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y 0u32 tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap cast }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { if { x y tensor.reduce.add.wrap } }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { loop { x y tensor.reduce.add.wrap } }",
        "kernel k(in x Buffer<u32>[64], inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, stride 2u32, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x offset y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x [2, 3] y tensor.reduce.add.wrap }",
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) {}",
        "kernel 7bad(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
        "kernel k(in 7bad Buffer<u32>, inout y Buffer<u32>) { 7bad y tensor.reduce.add.wrap }",
        "record R { x u32 } kernel k(in x Buffer<u32>, inout y Buffer<u32>) { x y tensor.reduce.add.wrap }",
    ];
    for text in cases {
        assert!(
            source::compile(text, 3, &Limits::default()).is_err(),
            "admitted {text}"
        );
    }
    for text in [
        format!("{REDUCE}\n{SCAN}"),
        format!("{REDUCE} trailing"),
        REDUCE.replace('}', ""),
    ] {
        assert!(source::compile(&text, 0, &Limits::default()).is_err());
    }
}

#[test]
fn source_host_and_target_budgets_remain_explicit_and_bounded() {
    for text in [REDUCE, SCAN] {
        assert!(source::compile(text, dag::MAX_LOGICAL_LENGTH + 1, &stress_limits()).is_err());
        assert!(source::compile(text, u32::MAX, &stress_limits()).is_err());
        for configure in [
            (|l: &mut Limits| l.gpu.source.max_source_bytes = 1) as fn(&mut Limits),
            |l| l.gpu.source.max_tokens = 1,
            |l| l.gpu.source.max_stack_items = 1,
            |l| l.gpu.max_instructions = 0,
            |l| l.gpu.max_storage_bindings = 1,
            |l| l.gpu.numeric_mode = gpu::NumericMode::Strict,
            |l| l.host.max_elements = 64,
            |l| l.host.max_tensors = 1,
            |l| l.host.max_steps = 0,
            |l| l.host.max_tile_lanes = 0,
            |l| l.host.max_work = 1,
            |l| l.host.max_work = source::MAX_REFERENCE_WORK + 1,
            |l| l.host.max_scratch_bytes = 1,
            |l| l.host.max_staging_bytes = 1,
        ] {
            let mut limits = Limits::default();
            configure(&mut limits);
            assert!(source::compile(text, 65, &limits).is_err());
        }
        let checked = source::compile(text, 65, &Limits::default()).unwrap();
        for configure in [
            (|l: &mut dag::Limits| l.max_logical_length = 64) as fn(&mut dag::Limits),
            |l| l.max_workgroup_storage_bytes = 255,
            |l| l.max_storage_binding_bytes = 1,
            |l| l.max_workgroups_per_dimension = 1,
            |l| l.max_passes = 1,
            |l| l.max_resources = 2,
            |l| l.max_work = 1,
            |l| l.max_scratch_bytes = 0,
            |l| l.max_private_bytes = 0,
            |l| l.max_total_bytes = 0,
            |l| l.max_artifact_bytes = 1,
        ] {
            let mut limits = dag::Limits::default();
            configure(&mut limits);
            assert!(source::emit(&checked, &limits).is_err());
        }
        let mut limits = Limits::default();
        limits.gpu.max_artifact_bytes = 1;
        let checked = source::compile(text, 0, &limits).unwrap();
        assert!(source::emit(&checked, &dag::Limits::default()).is_err());
    }
    let huge = format!(
        "#{}\n{REDUCE}",
        "x".repeat(Limits::default().gpu.source.max_source_bytes)
    );
    let mut widened = Limits::default();
    widened.gpu.source.max_source_bytes = usize::MAX;
    assert!(source::compile(&huge, 1, &widened).is_err());
}

#[test]
fn consumer_alias_shape_initialization_and_reference_failures_reject_even_when_empty() {
    for text in [REDUCE, SCAN] {
        for length in [0, 1, 65] {
            let checked = source::compile(text, length, &Limits::default()).unwrap();
            let bindings = descriptors(&checked);
            for binding in 0..2 {
                let mut invalid = bindings.clone();
                invalid[binding].initialized = false;
                assert!(
                    source::plan(
                        &checked,
                        &invalid,
                        &LaunchLimits::default(),
                        &dag::Limits::default()
                    )
                    .is_err()
                );
                invalid = bindings.clone();
                invalid[binding].element_count += 1;
                invalid[binding].byte_length += 4;
                assert!(
                    source::plan(
                        &checked,
                        &invalid,
                        &LaunchLimits::default(),
                        &dag::Limits::default()
                    )
                    .is_err()
                );
                invalid = bindings.clone();
                invalid[binding].byte_offset = 4;
                assert!(
                    source::plan(
                        &checked,
                        &invalid,
                        &LaunchLimits::default(),
                        &dag::Limits::default()
                    )
                    .is_err()
                );
            }
            let mut alias = bindings.clone();
            alias[1].identity = alias[0].identity;
            assert!(
                source::plan(
                    &checked,
                    &alias,
                    &LaunchLimits::default(),
                    &dag::Limits::default()
                )
                .is_err()
            );
            let mut buffers = [
                StorageData::U32(vec![u32::MAX; length as usize]),
                StorageData::U32(vec![55; checked.output_length() as usize + 1]),
            ];
            let before = buffers.clone();
            let failure = source::evaluate(&checked, &mut buffers).unwrap_err();
            assert_eq!(&*failure.invalidated_outputs, &[1]);
            assert_eq!(buffers, before);
            let mut wrong_type = [
                StorageData::I32(vec![0; length as usize]),
                StorageData::U32(vec![0; checked.output_length() as usize]),
            ];
            assert!(source::evaluate(&checked, &mut wrong_type).is_err());
        }
    }
}

#[test]
fn old_elementwise_authority_and_header_behavior_stays_separate() {
    for text in [REDUCE, SCAN] {
        assert!(gpu::compile(text, &GpuLimits::default(), &Schedule::default()).is_err());
    }
    let text = "kernel copy(in x Buffer<u32>, inout y Buffer<u32>) { y gpu.index x gpu.index gpu.load gpu.store }";
    let kernel = gpu::compile(text, &GpuLimits::default(), &Schedule::default()).unwrap();
    let result = gpu::evaluate(
        &kernel,
        3,
        &[],
        vec![
            StorageData::U32(vec![u32::MAX, 1, 0]),
            StorageData::U32(vec![7; 3]),
        ],
    )
    .unwrap();
    assert_eq!(result[0], StorageData::U32(vec![u32::MAX, 1, 0]));
    assert_eq!(result[1], StorageData::U32(vec![u32::MAX, 1, 0]));
    assert!(source::compile(text, 3, &Limits::default()).is_err());
    for (text, code) in [
        ("function copy() {}", "E0500"),
        ("kernel k(out y Buffer<u32>) {}", "E0503"),
        ("kernel k(inout y Buffer<f64>) {}", "E0503"),
        ("kernel k(inout y Buffer<u32> {}", "E0500"),
    ] {
        assert_eq!(
            gpu::compile(text, &GpuLimits::default(), &Schedule::default())
                .unwrap_err()
                .code,
            code
        );
    }
}
