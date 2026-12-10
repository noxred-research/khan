#[path = "common/pinned_tools.rs"]
mod pinned_tools;
use khan::Span;
use khan::gpu::{
    self, Access, BinaryOp, BindingDescriptor, GpuLimits, GpuType, KernelIr, LaunchLimits,
    NumericMode, Operation, OperationKind, Parameter, ParameterKind, Scalar, Schedule, StorageData,
    Uniformity,
};
use std::{fs, process::Command};

const SAXPY: &str = include_str!("../examples/saxpy.kh");
const RELU: &str = "kernel relu(in x Buffer<f32>, inout y Buffer<f32>){y gpu.index 0f32 x gpu.index gpu.load dup 0f32 > select gpu.store}";
fn checked(source: &str) -> gpu::CheckedKernel {
    gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap()
}

#[test]
fn source_compiler_emits_general_checked_ir_and_private_deterministic_artifacts() {
    let kernel = checked(SAXPY);
    assert_eq!(kernel.ir().name, "saxpy");
    assert!(kernel.uniformity().contains(&Some(Uniformity::Uniform)));
    assert!(
        kernel
            .uniformity()
            .contains(&Some(Uniformity::InvocationVarying))
    );
    let artifact = gpu::emit(&kernel, "private/\"shader\"\n\u{1}.kh").unwrap();
    assert!(artifact.wgsl.contains("@workgroup_size(64, 1, 1)"));
    assert!(artifact.wgsl.contains("@align(16) length: u32"));
    assert!(artifact.wgsl.contains("var<storage, read> b0: array<f32>"));
    assert!(
        artifact
            .wgsl
            .contains("var<storage, read_write> b1: array<f32>")
    );
    let logical = artifact.wgsl.find("i >= params.length").unwrap();
    let physical = artifact.wgsl.find("i >= arrayLength(&b0)").unwrap();
    let load = artifact.wgsl.find("= b0[").unwrap();
    assert!(logical < physical && physical < load);
    assert!(artifact.wgsl.contains("_ = atomicMin(&fault, i)"));
    assert!(
        artifact
            .reflection
            .contains("\"abiVersion\":\"elementwise-wgsl-0\"")
    );
    assert!(artifact.reflection.contains("\"faultCode\":\"R005\""));
    assert!(
        artifact
            .reflection
            .contains("\"completion\":\"queue-and-fault-readback\"")
    );
    assert!(
        artifact
            .reflection
            .contains("\"maxStorageBuffersPerShaderStage\":3")
    );
    assert!(
        artifact
            .reflection
            .contains("\"dispatchContract\":{\"dimensions\":1,\"workgroupsY\":1,\"workgroupsZ\":1")
    );
    assert!(
        artifact
            .private_source_map
            .contains("\"visibility\":\"private\"")
    );
    assert!(
        artifact
            .private_source_map
            .contains("private/\\\"shader\\\"\\n\\u0001.kh")
    );
    assert_eq!(
        artifact.build_id,
        gpu::emit(&checked(SAXPY), "other-private-name")
            .unwrap()
            .build_id
    );
    assert_ne!(
        artifact.build_id,
        gpu::emit(
            &checked(&format!("# different source span\n{SAXPY}")),
            "same"
        )
        .unwrap()
        .build_id
    );
    assert_ne!(
        artifact.wgsl,
        gpu::emit(&checked(RELU), "relu").unwrap().wgsl
    );
}

#[test]
fn scalar_layout_packs_little_endian_bool_wire_type_and_zero_padding() {
    let kernel = checked(
        "kernel packed(inout y Buffer<f32>, a f32, b i32, c u32, d bool, e f32){y gpu.index a gpu.store}",
    );
    let values = [
        Scalar::F32(1.25),
        Scalar::I32(i32::MIN),
        Scalar::U32(u32::MAX),
        Scalar::Bool(true),
        Scalar::F32(-0.0),
    ];
    let packed = kernel.pack_parameters(17, &values).unwrap();
    assert_eq!(packed.len(), 32);
    assert_eq!(&packed[..4], &17u32.to_le_bytes());
    assert_eq!(&packed[4..8], &1.25f32.to_bits().to_le_bytes());
    assert_eq!(&packed[8..12], &i32::MIN.to_le_bytes());
    assert_eq!(&packed[12..16], &u32::MAX.to_le_bytes());
    assert_eq!(&packed[16..20], &1u32.to_le_bytes());
    assert_eq!(&packed[20..24], &(-0.0f32).to_bits().to_le_bytes());
    assert_eq!(&packed[24..], &[0; 8]);
    let (_, decoded) = kernel.unpack_parameters(&packed).unwrap();
    assert_eq!(decoded[0], values[0]);
    assert!(matches!(decoded[4],Scalar::F32(v) if v.to_bits()==(-0.0f32).to_bits()));
    assert!(
        gpu::emit(&kernel, "private")
            .unwrap()
            .reflection
            .contains("\"type\":\"bool\",\"wireType\":\"u32\",\"offset\":16")
    );
    let mut invalid = packed.clone();
    invalid[16] = 2;
    assert!(kernel.unpack_parameters(&invalid).is_err());
    invalid = packed.clone();
    invalid[31] = 1;
    assert!(kernel.unpack_parameters(&invalid).is_err());
    assert!(kernel.pack_parameters(1, &values[..4]).is_err());
    let mut nonfinite = values;
    nonfinite[0] = Scalar::F32(f32::INFINITY);
    assert!(kernel.pack_parameters(1, &nonfinite).is_err());
}

#[test]
fn source_type_access_and_target_legality_errors_are_rejected_before_emission() {
    let cases = [
        (
            "kernel k(inout y Buffer<i64>){y gpu.index 1i32 gpu.store}",
            "E0503",
        ),
        (
            "kernel k(inout y Buffer<f32>, a f64){y gpu.index 0f32 gpu.store}",
            "E0503",
        ),
        (
            "kernel k(out y Buffer<f32>){y gpu.index 0f32 gpu.store}",
            "E0503",
        ),
        (
            "kernel k(inout y Buffer<f32>){y 0u32 0f32 gpu.store}",
            "E0503",
        ),
        (
            "kernel k(in x Buffer<f32>,inout y Buffer<f32>){x gpu.index 0f32 gpu.store}",
            "E0501",
        ),
        (
            "kernel k(inout y Buffer<i32>){y gpu.index 1i32 2i32 + gpu.store}",
            "E0503",
        ),
        (
            "kernel k(inout y Buffer<f32>){y gpu.index 1i32 gpu.store}",
            "E0501",
        ),
        (
            "kernel k(inout y Buffer<f32>){gpu.subgroup.shuffle}",
            "E0503",
        ),
        (
            "kernel k(inout y Buffer<f32>){gpu.workgroup.barrier}",
            "E0503",
        ),
        ("kernel k(inout y Buffer<f32>){buffer.new}", "E0503"),
        ("kernel k(inout y Buffer<f32>){k}", "E0503"),
        (
            "kernel k(inout y Buffer<f32>){y gpu.index 0f32 gpu.store 1u32}",
            "E0501",
        ),
        (
            "kernel k(inout y Buffer<f32>){y gpu.index 1 gpu.store}",
            "E0503",
        ),
        (
            "kernel k(inout y Buffer<f32>){y gpu.index 1e39f32 gpu.store}",
            "E0501",
        ),
    ];
    for (source, code) in cases {
        let error = gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap_err();
        assert_eq!(error.code, code, "{source}: {error}");
    }
    let strict = GpuLimits {
        numeric_mode: NumericMode::Strict,
        ..GpuLimits::default()
    };
    assert_eq!(
        gpu::compile(SAXPY, &strict, &Schedule::default())
            .unwrap_err()
            .code,
        "E0503"
    );
}

#[test]
fn mutable_constructed_ir_never_bypasses_ssa_and_target_checks() {
    let kernel = checked(SAXPY);
    let mut ir = kernel.ir().clone();
    let load = ir
        .operations
        .iter()
        .position(|v| matches!(v.kind, OperationKind::Load { .. }))
        .unwrap();
    ir.operations[load].kind = OperationKind::Load {
        binding: 0,
        index: load,
    };
    assert_eq!(
        gpu::verify(ir, &GpuLimits::default(), &Schedule::default())
            .unwrap_err()
            .code,
        "E0501"
    );
    let mut ir = kernel.ir().clone();
    ir.operations[0].kind = OperationKind::Unsupported("cuda.inline_asm".into());
    assert_eq!(
        gpu::verify(ir, &GpuLimits::default(), &Schedule::default())
            .unwrap_err()
            .code,
        "E0503"
    );
    let mut ir = kernel.ir().clone();
    ir.parameters[1].kind = ParameterKind::Storage {
        element: GpuType::Bool,
        access: Access::InOut,
    };
    assert!(gpu::verify(ir, &GpuLimits::default(), &Schedule::default()).is_err());
    let mut ir = kernel.ir().clone();
    ir.parameters[0].name = String::new();
    assert!(gpu::verify(ir, &GpuLimits::default(), &Schedule::default()).is_err());
    let forged = KernelIr {
        name: "forged".into(),
        parameters: vec![Parameter {
            name: "y".into(),
            kind: ParameterKind::Storage {
                element: GpuType::U32,
                access: Access::InOut,
            },
            span: Span::default(),
        }],
        operations: vec![
            Operation {
                kind: OperationKind::Constant(Scalar::U32(0)),
                span: Span::default(),
            },
            Operation {
                kind: OperationKind::Store {
                    binding: 0,
                    index: 0,
                    value: 0,
                },
                span: Span::default(),
            },
        ],
        source_bytes: 0,
    };
    assert_eq!(
        gpu::verify(forged, &GpuLimits::default(), &Schedule::default())
            .unwrap_err()
            .code,
        "E0503"
    );
    let _ = BinaryOp::WrapAdd;
}

#[test]
fn budgets_and_schedule_are_checked_and_names_cannot_inject_wgsl() {
    for workgroup_size in [0, 257, u32::MAX] {
        assert_eq!(
            gpu::compile(SAXPY, &GpuLimits::default(), &Schedule { workgroup_size })
                .unwrap_err()
                .code,
            "E0502"
        );
    }
    let tiny = GpuLimits {
        max_instructions: 1,
        ..GpuLimits::default()
    };
    assert_eq!(
        gpu::compile(SAXPY, &tiny, &Schedule::default())
            .unwrap_err()
            .code,
        "E0502"
    );
    let tiny = GpuLimits {
        max_artifact_bytes: 16,
        ..GpuLimits::default()
    };
    assert_eq!(
        gpu::emit(
            &gpu::compile(SAXPY, &tiny, &Schedule::default()).unwrap(),
            "p"
        )
        .unwrap_err()
        .code,
        "E0502"
    );
    let keyword = checked(
        "kernel array(in vec2 Buffer<f32>,inout var Buffer<f32>){var gpu.index vec2 gpu.index gpu.load gpu.store}",
    );
    let text = gpu::emit(&keyword, "p").unwrap().wgsl;
    assert!(text.contains("fn khan_kernel_6172726179("));
    assert!(!text.contains("var<storage, read> vec2"));
}

fn descriptors(n: u64) -> Vec<BindingDescriptor> {
    (0..2)
        .map(|identity| BindingDescriptor {
            identity,
            element_count: n,
            byte_length: n * 4,
            byte_offset: 0,
            initialized: true,
        })
        .collect()
}
#[test]
fn launch_validation_rejects_aliases_overflow_alignment_and_short_storage_without_allocation() {
    let kernel = checked(SAXPY);
    let limits = LaunchLimits::default();
    assert_eq!(
        gpu::plan_dispatch(&kernel, 65, &descriptors(65), &limits)
            .unwrap()
            .unwrap()
            .dimensions(),
        [2, 1, 1]
    );
    assert!(
        gpu::plan_dispatch(&kernel, 0, &descriptors(0), &limits)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        gpu::plan_dispatch(&kernel, 65, &descriptors(65), &limits)
            .unwrap()
            .unwrap()
            .workgroups,
        2
    );
    let mut alias = descriptors(2);
    alias[1].identity = alias[0].identity;
    assert!(gpu::plan_dispatch(&kernel, 2, &alias, &limits).is_err());
    let mut overflow = descriptors(2);
    overflow[0].element_count = u64::MAX;
    assert!(gpu::plan_dispatch(&kernel, 2, &overflow, &limits).is_err());
    let mut short = descriptors(2);
    short[0].byte_length = 4;
    assert!(gpu::plan_dispatch(&kernel, 2, &short, &limits).is_err());
    let mut offset = descriptors(2);
    offset[0].byte_offset = 4;
    offset[0].byte_length = 12;
    assert!(gpu::plan_dispatch(&kernel, 2, &offset, &limits).is_err());
    let mut uninitialized = descriptors(2);
    uninitialized[1].initialized = false;
    assert!(gpu::plan_dispatch(&kernel, 2, &uninitialized, &limits).is_err());
    let small = LaunchLimits {
        max_workgroups_per_dimension: 1,
        ..limits.clone()
    };
    assert!(gpu::plan_dispatch(&kernel, 65, &descriptors(65), &small).is_err());
    let small = LaunchLimits {
        max_total_bytes: 20,
        ..limits
    };
    assert!(gpu::plan_dispatch(&kernel, 1, &descriptors(1), &small).is_err());
}

#[test]
fn independent_cpu_algorithm_cases_cover_ragged_sizes_integer_wrap_and_select() {
    let kernel = checked(SAXPY);
    let relu = checked(RELU);
    for length in [0, 1, 2, 63, 64, 65, 127, 129] {
        let x: Vec<_> = (0..length).map(|i| i as f32 - 3.5).collect();
        let y: Vec<_> = (0..length).map(|i| i as f32 * 0.25).collect();
        let expected: Vec<_> = x.iter().zip(&y).map(|(x, y)| 2.0 * x + y).collect();
        let values = gpu::evaluate(
            &kernel,
            length,
            &[Scalar::F32(2.0)],
            vec![StorageData::F32(x.clone()), StorageData::F32(y)],
        )
        .unwrap();
        assert_eq!(values[1], StorageData::F32(expected));
        let expected: Vec<_> = x.iter().map(|x| if *x > 0.0 { *x } else { 0.0 }).collect();
        let values = gpu::evaluate(
            &relu,
            length,
            &[],
            vec![
                StorageData::F32(x),
                StorageData::F32(vec![99.0; length as usize]),
            ],
        )
        .unwrap();
        assert_eq!(values[1], StorageData::F32(expected));
    }
    let unsigned = checked(
        "kernel add(in x Buffer<u32>,inout y Buffer<u32>){y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
    );
    assert_eq!(
        gpu::evaluate(
            &unsigned,
            2,
            &[],
            vec![
                StorageData::U32(vec![u32::MAX, 7]),
                StorageData::U32(vec![0; 2])
            ]
        )
        .unwrap()[1],
        StorageData::U32(vec![0, 8])
    );
    let signed = checked(
        "kernel add(in x Buffer<i32>,inout y Buffer<i32>){y gpu.index x gpu.index gpu.load 1i32 gpu.add.wrap gpu.store}",
    );
    assert_eq!(
        gpu::evaluate(
            &signed,
            2,
            &[],
            vec![
                StorageData::I32(vec![i32::MAX, -2]),
                StorageData::I32(vec![0; 2])
            ]
        )
        .unwrap()[1],
        StorageData::I32(vec![i32::MIN, -1])
    );
    assert_eq!(
        gpu::evaluate(
            &kernel,
            2,
            &[Scalar::F32(1.0)],
            vec![StorageData::F32(vec![1.0]), StorageData::F32(vec![0.0; 2])]
        )
        .unwrap_err()
        .code,
        "R005"
    );
    assert_eq!(
        gpu::evaluate(
            &kernel,
            1,
            &[Scalar::F32(2.0)],
            vec![
                StorageData::F32(vec![f32::MAX]),
                StorageData::F32(vec![0.0])
            ]
        )
        .unwrap_err()
        .code,
        "E0505"
    );
}

#[test]
fn reference_work_fuel_is_preflighted_and_has_an_exact_small_boundary() {
    let source = checked(SAXPY);
    assert_eq!(source.ir().operations.len(), 9);
    // 2 lanes * (2*9 instructions/reset units + 2 input scans), plus
    // 9 scratch initialization + 2 binding checks + 1 parameter = 52.
    let limits = GpuLimits {
        max_reference_steps: 52,
        ..GpuLimits::default()
    };
    let kernel = gpu::compile(SAXPY, &limits, &Schedule::default()).unwrap();
    let inputs = vec![
        StorageData::F32(vec![1.0, 2.0]),
        StorageData::F32(vec![3.0, 4.0]),
    ];
    assert_eq!(
        gpu::evaluate(&kernel, 2, &[Scalar::F32(2.0)], inputs.clone()).unwrap()[1],
        StorageData::F32(vec![5.0, 8.0])
    );
    let limits = GpuLimits {
        max_reference_steps: 51,
        ..GpuLimits::default()
    };
    let kernel = gpu::compile(SAXPY, &limits, &Schedule::default()).unwrap();
    assert_eq!(
        gpu::evaluate(&kernel, 2, &[Scalar::F32(2.0)], inputs.clone())
            .unwrap_err()
            .code,
        "E0502"
    );
    assert_eq!(inputs[1], StorageData::F32(vec![3.0, 4.0]));
    // Fuel denial precedes all element scans/accesses; no huge allocation is needed.
    let error = gpu::evaluate(
        &source,
        1_000_000,
        &[Scalar::F32(2.0)],
        vec![StorageData::F32(vec![]), StorageData::F32(vec![])],
    )
    .unwrap_err();
    assert_eq!(error.code, "E0502");
    assert!(error.message.contains("work budget"));
}

#[test]
fn actual_json_consumer_resolves_each_private_mapping_to_its_generated_statement() {
    for source in [SAXPY, RELU] {
        let kernel = checked(source);
        let artifact = gpu::emit(&kernel, "private-map.kh").unwrap();
        let value_flags = format!(
            "[{}]",
            kernel
                .value_types()
                .iter()
                .map(|ty| ty.is_some().to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let result=Command::new("node").args(["--input-type=module","-e",r#"
import assert from 'node:assert/strict';
const map=JSON.parse(process.argv[1]), lines=process.argv[2].split('\n'), flags=JSON.parse(process.argv[3]), source=process.argv[4];
assert.equal(map.visibility,'private'); assert.equal(map.mappings.length,flags.length);
for (const [id,entry] of map.mappings.entries()) {
 const statement=lines[entry.generatedLine-1].trim();
 if (flags[id]) assert.ok(statement.startsWith('let v'+id+': '));
 else assert.match(statement,/^b\d+\[v\d+\] = v\d+;$/);
 assert.ok(entry.sourceStart>=0 && entry.sourceEnd>entry.sourceStart && entry.sourceEnd<=source.length);
 assert.ok(source.slice(entry.sourceStart,entry.sourceEnd).length>0);
 if(id) assert.equal(entry.generatedLine,map.mappings[id-1].generatedLine+1);
}
"#]).arg(&artifact.private_source_map).arg(&artifact.wgsl).arg(value_flags).arg(source).output().unwrap();
        assert!(result.status.success(), "{result:?}");
    }
}

#[test]
#[ignore = "local emission work measurement; timing is reported and never a flaky unit gate"]
fn report_large_emission_work_scaling() {
    for repetitions in [100, 500, 1500] {
        let source = format!(
            "kernel large(inout y Buffer<f32>,a f32){{y gpu.index a {}gpu.store}}",
            "1f32 + ".repeat(repetitions)
        );
        let kernel = checked(&source);
        let start = std::time::Instant::now();
        let mut bytes = 0;
        for _ in 0..20 {
            bytes = gpu::emit(&kernel, "private-large.kh").unwrap().wgsl.len();
        }
        eprintln!(
            "WGSL emission: {} instructions, {bytes} WGSL bytes, 20 repetitions in {:?}",
            kernel.ir().operations.len(),
            start.elapsed()
        );
    }
}

#[test]
#[ignore = "requires the installed Naga CLI pinned in ci/policy.json; explicit offline validation is not browser/driver qualification"]
fn actual_offline_naga_validates_general_emitted_kernels_and_private_maps() {
    let version = Command::new("naga")
        .arg("--version")
        .output()
        .expect("Naga executable unavailable");
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        pinned_tools::pinned_naga_version()
    );
    let dir = std::env::temp_dir().join(format!("khan-gpu-naga-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let sources = [
        SAXPY,
        RELU,
        "kernel add(in x Buffer<u32>,inout y Buffer<u32>){y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
        "kernel signed(in x Buffer<i32>,inout y Buffer<i32>){y gpu.index x gpu.index gpu.load -1i32 gpu.mul.wrap gpu.store}",
        "kernel choice(inout y Buffer<f32>,flag bool,a f32,b f32){y gpu.index a b flag select gpu.store}",
        "kernel array(in vec2 Buffer<f32>,inout var Buffer<f32>){var gpu.index vec2 gpu.index gpu.load gpu.store}",
        "kernel min_i32(inout y Buffer<i32>){y gpu.index -2147483648i32 gpu.store}",
        "kernel max_u32(inout y Buffer<u32>){y gpu.index 4294967295u32 gpu.store}",
        "kernel max_f32(inout y Buffer<f32>){y gpu.index 3.402823466e38f32 gpu.store}",
        "kernel tiny_f32(inout y Buffer<f32>){y gpu.index 1e-45f32 gpu.store}",
        "kernel negative_zero(inout y Buffer<f32>){y gpu.index -0.0f32 gpu.store}",
    ];
    assert_eq!(sources.len(), 11);
    let mut validated = 0;
    for (i, source) in sources.iter().enumerate() {
        for size in [1, 64, 256] {
            let kernel = gpu::compile(
                source,
                &GpuLimits::default(),
                &Schedule {
                    workgroup_size: size,
                },
            )
            .unwrap();
            let artifact = gpu::emit(&kernel, "private/test.kh").unwrap();
            let path = dir.join(format!("shader-{i}-{size}.wgsl"));
            fs::write(&path, &artifact.wgsl).unwrap();
            let result = Command::new("naga")
                .args(["--capabilities", "none"])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stderr),
                artifact.wgsl
            );
            validated += 1;
        }
    }
    assert_eq!(validated, 33);
    eprintln!(
        "Actual Naga {} validated {validated} emitted shader/schedule combinations.",
        pinned_tools::pinned_naga_version()
    );
    fs::remove_dir_all(dir).unwrap();
}
