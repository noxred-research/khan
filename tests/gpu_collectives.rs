use khan::gpu::{Access, GpuType, Scalar, StorageData};
use khan::gpu_collectives::*;
use khan::source::Span;

fn shape(extents: &[u64]) -> Shape {
    Shape::new(extents).unwrap()
}
fn desc(id: u64, ty: GpuType, extents: &[u64], output: bool) -> TensorDesc {
    TensorDesc::contiguous(
        id,
        ty,
        if output { Access::InOut } else { Access::Read },
        shape(extents),
        true,
    )
}
fn step(operation: Operation) -> Step {
    Step {
        operation,
        tile: TileShape::new(&[1]).unwrap(),
        guard: Guard::Uniform,
        span: Span::new(17, 29),
    }
}
fn check(tensors: Vec<TensorDesc>, operation: Operation) -> CheckedProgram {
    verify(
        Program {
            tensors,
            steps: vec![step(operation)],
        },
        &Limits::default(),
    )
    .unwrap()
}
fn fs(values: &[f32]) -> StorageData {
    StorageData::F32(values.to_vec())
}
fn us(values: &[u32]) -> StorageData {
    StorageData::U32(values.to_vec())
}
fn floats(data: &StorageData) -> &[f32] {
    let StorageData::F32(values) = data else {
        panic!("expected f32")
    };
    values
}
fn close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (&a, &b) in actual.iter().zip(expected) {
        assert!((a - b).abs() <= 0.00001, "{a} != {b}");
    }
}
fn collective(tensors: Vec<TensorDesc>, operation: Operation, width: u64) -> CheckedProgram {
    let mut s = step(operation);
    s.tile = TileShape::new(&[width]).unwrap();
    s.guard = Guard::Bounds;
    verify(
        Program {
            tensors,
            steps: vec![s],
        },
        &Limits::default(),
    )
    .unwrap()
}

#[test]
fn reductions_and_axis_order() {
    for (kind, expected) in [
        (Reduction::Sum, vec![6., 15.]),
        (Reduction::Max, vec![3., 6.]),
    ] {
        let p = check(
            vec![
                desc(1, GpuType::F32, &[2, 3], false),
                desc(2, GpuType::F32, &[2], true),
            ],
            Operation::Reduce {
                input: 0,
                output: 1,
                axis: 1,
                kind,
            },
        );
        let mut b = vec![fs(&[1., 2., 3., 4., 5., 6.]), fs(&[99., 99.])];
        evaluate(&p, &mut b).unwrap();
        assert_eq!(floats(&b[1]), expected);
    }
    let p = check(
        vec![
            desc(1, GpuType::U32, &[3], false),
            desc(2, GpuType::U32, &[1], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::ModuloAdd,
        },
    );
    let mut b = vec![us(&[u32::MAX, 2, 3]), us(&[9])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[4]));
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 2], false),
            desc(2, GpuType::F32, &[2], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::Sum,
        },
    );
    let mut b = vec![fs(&[1., 2., 3., 4.]), fs(&[9., 9.])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[4., 6.]));
}

#[test]
fn exclusive_scans_float_and_modulo() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 3], false),
            desc(2, GpuType::F32, &[2, 3], true),
        ],
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 1,
            kind: Scan::Sum,
        },
    );
    let mut b = vec![fs(&[1., 2., 3., 4., 5., 6.]), fs(&[9.; 6])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[0., 1., 3., 0., 4., 9.]));
    let p = check(
        vec![
            desc(1, GpuType::U32, &[3], false),
            desc(2, GpuType::U32, &[3], true),
        ],
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        },
    );
    let mut b = vec![us(&[u32::MAX, 2, 3]), us(&[9; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[0, u32::MAX, 1]));
}

#[test]
fn prescribed_scan_checks_upsweep_totals_and_all_selected_inputs() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2], false),
            desc(2, GpuType::F32, &[2], true),
        ],
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::Sum,
        },
    );
    let mut b = vec![fs(&[f32::MAX, f32::MAX]), fs(&[9., 9.])];
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::NonFinite);
    assert_eq!(b[1], fs(&[9., 9.]));
    b[0] = fs(&[1., f32::INFINITY]);
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::NonFinite);
}

#[test]
fn transpose_rank_two_and_padding() {
    let mut out = desc(2, GpuType::U32, &[3, 2], true);
    out.strides = vec![4, 1];
    out.offset = 1;
    out.storage_elements = 11;
    let p = check(
        vec![desc(1, GpuType::U32, &[2, 3], false), out],
        Operation::Transpose {
            input: 0,
            output: 1,
            permutation: vec![1, 0],
        },
    );
    let mut b = vec![us(&[0, 1, 2, 3, 4, 5]), us(&[99; 11])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[99, 0, 3, 99, 99, 1, 4, 99, 99, 2, 5]));
}

#[test]
fn exact_writer_injectivity_accepts_non_mixed_radix_geometry() {
    let mut out = desc(2, GpuType::U32, &[3, 2], true);
    out.strides = vec![2, 3];
    out.storage_elements = 8;
    let p = check(
        vec![desc(1, GpuType::U32, &[2, 3], false), out],
        Operation::Transpose {
            input: 0,
            output: 1,
            permutation: vec![1, 0],
        },
    );
    let mut b = vec![us(&[10, 11, 12, 13, 14, 15]), us(&[99; 8])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[10, 99, 11, 13, 12, 14, 99, 15]));
}

#[test]
fn histogram_and_colliding_modulo_scatter() {
    let p = check(
        vec![
            desc(1, GpuType::U32, &[4], false),
            desc(2, GpuType::U32, &[3], true),
        ],
        Operation::Histogram {
            input: 0,
            output: 1,
        },
    );
    let mut b = vec![us(&[2, 1, 2, 0]), us(&[9; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[1, 1, 2]));
    let p = check(
        vec![
            desc(1, GpuType::U32, &[4], false),
            desc(2, GpuType::U32, &[4], false),
            desc(3, GpuType::U32, &[4], false),
            desc(4, GpuType::U32, &[2], true),
        ],
        Operation::ScatterModuloAdd {
            input: 0,
            indices: 1,
            mask: 2,
            output: 3,
        },
    );
    let mut b = vec![
        us(&[u32::MAX, 2, 5, 7]),
        us(&[0, 0, 1, 999]),
        us(&[1, 1, 1, 0]),
        us(&[9; 2]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[3], us(&[1, 5]));
}

#[test]
fn empty_outputs_still_check_every_scatter_mask_and_selected_index() {
    let p = check(
        vec![
            desc(1, GpuType::U32, &[2], false),
            desc(2, GpuType::U32, &[2], false),
            desc(3, GpuType::U32, &[2], false),
            desc(4, GpuType::U32, &[0], true),
        ],
        Operation::ScatterModuloAdd {
            input: 0,
            indices: 1,
            mask: 2,
            output: 3,
        },
    );
    let mut b = vec![us(&[1, 2]), us(&[999, 999]), us(&[0, 0]), us(&[])];
    evaluate(&p, &mut b).unwrap();
    b[2] = us(&[0, 7]);
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().logical_index, 1);
    b[2] = us(&[0, 1]);
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::IndexOutOfBounds);
}

#[test]
fn empty_reductions_fill_identities_and_max_fault_only_with_destination() {
    let tensors = vec![
        desc(1, GpuType::F32, &[2, 0], false),
        desc(2, GpuType::F32, &[2], true),
    ];
    let p = check(
        tensors.clone(),
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 1,
            kind: Reduction::Sum,
        },
    );
    let mut b = vec![fs(&[]), fs(&[9., 9.])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[0., 0.]));
    let p = check(
        tensors,
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 1,
            kind: Reduction::Max,
        },
    );
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::EmptyMaximum);
    let p = check(
        vec![
            desc(1, GpuType::F32, &[0, 0], false),
            desc(2, GpuType::F32, &[0], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 1,
            kind: Reduction::Max,
        },
    );
    evaluate(&p, &mut [fs(&[]), fs(&[])]).unwrap();
    let p = check(
        vec![
            desc(1, GpuType::U32, &[0], false),
            desc(2, GpuType::U32, &[3], true),
        ],
        Operation::Histogram {
            input: 0,
            output: 1,
        },
    );
    let mut b = vec![us(&[]), us(&[9; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[0; 3]));
}

#[test]
fn matmul_and_explicit_relu_are_real_composition() {
    for relu in [false, true] {
        let operation = if relu {
            Operation::MatmulRelu {
                left: 0,
                right: 1,
                output: 2,
            }
        } else {
            Operation::Matmul {
                left: 0,
                right: 1,
                output: 2,
            }
        };
        let p = check(
            vec![
                desc(1, GpuType::F32, &[2, 2], false),
                desc(2, GpuType::F32, &[2, 2], false),
                desc(3, GpuType::F32, &[2, 2], true),
            ],
            operation,
        );
        let mut b = vec![
            fs(&[1., 2., -1., 0.]),
            fs(&[2., -1., 3., 4.]),
            fs(&[99.; 4]),
        ];
        evaluate(&p, &mut b).unwrap();
        assert_eq!(
            b[2],
            fs(if relu {
                &[8., 7., 0., 1.]
            } else {
                &[8., 7., -2., 1.]
            })
        );
    }
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 0], false),
            desc(2, GpuType::F32, &[0, 3], false),
            desc(3, GpuType::F32, &[2, 3], true),
        ],
        Operation::Matmul {
            left: 0,
            right: 1,
            output: 2,
        },
    );
    let mut b = vec![fs(&[]), fs(&[]), fs(&[9.; 6])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[0.; 6]));
}

#[test]
fn matmul_relu_cannot_hide_overflowing_negative_preactivation() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[1, 1], false),
            desc(2, GpuType::F32, &[1, 1], false),
            desc(3, GpuType::F32, &[1, 1], true),
        ],
        Operation::MatmulRelu {
            left: 0,
            right: 1,
            output: 2,
        },
    );
    let mut b = vec![fs(&[-f32::MAX]), fs(&[2.]), fs(&[7.])];
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::NonFinite);
    assert_eq!(b[2], fs(&[7.]));
}

#[test]
fn masked_softmax_real_exp_cutoff_and_all_masked_rows() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 3], false),
            desc(2, GpuType::U32, &[2, 3], false),
            desc(3, GpuType::F32, &[2, 3], true),
        ],
        Operation::MaskedSoftmax {
            input: 0,
            mask: 1,
            output: 2,
            axis: 1,
        },
    );
    let mut b = vec![
        fs(&[0., 0., -81., f32::NAN, f32::INFINITY, 9.]),
        us(&[1, 1, 1, 0, 0, 0]),
        fs(&[9.; 6]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[0.5, 0.5, 0., 0., 0., 0.]));
    b[0] = fs(&[0., 1., 9., 0., 0., 0.]);
    b[1] = us(&[1, 1, 0, 0, 0, 0]);
    evaluate(&p, &mut b).unwrap();
    close(&floats(&b[2])[..2], &[0.26894143, 0.7310586]);
}

#[test]
fn relu_layernorm_and_attention_values() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[3], false),
            desc(2, GpuType::F32, &[3], true),
        ],
        Operation::Relu {
            input: 0,
            output: 1,
        },
    );
    let mut b = vec![fs(&[-2., 0., 3.]), fs(&[9.; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[0., 0., 3.]));
    let p = check(
        vec![
            desc(1, GpuType::F32, &[1, 2], false),
            desc(2, GpuType::F32, &[2], false),
            desc(3, GpuType::F32, &[2], false),
            desc(4, GpuType::F32, &[1, 2], true),
        ],
        Operation::LayerNorm {
            input: 0,
            gamma: 1,
            beta: 2,
            output: 3,
            axis: 1,
            epsilon: 1.,
        },
    );
    let mut b = vec![fs(&[1., 3.]), fs(&[2., 2.]), fs(&[1., 1.]), fs(&[9.; 2])];
    evaluate(&p, &mut b).unwrap();
    close(floats(&b[3]), &[1. - 2f32.sqrt(), 1. + 2f32.sqrt()]);
    let p = check(
        vec![
            desc(1, GpuType::F32, &[1, 1, 2], false),
            desc(2, GpuType::F32, &[1, 2, 2], false),
            desc(3, GpuType::F32, &[1, 2, 2], false),
            desc(4, GpuType::U32, &[1, 1, 2], false),
            desc(5, GpuType::F32, &[1, 1, 2], true),
        ],
        Operation::Attention {
            query: 0,
            key: 1,
            value: 2,
            mask: 3,
            output: 4,
            scale: 1.,
        },
    );
    let mut b = vec![
        fs(&[1., 0.]),
        fs(&[0., 1., 0., 2.]),
        fs(&[2., 4., 6., 8.]),
        us(&[1, 1]),
        fs(&[9.; 2]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[4], fs(&[4., 6.]));
    b[3] = us(&[0, 0]);
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[4], fs(&[0., 0.]));
    b[0] = fs(&[f32::NAN, 0.]);
    assert_eq!(
        evaluate(&p, &mut b).unwrap_err().fault.unwrap().kind,
        FaultKind::NonFinite
    );
    b[0] = fs(&[1., 0.]);
    b[2] = fs(&[f32::NAN, 4., 6., 8.]);
    assert_eq!(
        evaluate(&p, &mut b).unwrap_err().fault.unwrap().kind,
        FaultKind::NonFinite
    );
}

#[test]
fn attention_empty_output_still_validates_mask() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[1, 1, 1], false),
            desc(2, GpuType::F32, &[1, 1, 1], false),
            desc(3, GpuType::F32, &[1, 1, 0], false),
            desc(4, GpuType::U32, &[1, 1, 1], false),
            desc(5, GpuType::F32, &[1, 1, 0], true),
        ],
        Operation::Attention {
            query: 0,
            key: 1,
            value: 2,
            mask: 3,
            output: 4,
            scale: 1.,
        },
    );
    let mut b = vec![fs(&[f32::NAN]), fs(&[f32::NAN]), fs(&[]), us(&[2]), fs(&[])];
    let e = evaluate(&p, &mut b).unwrap_err();
    assert_eq!(e.fault.unwrap().kind, FaultKind::NonCanonicalMask);
}

#[test]
fn finite_divide_sqrt_faults_have_site_and_rollback() {
    let tensors = vec![
        desc(1, GpuType::F32, &[2], false),
        desc(2, GpuType::F32, &[2], false),
        desc(3, GpuType::F32, &[2], true),
        desc(4, GpuType::F32, &[2], true),
    ];
    let p = verify(
        Program {
            tensors,
            steps: vec![
                step(Operation::FiniteDivide {
                    left: 0,
                    right: 1,
                    output: 2,
                }),
                step(Operation::FiniteSqrt {
                    input: 2,
                    output: 3,
                }),
            ],
        },
        &Limits::default(),
    )
    .unwrap();
    let mut b = vec![
        fs(&[8., 18.]),
        fs(&[2., 2.]),
        fs(&[99., 99.]),
        fs(&[88., 88.]),
    ];
    let r = evaluate(&p, &mut b).unwrap();
    assert_eq!(r.initialized_outputs.as_ref(), &[2, 3]);
    assert_eq!(b[2], fs(&[4., 9.]));
    assert_eq!(b[3], fs(&[2., 3.]));
    b[0] = fs(&[8., -2.]);
    let before = b.clone();
    let e = evaluate(&p, &mut b).unwrap_err();
    let fault = e.fault.unwrap();
    assert_eq!(fault.operation, 1);
    assert_eq!(fault.logical_index, 1);
    assert_eq!(e.diagnostic.span, Span::new(17, 29));
    assert_eq!(fault.kind, FaultKind::NegativeSqrt);
    assert_eq!(e.invalidated_outputs.as_ref(), &[2, 3]);
    assert_eq!(b, before);
    b[1] = fs(&[2., -0.]);
    assert_eq!(
        evaluate(&p, &mut b).unwrap_err().fault.unwrap().kind,
        FaultKind::DivideByZero
    );
}

#[test]
fn scoped_reduction_tree_tail_and_all_invalid_max() {
    let p = collective(
        vec![
            desc(1, GpuType::F32, &[5], false),
            desc(2, GpuType::U32, &[5], false),
            desc(3, GpuType::F32, &[5], true),
            desc(4, GpuType::U32, &[5], true),
        ],
        Operation::WorkgroupReduce {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 4,
            kind: Reduction::Max,
        },
        4,
    );
    let mut b = vec![
        fs(&[-2., f32::NAN, -1., f32::INFINITY, f32::NAN]),
        us(&[1, 0, 1, 0, 0]),
        fs(&[99.; 5]),
        us(&[9; 5]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[-1., -1., -1., -1., 0.]));
    assert_eq!(floats(&b[2])[4].to_bits(), 0);
    assert_eq!(b[3], us(&[1, 1, 1, 1, 0]));
    assert_eq!(p.loops()[0].iterations, 2);
    let p = collective(
        vec![
            desc(1, GpuType::F32, &[4], false),
            desc(2, GpuType::U32, &[4], false),
            desc(3, GpuType::F32, &[4], true),
            desc(4, GpuType::U32, &[4], true),
        ],
        Operation::WorkgroupReduce {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 4,
            kind: Reduction::Sum,
        },
        4,
    );
    let mut b = vec![
        fs(&[1e20, 1., -1e20, 1.]),
        us(&[1; 4]),
        fs(&[9.; 4]),
        us(&[9; 4]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[0.; 4]));
}

#[test]
fn scoped_scan_invalid_callers_and_modulo_reduce() {
    let p = collective(
        vec![
            desc(1, GpuType::F32, &[4], false),
            desc(2, GpuType::U32, &[4], false),
            desc(3, GpuType::F32, &[4], true),
            desc(4, GpuType::U32, &[4], true),
        ],
        Operation::WorkgroupScan {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 4,
            kind: Scan::Sum,
        },
        4,
    );
    let mut b = vec![
        fs(&[2., f32::NAN, 3., 4.]),
        us(&[1, 0, 1, 1]),
        fs(&[9.; 4]),
        us(&[9; 4]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[0., 0., 2., 5.]));
    assert_eq!(b[3], us(&[1, 0, 1, 1]));
    let p = collective(
        vec![
            desc(1, GpuType::U32, &[3], false),
            desc(2, GpuType::U32, &[3], false),
            desc(3, GpuType::U32, &[3], true),
            desc(4, GpuType::U32, &[3], true),
        ],
        Operation::WorkgroupReduce {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 4,
            kind: Reduction::ModuloAdd,
        },
        4,
    );
    let mut b = vec![
        us(&[u32::MAX, 2, 99]),
        us(&[1, 1, 0]),
        us(&[9; 3]),
        us(&[9; 3]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], us(&[1; 3]));
    assert_eq!(b[3], us(&[1; 3]));
}

#[test]
fn safe_full_mask_ballot_and_shuffle() {
    let p = collective(
        vec![
            desc(1, GpuType::U32, &[4], false),
            desc(2, GpuType::U32, &[4], false),
            desc(3, GpuType::U32, &[4, 1], true),
        ],
        Operation::SubgroupBallot {
            predicates: 0,
            valid: 1,
            output: 2,
            width: 4,
        },
        4,
    );
    let mut b = vec![us(&[1, 999, 1, 0]), us(&[1, 0, 1, 1]), us(&[9; 4])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], us(&[5; 4]));
    let p = collective(
        vec![
            desc(1, GpuType::F32, &[4], false),
            desc(2, GpuType::U32, &[4], false),
            desc(3, GpuType::U32, &[4], false),
            desc(4, GpuType::F32, &[4], true),
            desc(5, GpuType::U32, &[4], true),
        ],
        Operation::SubgroupShuffle {
            input: 0,
            indices: 1,
            valid: 2,
            output: 3,
            output_valid: 4,
            width: 4,
            fill: Scalar::F32(-7.),
        },
        4,
    );
    let mut b = vec![
        fs(&[2., f32::NAN, 3., 4.]),
        us(&[2, 999, 1, 0]),
        us(&[1, 0, 1, 1]),
        fs(&[9.; 4]),
        us(&[9; 4]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[3], fs(&[3., -7., -7., 2.]));
    assert_eq!(b[4], us(&[1, 0, 0, 1]));
    b[1] = us(&[4, 999, 1, 0]);
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[3], fs(&[-7., -7., -7., 2.]));
    assert_eq!(b[4], us(&[0, 0, 0, 1]));
}

#[test]
fn shuffle_data_invalid_caller_can_read_a_valid_participating_source() {
    let program = collective(
        vec![
            desc(1, GpuType::F32, &[2], false),
            desc(2, GpuType::U32, &[2], false),
            desc(3, GpuType::U32, &[2], false),
            desc(4, GpuType::F32, &[2], true),
            desc(5, GpuType::U32, &[2], true),
        ],
        Operation::SubgroupShuffle {
            input: 0,
            indices: 1,
            valid: 2,
            output: 3,
            output_valid: 4,
            width: 2,
            fill: Scalar::F32(-7.0),
        },
        2,
    );
    let mut buffers = vec![
        fs(&[f32::NAN, 3.0]),
        us(&[1, 1]),
        us(&[0, 1]),
        fs(&[99.0, 99.0]),
        us(&[9, 9]),
    ];
    evaluate(&program, &mut buffers).unwrap();
    assert_eq!(buffers[3], fs(&[3.0, 3.0]));
    assert_eq!(buffers[4], us(&[1, 1]));
}

#[test]
fn shape_tile_and_descriptor_boundaries() {
    assert!(Shape::new(&[]).is_err());
    assert!(Shape::new(&[1, 1, 1, 1]).is_err());
    assert!(Shape::new(&[u32::MAX as u64 + 1]).is_err());
    assert!(Shape::new(&[u32::MAX as u64, u32::MAX as u64, 2]).is_err());
    assert!(TileShape::new(&[0]).is_err());
    assert_eq!(shape(&[2, 0, 3]).elements(), 0);
    let mut out = desc(2, GpuType::F32, &[2, 2], true);
    out.strides = vec![1, 1];
    let p = Program {
        tensors: vec![desc(1, GpuType::F32, &[2, 2], false), out],
        steps: vec![step(Operation::Relu {
            input: 0,
            output: 1,
        })],
    };
    assert!(verify(p, &Limits::default()).is_err());
    let mut empty = desc(1, GpuType::F32, &[0, 2, 2], false);
    empty.strides = vec![u32::MAX as u64; 3];
    let p = Program {
        tensors: vec![empty],
        steps: vec![],
    };
    verify(p, &Limits::default()).unwrap();
    let mut bad = desc(1, GpuType::F32, &[2], false);
    bad.offset = 2;
    assert!(
        verify(
            Program {
                tensors: vec![bad],
                steps: vec![]
            },
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn type_access_alias_ssa_permutation_and_convergence_rejections() {
    let base = vec![
        desc(1, GpuType::F32, &[2], false),
        desc(2, GpuType::F32, &[2], true),
    ];
    let op = Operation::Relu {
        input: 0,
        output: 1,
    };
    let mut t = base.clone();
    t[1].identity = 1;
    assert!(
        verify(
            Program {
                tensors: t,
                steps: vec![step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut t = base.clone();
    t[0].initialized = false;
    assert!(
        verify(
            Program {
                tensors: t,
                steps: vec![step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut t = base.clone();
    t[1].access = Access::Read;
    assert!(
        verify(
            Program {
                tensors: t,
                steps: vec![step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut t = base.clone();
    t[0].element = GpuType::U32;
    assert!(
        verify(
            Program {
                tensors: t,
                steps: vec![step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut t = base.clone();
    t[1].initialized = false;
    assert!(
        verify(
            Program {
                tensors: t,
                steps: vec![step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    assert!(
        verify(
            Program {
                tensors: base.clone(),
                steps: vec![step(op.clone()), step(op.clone())]
            },
            &Limits::default()
        )
        .is_err()
    );
    assert!(
        verify(
            Program {
                tensors: base.clone(),
                steps: vec![step(Operation::Relu {
                    input: 0,
                    output: 0
                })]
            },
            &Limits::default()
        )
        .is_err()
    );
    assert!(
        verify(
            Program {
                tensors: base.clone(),
                steps: vec![step(Operation::Relu {
                    input: 9,
                    output: 1
                })]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut s = step(op);
    s.guard = Guard::Varying;
    assert!(
        verify(
            Program {
                tensors: base,
                steps: vec![s]
            },
            &Limits::default()
        )
        .is_err()
    );
    let tensors = vec![
        desc(1, GpuType::F32, &[2, 2], false),
        desc(2, GpuType::F32, &[2, 2], true),
    ];
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![step(Operation::Transpose {
                    input: 0,
                    output: 1,
                    permutation: vec![0, 0]
                })]
            },
            &Limits::default()
        )
        .is_err()
    );
    let mut s = step(Operation::SubgroupBallot {
        predicates: 0,
        valid: 0,
        output: 1,
        width: 4,
    });
    s.tile = TileShape::new(&[4]).unwrap();
    s.guard = Guard::Bounds;
    assert!(
        verify(
            Program {
                tensors: vec![
                    desc(1, GpuType::U32, &[3], false),
                    desc(2, GpuType::U32, &[3, 1], true)
                ],
                steps: vec![s]
            },
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn work_scratch_staging_and_runtime_admission_are_precharged() {
    let tensors = vec![
        desc(1, GpuType::F32, &[2], false),
        desc(2, GpuType::F32, &[2], true),
    ];
    let p = Program {
        tensors,
        steps: vec![step(Operation::Relu {
            input: 0,
            output: 1,
        })],
    };
    for limits in [
        Limits {
            max_work: 0,
            ..Limits::default()
        },
        Limits {
            max_scratch_bytes: 0,
            ..Limits::default()
        },
        Limits {
            max_staging_bytes: 0,
            ..Limits::default()
        },
    ] {
        assert!(verify(p.clone(), &limits).is_err());
    }
    let checked = verify(p, &Limits::default()).unwrap();
    let mut b = vec![fs(&[1., 2.]), us(&[9, 9])];
    let before = b.clone();
    let e = evaluate(&checked, &mut b).unwrap_err();
    assert!(e.fault.is_none());
    assert_eq!(e.invalidated_outputs.as_ref(), &[1]);
    assert_eq!(b, before);
    let limits = Limits {
        max_work: u64::MAX,
        max_elements: u64::MAX,
        max_scratch_bytes: u64::MAX,
        max_staging_bytes: u64::MAX,
        ..Limits::default()
    };
    let tensors = vec![
        desc(1, GpuType::F32, &[1, u32::MAX as u64], false),
        desc(2, GpuType::F32, &[u32::MAX as u64, 1], false),
        desc(3, GpuType::F32, &[1, 1], true),
    ];
    let p = Program {
        tensors,
        steps: vec![step(Operation::Matmul {
            left: 0,
            right: 1,
            output: 2,
        })],
    };
    assert!(verify(p, &limits).is_ok());
}

#[test]
fn signed_modulo_tensor_and_scoped_algorithms() {
    let p = check(
        vec![
            desc(1, GpuType::I32, &[3], false),
            desc(2, GpuType::I32, &[1], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::ModuloAdd,
        },
    );
    let mut b = vec![
        StorageData::I32(vec![i32::MAX, 1, 1]),
        StorageData::I32(vec![99]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], StorageData::I32(vec![i32::MIN + 1]));
    let p = check(
        vec![
            desc(1, GpuType::I32, &[3], false),
            desc(2, GpuType::I32, &[3], true),
        ],
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        },
    );
    let mut b = vec![
        StorageData::I32(vec![i32::MAX, 1, 1]),
        StorageData::I32(vec![99; 3]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], StorageData::I32(vec![0, i32::MAX, i32::MIN]));
    let p = collective(
        vec![
            desc(1, GpuType::I32, &[3], false),
            desc(2, GpuType::U32, &[3], false),
            desc(3, GpuType::I32, &[3], true),
            desc(4, GpuType::U32, &[3], true),
        ],
        Operation::WorkgroupScan {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 3,
            kind: Scan::ModuloAdd,
        },
        3,
    );
    let mut b = vec![
        StorageData::I32(vec![i32::MAX, 1, 1]),
        us(&[1; 3]),
        StorageData::I32(vec![99; 3]),
        us(&[9; 3]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], StorageData::I32(vec![0, i32::MAX, i32::MIN]));
}

#[test]
fn hierarchical_reduction_scan_and_arbitrary_axis_removal() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[65], false),
            desc(2, GpuType::F32, &[65], true),
        ],
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::Sum,
        },
    );
    let mut b = vec![fs(&[1.; 65]), fs(&[99.; 65])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(floats(&b[1]), (0..65).map(|x| x as f32).collect::<Vec<_>>());
    let p = check(
        vec![
            desc(1, GpuType::F32, &[4], false),
            desc(2, GpuType::F32, &[1], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::Sum,
        },
    );
    let mut b = vec![fs(&[1e20, 1., -1e20, 1.]), fs(&[99.])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[0.]));
    let p = check(
        vec![
            desc(1, GpuType::U32, &[2, 2, 2], false),
            desc(2, GpuType::U32, &[2, 2], true),
        ],
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 1,
            kind: Reduction::ModuloAdd,
        },
    );
    let mut b = vec![us(&[0, 1, 2, 3, 4, 5, 6, 7]), us(&[99; 4])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], us(&[2, 4, 10, 12]));
}

#[test]
fn batched_matmul_and_attention_do_not_broadcast_batches() {
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 1, 2], false),
            desc(2, GpuType::F32, &[2, 2, 1], false),
            desc(3, GpuType::F32, &[2, 1, 1], true),
        ],
        Operation::Matmul {
            left: 0,
            right: 1,
            output: 2,
        },
    );
    let mut b = vec![fs(&[1., 2., 3., 4.]), fs(&[5., 6., 7., 8.]), fs(&[99.; 2])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[17., 53.]));
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2, 1, 1], false),
            desc(2, GpuType::F32, &[2, 2, 1], false),
            desc(3, GpuType::F32, &[2, 2, 1], false),
            desc(4, GpuType::U32, &[2, 1, 2], false),
            desc(5, GpuType::F32, &[2, 1, 1], true),
        ],
        Operation::Attention {
            query: 0,
            key: 1,
            value: 2,
            mask: 3,
            output: 4,
            scale: 0.,
        },
    );
    let mut b = vec![
        fs(&[2., 3.]),
        fs(&[1., 2., 3., 4.]),
        fs(&[2., 6., 10., 14.]),
        us(&[1; 4]),
        fs(&[99.; 2]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[4], fs(&[4., 12.]));
    let tensors = vec![
        desc(1, GpuType::F32, &[2, 1, 2], false),
        desc(2, GpuType::F32, &[1, 2, 1], false),
        desc(3, GpuType::F32, &[2, 1, 1], true),
    ];
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![step(Operation::Matmul {
                    left: 0,
                    right: 1,
                    output: 2
                })]
            },
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn bounded_nonpower_workgroup_keeps_padding_out_of_next_chunk() {
    let p = collective(
        vec![
            desc(1, GpuType::F32, &[5], false),
            desc(2, GpuType::U32, &[5], false),
            desc(3, GpuType::F32, &[5], true),
            desc(4, GpuType::U32, &[5], true),
        ],
        Operation::WorkgroupReduce {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 3,
            kind: Reduction::Sum,
        },
        3,
    );
    let mut b = vec![
        fs(&[1., 2., 3., 100., 200.]),
        us(&[1; 5]),
        fs(&[99.; 5]),
        us(&[9; 5]),
    ];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], fs(&[6., 6., 6., 300., 300.]));
}

#[test]
fn numeric_and_geometry_boundary_failures_remain_explicit() {
    let p = check(
        vec![
            desc(1, GpuType::U32, &[1], false),
            desc(2, GpuType::U32, &[0], true),
        ],
        Operation::Histogram {
            input: 0,
            output: 1,
        },
    );
    assert_eq!(
        evaluate(&p, &mut [us(&[0]), us(&[])])
            .unwrap_err()
            .fault
            .unwrap()
            .kind,
        FaultKind::IndexOutOfBounds
    );
    let p = check(
        vec![
            desc(1, GpuType::F32, &[2], false),
            desc(2, GpuType::U32, &[2], false),
            desc(3, GpuType::F32, &[2], true),
        ],
        Operation::MaskedSoftmax {
            input: 0,
            mask: 1,
            output: 2,
            axis: 0,
        },
    );
    let mut b = vec![fs(&[f32::MAX, -f32::MAX]), us(&[1, 1]), fs(&[9., 9.])];
    assert_eq!(
        evaluate(&p, &mut b).unwrap_err().fault.unwrap().kind,
        FaultKind::NonFinite
    );
    let tensors = vec![
        desc(1, GpuType::F32, &[2, 2], false),
        desc(2, GpuType::F32, &[2], false),
        desc(3, GpuType::F32, &[2], false),
        desc(4, GpuType::F32, &[2, 2], true),
    ];
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![step(Operation::LayerNorm {
                    input: 0,
                    gamma: 1,
                    beta: 2,
                    output: 3,
                    axis: 0,
                    epsilon: 1.
                })]
            },
            &Limits::default()
        )
        .is_err()
    );
    let tensors = vec![
        desc(1, GpuType::F32, &[4], false),
        desc(2, GpuType::U32, &[4], false),
        desc(3, GpuType::U32, &[4], false),
        desc(4, GpuType::F32, &[4], true),
        desc(5, GpuType::U32, &[4], true),
    ];
    let mut s = step(Operation::SubgroupShuffle {
        input: 0,
        indices: 1,
        valid: 2,
        output: 3,
        output_valid: 4,
        width: 4,
        fill: Scalar::U32(0),
    });
    s.tile = TileShape::new(&[4]).unwrap();
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![s]
            },
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn oversized_colliding_owner_work_overflows_before_injectivity_allocation() {
    let limits = Limits {
        max_work: u64::MAX,
        max_elements: u64::MAX,
        max_scratch_bytes: u64::MAX,
        max_staging_bytes: u64::MAX,
        ..Limits::default()
    };
    let n = u32::MAX as u64;
    let tensors = vec![
        desc(1, GpuType::U32, &[n], false),
        desc(2, GpuType::U32, &[n], false),
        desc(3, GpuType::U32, &[n], false),
        desc(4, GpuType::U32, &[n], true),
    ];
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![step(Operation::ScatterModuloAdd {
                    input: 0,
                    indices: 1,
                    mask: 2,
                    output: 3
                })]
            },
            &limits
        )
        .is_err()
    );
}

#[test]
fn uniform_tail_control_requires_generated_bounds_guard() {
    let tensors = vec![
        desc(1, GpuType::F32, &[3], false),
        desc(2, GpuType::F32, &[3], true),
    ];
    let mut s = step(Operation::Relu {
        input: 0,
        output: 1,
    });
    s.tile = TileShape::new(&[2]).unwrap();
    assert!(
        verify(
            Program {
                tensors: tensors.clone(),
                steps: vec![s.clone()]
            },
            &Limits::default()
        )
        .is_err()
    );
    s.guard = Guard::Bounds;
    let p = verify(
        Program {
            tensors,
            steps: vec![s],
        },
        &Limits::default(),
    )
    .unwrap();
    let mut b = vec![fs(&[-1., 2., -3.]), fs(&[99.; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[1], fs(&[0., 2., 0.]));
    assert_eq!(p.loops()[0].iterations, 2);
}

#[test]
fn multiword_ballot_broadcasts_full_width_masks_and_zero_padding() {
    let p = collective(
        vec![
            desc(1, GpuType::U32, &[64], false),
            desc(2, GpuType::U32, &[64], false),
            desc(3, GpuType::U32, &[64, 2], true),
        ],
        Operation::SubgroupBallot {
            predicates: 0,
            valid: 1,
            output: 2,
            width: 64,
        },
        64,
    );
    let mut predicates = vec![0; 64];
    for lane in [0, 31, 32, 63] {
        predicates[lane] = 1;
    }
    let mut b = vec![us(&predicates), us(&[1; 64]), us(&[99; 128])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], us(&[0x80000001; 128]));
    assert_eq!(p.loops()[0].iterations, 1);
    let p = collective(
        vec![
            desc(1, GpuType::U32, &[3], false),
            desc(2, GpuType::U32, &[3], false),
            desc(3, GpuType::U32, &[3, 1], true),
        ],
        Operation::SubgroupBallot {
            predicates: 0,
            valid: 1,
            output: 2,
            width: 3,
        },
        3,
    );
    let mut b = vec![us(&[1, 0, 1]), us(&[1; 3]), us(&[u32::MAX; 3])];
    evaluate(&p, &mut b).unwrap();
    assert_eq!(b[2], us(&[5; 3]));
    assert_eq!(p.loops()[0].iterations, 1);
}

#[test]
fn shuffle_accepts_nonpower_and_multiword_membership_widths() {
    for width in [3u32, 64] {
        let n = u64::from(width);
        let p = collective(
            vec![
                desc(1, GpuType::U32, &[n], false),
                desc(2, GpuType::U32, &[n], false),
                desc(3, GpuType::U32, &[n], false),
                desc(4, GpuType::U32, &[n], true),
                desc(5, GpuType::U32, &[n], true),
            ],
            Operation::SubgroupShuffle {
                input: 0,
                indices: 1,
                valid: 2,
                output: 3,
                output_valid: 4,
                width,
                fill: Scalar::U32(999),
            },
            n,
        );
        let values: Vec<u32> = (0..width).collect();
        let mut indices = vec![0; width as usize];
        indices[0] = width - 1;
        indices[1] = width;
        let mut b = vec![
            us(&values),
            us(&indices),
            us(&vec![1; width as usize]),
            us(&vec![99; width as usize]),
            us(&vec![9; width as usize]),
        ];
        evaluate(&p, &mut b).unwrap();
        let mut expected = vec![0; width as usize];
        expected[0] = width - 1;
        expected[1] = 999;
        let mut validity = vec![1; width as usize];
        validity[1] = 0;
        assert_eq!(b[3], us(&expected));
        assert_eq!(b[4], us(&validity));
    }
}

#[test]
fn malformed_span_cannot_create_checked_program() {
    let tensors = vec![
        desc(1, GpuType::F32, &[1], false),
        desc(2, GpuType::F32, &[1], true),
    ];
    let mut s = step(Operation::Relu {
        input: 0,
        output: 1,
    });
    s.span = Span::new(9, 8);
    assert!(
        verify(
            Program {
                tensors,
                steps: vec![s]
            },
            &Limits::default()
        )
        .is_err()
    );
}
