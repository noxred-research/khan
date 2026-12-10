use khan::gpu::{Access, GpuType};
use khan::gpu_collective_wgsl::{Limits, emit};
use khan::gpu_collectives::{
    self as host, Guard, Operation, Program, Reduction, Shape, Step, TensorDesc, TileShape,
};
use khan::source::Span;

fn program(length: u64) -> Program {
    Program {
        tensors: (0..4)
            .map(|i| {
                TensorDesc::contiguous(
                    i + 1,
                    GpuType::U32,
                    if i < 2 { Access::Read } else { Access::InOut },
                    Shape::new(&[length]).unwrap(),
                    true,
                )
            })
            .collect(),
        steps: vec![Step {
            operation: Operation::WorkgroupReduce {
                input: 0,
                valid: 1,
                output: 2,
                output_valid: 3,
                width: 64,
                kind: Reduction::ModuloAdd,
            },
            tile: TileShape::new(&[64]).unwrap(),
            guard: Guard::Bounds,
            span: Span::default(),
        }],
    }
}
fn check(p: Program) -> host::CheckedProgram {
    host::verify(p, &host::Limits::default()).unwrap()
}

#[test]
fn cpu_witness_does_not_grant_other_target_operations_or_layouts() {
    let mut cases = Vec::new();
    cases.push(program(65));
    for element in [GpuType::I32, GpuType::F32] {
        let mut p = program(3);
        p.tensors[0].element = element;
        p.tensors[2].element = element;
        if element == GpuType::F32
            && let Operation::WorkgroupReduce { kind, .. } = &mut p.steps[0].operation
        {
            *kind = Reduction::Sum;
        }
        cases.push(p);
    }
    let mut p = program(3);
    p.steps.clear();
    cases.push(p);
    let mut p = program(3);
    let mut extra = p.tensors[0].clone();
    extra.identity = 5;
    p.tensors.push(extra);
    cases.push(p);
    let mut p = program(3);
    if let Operation::WorkgroupReduce { width, .. } = &mut p.steps[0].operation {
        *width = 32;
    }
    p.steps[0].tile = TileShape::new(&[32]).unwrap();
    cases.push(p);
    let mut p = program(3);
    p.steps[0].tile = TileShape::new(&[8, 8]).unwrap();
    cases.push(p);
    let mut p = program(3);
    p.steps[0].operation = Operation::WorkgroupScan {
        input: 0,
        valid: 1,
        output: 2,
        output_valid: 3,
        width: 64,
        kind: host::Scan::ModuloAdd,
    };
    cases.push(p);
    let mut p = program(3);
    p.tensors[0].access = Access::InOut;
    cases.push(p);
    let mut p = program(3);
    p.tensors[1].identity = p.tensors[0].identity;
    cases.push(p);
    let mut p = program(3);
    for tensor in &mut p.tensors {
        tensor.offset = 1;
        tensor.storage_elements = 4;
    }
    cases.push(p);
    let mut p = program(3);
    for tensor in &mut p.tensors {
        tensor.strides = vec![2];
        tensor.storage_elements = 5;
    }
    cases.push(p);
    let mut p = program(3);
    p.tensors.swap(0, 1);
    p.steps[0].operation = Operation::WorkgroupReduce {
        input: 1,
        valid: 0,
        output: 2,
        output_valid: 3,
        width: 64,
        kind: Reduction::ModuloAdd,
    };
    cases.push(p);
    for p in cases {
        assert!(emit(&check(p), &Limits::default()).is_err());
    }
}

#[test]
fn target_limits_reject_before_artifact_authority_including_zero_extent() {
    let p = check(program(3));
    for limits in [
        Limits {
            max_logical_length: 2,
            ..Limits::default()
        },
        Limits {
            max_workgroup_storage_bytes: 511,
            ..Limits::default()
        },
        Limits {
            max_storage_binding_bytes: 11,
            ..Limits::default()
        },
        Limits {
            max_artifact_bytes: 1,
            ..Limits::default()
        },
    ] {
        assert!(emit(&p, &limits).is_err());
    }
    let empty = check(program(0));
    assert!(
        emit(
            &empty,
            &Limits {
                max_workgroup_storage_bytes: 511,
                ..Limits::default()
            }
        )
        .is_err()
    );
    let mut varying = program(3);
    varying.steps[0].guard = Guard::Varying;
    assert!(host::verify(varying, &host::Limits::default()).is_err());
    let mut uninitialized = program(0);
    uninitialized.tensors[0].initialized = false;
    assert!(host::verify(uninitialized, &host::Limits::default()).is_err());
}
