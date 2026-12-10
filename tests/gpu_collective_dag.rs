use khan::gpu::{self, Access, BindingDescriptor, GpuType, LaunchLimits, StorageData};
use khan::gpu_collective_dag::{
    self as dag, CollectiveOperation, CollectivePlan, Limits, PassKind, ResourceRole,
};
use khan::gpu_collectives::{self as host, Operation, Reduction, Scan};

const LENGTHS: [u32; 9] = [0, 1, 63, 64, 65, 4095, 4096, 4097, 262145];

fn raw(operation: CollectiveOperation, length: u32) -> host::Program {
    let output = if operation == CollectiveOperation::Reduce {
        1
    } else {
        length
    };
    let tensors = [(length, Access::Read), (output, Access::InOut)]
        .into_iter()
        .enumerate()
        .map(|(index, (length, access))| {
            host::TensorDesc::contiguous(
                index as u64 + 1,
                GpuType::U32,
                access,
                host::Shape::new(&[u64::from(length)]).unwrap(),
                true,
            )
        })
        .collect();
    let operation = match operation {
        CollectiveOperation::Reduce => Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::ModuloAdd,
        },
        CollectiveOperation::Scan => Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        },
    };
    host::Program {
        tensors,
        steps: vec![host::Step {
            operation,
            tile: host::TileShape::new(&[1]).unwrap(),
            guard: host::Guard::Uniform,
            span: khan::source::Span::default(),
        }],
    }
}
fn fixture_program(
    operation: CollectiveOperation,
    length: u32,
) -> Result<host::CheckedProgram, khan::source::Diagnostic> {
    // This bounded stress fixture does not change production admission defaults.
    host::verify(
        raw(operation, length),
        &host::Limits {
            max_work: 1_000_000_000,
            ..host::Limits::default()
        },
    )
}
fn emit_fixture(
    operation: CollectiveOperation,
    length: u32,
    limits: &Limits,
) -> Result<dag::CollectiveDagArtifact, khan::source::Diagnostic> {
    dag::emit(&fixture_program(operation, length)?, limits)
}
fn check(program: host::Program) -> host::CheckedProgram {
    host::verify(program, &host::Limits::default()).unwrap()
}
fn bindings(program: &host::CheckedProgram) -> Vec<BindingDescriptor> {
    program
        .tensors()
        .iter()
        .map(|tensor| BindingDescriptor {
            identity: tensor.identity,
            element_count: tensor.storage_elements,
            byte_length: tensor.storage_elements * 4,
            byte_offset: 0,
            initialized: true,
        })
        .collect()
}

/// Execute the published resource/pass schedule, not the host collective helper.
/// Independent sequential oracle below checks that recursive offsets and final
/// resource placement describe the entire tensor, including wrap and ragged tails.
fn execute_plan(plan: &CollectivePlan, input: &[u32]) -> Vec<u32> {
    let mut buffers: Vec<Vec<u32>> = plan
        .resources()
        .iter()
        .map(|resource| vec![0xdead_beef; resource.elements as usize])
        .collect();
    buffers[0].copy_from_slice(input);
    let mut initialized = vec![false; buffers.len()];
    initialized[0] = true;
    initialized[1] = true;
    let mut writer = vec![None; buffers.len()];
    let mut first = vec![None; buffers.len()];
    let mut last = vec![None; buffers.len()];
    for pass in plan.passes() {
        assert_eq!(pass.id as usize, plan.passes()[..pass.id as usize].len());
        assert_eq!(pass.groups, pass.length.max(1).div_ceil(64));
        let mut dependencies = Vec::new();
        for range in pass.reads.iter().chain(&pass.writes) {
            let index = range.resource as usize;
            assert_eq!(range.start, 0);
            assert_eq!(range.count as usize, buffers[index].len());
            first[index].get_or_insert(pass.id);
            last[index] = Some(pass.id);
            if let Some(producer) = writer[index] {
                dependencies.push(producer);
            }
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        assert_eq!(pass.dependencies, dependencies);
        assert!(pass.dependencies.iter().all(|&id| id < pass.id));
        for read in &pass.reads {
            assert!(initialized[read.resource as usize]);
        }
        let output = pass.output as usize;
        match pass.kind {
            PassKind::Fill => {
                assert_eq!(plan.logical_length(), 0);
                assert!(pass.input.is_none());
                assert!(pass.reads.is_empty());
                buffers[output][0] = 0;
            }
            PassKind::Reduce => {
                let values = buffers[pass.input.unwrap() as usize].clone();
                assert_eq!(values.len(), pass.length as usize);
                for (group, chunk) in values.chunks(64).enumerate() {
                    buffers[output][group] = chunk
                        .iter()
                        .fold(0u32, |sum, &value| sum.wrapping_add(value));
                }
                assert_eq!(buffers[output].len(), pass.groups as usize);
            }
            PassKind::Scan | PassKind::ScanTop => {
                let values = buffers[pass.input.unwrap() as usize].clone();
                assert_eq!(values.len(), pass.length as usize);
                for (group, chunk) in values.chunks(64).enumerate() {
                    let mut sum = 0u32;
                    for (lane, &value) in chunk.iter().enumerate() {
                        buffers[output][group * 64 + lane] = sum;
                        sum = sum.wrapping_add(value);
                    }
                    if let Some(totals) = pass.totals {
                        buffers[totals as usize][group] = sum;
                    }
                }
                if pass.kind == PassKind::ScanTop {
                    assert_eq!(pass.groups, 1);
                    assert!(pass.totals.is_none());
                } else {
                    assert!(pass.groups > 1);
                    assert!(pass.totals.is_some());
                }
            }
            PassKind::Offset => {
                let offsets = buffers[pass.input.unwrap() as usize].clone();
                assert_eq!(offsets.len(), pass.groups as usize);
                assert_eq!(pass.reads[0].resource, pass.input.unwrap());
                assert_eq!(pass.reads[1].resource, pass.output);
                for (index, value) in buffers[output].iter_mut().enumerate() {
                    *value = value.wrapping_add(offsets[index / 64]);
                }
            }
        }
        for write in &pass.writes {
            initialized[write.resource as usize] = true;
            writer[write.resource as usize] = Some(pass.id);
        }
    }
    for resource in plan.resources() {
        assert_eq!(resource.first_pass, first[resource.id as usize]);
        assert_eq!(resource.last_pass, last[resource.id as usize]);
    }
    assert_eq!(buffers[0], input);
    buffers.swap_remove(1)
}

#[test]
fn recursive_schedule_matches_real_checked_host_and_independent_wrap_oracle() {
    for operation in [CollectiveOperation::Reduce, CollectiveOperation::Scan] {
        for length in LENGTHS {
            let program = fixture_program(operation, length).unwrap();
            let artifact = dag::emit(&program, &Limits::default()).unwrap();
            let plan = artifact.plan();
            let input: Vec<u32> = (0..length)
                .map(|index| match index % 4 {
                    0 => u32::MAX,
                    1 => 2,
                    2 => 0x8000_0000,
                    _ => index.wrapping_mul(7919),
                })
                .collect();
            let mut sum = 0u32;
            let mut oracle = Vec::new();
            for &value in &input {
                oracle.push(sum);
                sum = sum.wrapping_add(value);
            }
            if operation == CollectiveOperation::Reduce {
                oracle = vec![sum];
            }
            let actual = execute_plan(plan, &input);
            assert_eq!(actual, oracle, "{operation:?} {length}");
            if !plan.passes().is_empty() {
                let mut data = vec![
                    StorageData::U32(input.clone()),
                    StorageData::U32(vec![99; oracle.len()]),
                ];
                host::evaluate(&program, &mut data).unwrap();
                assert_eq!(data[0], StorageData::U32(input));
                assert_eq!(data[1], StorageData::U32(oracle));
            }
            let retained: u64 = plan
                .resources()
                .iter()
                .filter(|resource| resource.role == ResourceRole::Scratch)
                .map(|resource| u64::from(resource.elements) * 4)
                .sum();
            assert_eq!(plan.scratch_bytes(), retained);
            assert_eq!(
                plan.charged_work(),
                plan.passes()
                    .iter()
                    .map(|pass| u64::from(pass.groups) * 64)
                    .sum::<u64>()
            );
            if plan.passes().is_empty() {
                assert_eq!(plan.private_bytes(), 0);
                assert_eq!(plan.private_resources(), 0);
            } else {
                let fill_only = plan.passes()[0].kind == PassKind::Fill;
                assert_eq!(
                    plan.private_bytes(),
                    retained + if fill_only { 8 } else { 24 } + u64::from(plan.output_length()) * 4
                );
                assert_eq!(
                    plan.private_resources(),
                    plan.resources().len() as u32 + if fill_only { 1 } else { 2 }
                );
            }
        }
    }
}

#[test]
fn reduction_final_pass_writes_public_scalar_without_finalize_copy() {
    for length in LENGTHS {
        let artifact =
            emit_fixture(CollectiveOperation::Reduce, length, &Limits::default()).unwrap();
        let plan = artifact.plan();
        assert_eq!(plan.output_length(), 1);
        assert_eq!(plan.passes().last().unwrap().output, 1);
        let mut expected = 1;
        let mut remaining = length;
        while remaining > 64 {
            expected += 1;
            remaining = remaining.div_ceil(64);
        }
        assert_eq!(plan.passes().len(), expected);
        assert_eq!(plan.resources().len(), expected + 1);
        assert_eq!(
            plan.passes()[0].kind,
            if length == 0 {
                PassKind::Fill
            } else {
                PassKind::Reduce
            }
        );
    }
}

#[test]
fn scan_uses_no_top_totals_and_propagates_offsets_in_reverse_level_order() {
    let artifact = emit_fixture(CollectiveOperation::Scan, 4097, &Limits::default()).unwrap();
    let plan = artifact.plan();
    assert_eq!(
        plan.passes()
            .iter()
            .map(|pass| pass.kind)
            .collect::<Vec<_>>(),
        [
            PassKind::Scan,
            PassKind::Scan,
            PassKind::ScanTop,
            PassKind::Offset,
            PassKind::Offset
        ]
    );
    assert_eq!(
        plan.resources()
            .iter()
            .map(|resource| resource.elements)
            .collect::<Vec<_>>(),
        [4097, 4097, 65, 65, 2, 2]
    );
    assert_eq!(plan.passes()[3].dependencies, [1, 2]);
    assert_eq!(plan.passes()[4].dependencies, [0, 3]);
    assert_eq!(plan.scratch_bytes(), (65 + 65 + 2 + 2) * 4);
    let single = emit_fixture(CollectiveOperation::Scan, 1, &Limits::default()).unwrap();
    assert_eq!(single.plan().resources().len(), 2);
    assert_eq!(single.plan().scratch_bytes(), 0);
    assert_eq!(single.plan().passes()[0].kind, PassKind::ScanTop);
    let empty = emit_fixture(CollectiveOperation::Scan, 0, &Limits::default()).unwrap();
    assert!(empty.plan().passes().is_empty());
    assert!(
        empty
            .plan()
            .resources()
            .iter()
            .all(|resource| resource.first_pass.is_none() && resource.last_pass.is_none())
    );
}

#[test]
fn checked_host_witness_does_not_admit_other_tensor_programs() {
    let mut cases = Vec::new();
    let mut program = raw(CollectiveOperation::Reduce, 3);
    program.steps.clear();
    cases.push(program);
    let mut program = raw(CollectiveOperation::Reduce, 3);
    let mut extra = program.tensors[0].clone();
    extra.identity = 7;
    program.tensors.push(extra);
    cases.push(program);
    let mut program = raw(CollectiveOperation::Reduce, 3);
    program.tensors[0].access = Access::InOut;
    cases.push(program);
    let mut program = raw(CollectiveOperation::Reduce, 3);
    for tensor in &mut program.tensors {
        tensor.offset = 1;
        tensor.storage_elements += 1;
    }
    cases.push(program);
    let mut program = raw(CollectiveOperation::Reduce, 3);
    program.tensors[0].strides = vec![2];
    program.tensors[0].storage_elements = 5;
    cases.push(program);
    let mut program = raw(CollectiveOperation::Reduce, 3);
    program.tensors[0].shape = host::Shape::new(&[1, 3]).unwrap();
    program.tensors[0].strides = vec![3, 1];
    program.steps[0].operation = Operation::Reduce {
        input: 0,
        output: 1,
        axis: 1,
        kind: Reduction::ModuloAdd,
    };
    cases.push(program);
    let mut program = raw(CollectiveOperation::Scan, 3);
    for tensor in &mut program.tensors {
        tensor.element = GpuType::F32;
    }
    program.steps[0].operation = Operation::ExclusiveScan {
        input: 0,
        output: 1,
        axis: 0,
        kind: Scan::Sum,
    };
    cases.push(program);
    let mut program = raw(CollectiveOperation::Scan, 3);
    program.steps[0].operation = Operation::Reduce {
        input: 0,
        output: 1,
        axis: 0,
        kind: Reduction::ModuloAdd,
    };
    program.tensors[0].shape = host::Shape::new(&[1]).unwrap();
    program.tensors[0].storage_elements = 1;
    program.tensors[1].shape = host::Shape::new(&[1]).unwrap();
    program.tensors[1].storage_elements = 1;
    program.tensors.swap(0, 1);
    program.steps[0].operation = Operation::Reduce {
        input: 1,
        output: 0,
        axis: 0,
        kind: Reduction::ModuloAdd,
    };
    cases.push(program);
    for program in cases {
        assert!(dag::emit(&check(program), &Limits::default()).is_err());
    }
}

#[test]
fn all_plan_caps_narrow_without_changing_successful_package_identity() {
    let program = fixture_program(CollectiveOperation::Scan, 65).unwrap();
    let artifact = dag::emit(&program, &Limits::default()).unwrap();
    let plan = artifact.plan();
    let failures = [
        Limits {
            max_logical_length: 64,
            ..Limits::default()
        },
        Limits {
            max_workgroup_storage_bytes: 255,
            ..Limits::default()
        },
        Limits {
            max_storage_binding_bytes: 259,
            ..Limits::default()
        },
        Limits {
            max_workgroups_per_dimension: 1,
            ..Limits::default()
        },
        Limits {
            max_passes: 2,
            ..Limits::default()
        },
        Limits {
            max_resources: 3,
            ..Limits::default()
        },
        Limits {
            max_work: plan.charged_work() - 1,
            ..Limits::default()
        },
        Limits {
            max_scratch_bytes: plan.scratch_bytes() - 1,
            ..Limits::default()
        },
        Limits {
            max_private_bytes: plan.private_bytes() - 1,
            ..Limits::default()
        },
        Limits {
            max_total_bytes: plan.total_bytes() - 1,
            ..Limits::default()
        },
        Limits {
            max_artifact_bytes: artifact.package_bytes().len() - 1,
            ..Limits::default()
        },
    ];
    for limits in failures {
        assert!(dag::emit(&program, &limits).is_err());
    }
    let limits = Limits {
        max_logical_length: 65,
        max_workgroup_storage_bytes: 256,
        max_storage_binding_bytes: 260,
        max_workgroups_per_dimension: 2,
        max_passes: plan.passes().len(),
        max_resources: plan.resources().len(),
        max_work: plan.charged_work(),
        max_scratch_bytes: plan.scratch_bytes(),
        max_private_bytes: plan.private_bytes(),
        max_total_bytes: plan.total_bytes(),
        max_artifact_bytes: artifact.package_bytes().len(),
    };
    let narrowed = dag::emit(&program, &limits).unwrap();
    assert_eq!(narrowed.package_bytes(), artifact.package_bytes());
    assert_eq!(narrowed.sha256(), artifact.sha256());
}

#[test]
fn launch_descriptors_validate_empty_and_nonempty_and_charge_full_retained_peak() {
    for length in [0, 65] {
        let program = fixture_program(CollectiveOperation::Scan, length).unwrap();
        let valid = bindings(&program);
        for index in 0..2 {
            let mut bad = valid.clone();
            bad[index].initialized = false;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &bad,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
            let mut bad = valid.clone();
            bad[index].element_count += 1;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &bad,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
            let mut bad = valid.clone();
            bad[index].byte_offset = u64::MAX;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &bad,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
            let mut bad = valid.clone();
            bad[index].element_count = u64::MAX;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &bad,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
        }
        let mut alias = valid.clone();
        alias[1].identity = alias[0].identity;
        assert!(
            gpu::plan_collective_dag(
                &program,
                &alias,
                &LaunchLimits::default(),
                &Limits::default()
            )
            .is_err()
        );
        for alignment in [0, 3] {
            let launch = LaunchLimits {
                min_storage_offset_alignment: alignment,
                ..LaunchLimits::default()
            };
            assert!(
                gpu::plan_collective_dag(&program, &valid, &launch, &Limits::default()).is_err()
            );
        }
        for index in 0..2 {
            let mut padded = valid.clone();
            padded[index].byte_offset = 256;
            padded[index].byte_length += 256;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &padded,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
            let mut oversized = valid.clone();
            oversized[index].byte_length += 4;
            assert!(
                gpu::plan_collective_dag(
                    &program,
                    &oversized,
                    &LaunchLimits::default(),
                    &Limits::default()
                )
                .is_err()
            );
        }
        let plan = gpu::plan_collective_dag(
            &program,
            &valid,
            &LaunchLimits::default(),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            plan.total_bytes(),
            valid.iter().map(|binding| binding.byte_length).sum::<u64>() + plan.private_bytes()
        );
        if plan.total_bytes() > 0 {
            let launch = LaunchLimits {
                max_total_bytes: plan.total_bytes() - 1,
                ..LaunchLimits::default()
            };
            assert!(
                gpu::plan_collective_dag(&program, &valid, &launch, &Limits::default()).is_err()
            );
        }
    }
}

#[test]
fn granted_dispatch_boundary_and_fill_only_private_buffers_are_exact() {
    let launch = LaunchLimits {
        max_workgroups_per_dimension: 1,
        ..LaunchLimits::default()
    };
    for operation in [CollectiveOperation::Reduce, CollectiveOperation::Scan] {
        for length in [64, 65] {
            let program = fixture_program(operation, length).unwrap();
            let result = gpu::plan_collective_dag(
                &program,
                &bindings(&program),
                &launch,
                &Limits::default(),
            );
            assert_eq!(result.is_ok(), length == 64);
        }
    }
    let empty = fixture_program(CollectiveOperation::Reduce, 0).unwrap();
    let launch = LaunchLimits {
        max_buffer_bytes: 4,
        max_total_bytes: 16,
        ..LaunchLimits::default()
    };
    let plan =
        gpu::plan_collective_dag(&empty, &bindings(&empty), &launch, &Limits::default()).unwrap();
    assert_eq!(plan.private_bytes(), 12);
    assert_eq!(plan.private_resources(), 3);
    assert_eq!(plan.total_bytes(), 16);
    assert_eq!(plan.charged_work(), 64);
    let launch = LaunchLimits {
        max_buffer_bytes: 3,
        ..launch
    };
    assert!(
        gpu::plan_collective_dag(&empty, &bindings(&empty), &launch, &Limits::default()).is_err()
    );
}

#[test]
fn sentinel_only_fault_metadata_never_invents_integer_faults() {
    for operation in [CollectiveOperation::Reduce, CollectiveOperation::Scan] {
        for length in [0, 1, 4097] {
            let artifact = emit_fixture(operation, length, &Limits::default()).unwrap();
            assert_eq!(artifact.plan().fault_key_count(), 0);
            assert!(artifact.plan().decode_fault(u32::MAX).is_ok());
            for key in [0, 1, u32::MAX - 1] {
                assert!(artifact.plan().decode_fault(key).is_err());
            }
            let package: serde_json::Value =
                serde_json::from_slice(artifact.package_bytes()).unwrap();
            let protocol = &package["reflection"]["faultProtocol"];
            assert_eq!(
                protocol["sites"].as_array().unwrap().len(),
                artifact.plan().fault_key_count() as usize
            );
            assert_eq!(protocol["keyCount"].as_u64(), Some(0));
        }
    }
}
