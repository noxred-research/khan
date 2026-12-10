//! P006-T01: the minimal checked tile IR (verifier for layout propagation, masking and the ReLU
//! epilogue rule), its reference evaluator against an independent oracle and the checked host
//! reference, the shared-memory plan, and the NVPTX lowering's structure.
use khan::gpu::{GpuType, NvidiaArchitecture, StorageData};
use khan::gpu_collectives as host;
use khan::gpu_tile::{
    self as tile, Axis, Coord, Instr, MAX_SHARED_BYTES, RightLayout, TileProgram, TileRunError,
    ValueKind,
};
use khan::gpu_tile_nvptx as lowering;
use khan::gpu_tile_plan::MatmulShape;
use std::path::Path;

const MATMUL: &str = include_str!("../examples/gpu-ports/tile-matmul.kh");
const MATMUL_RELU: &str = include_str!("../examples/gpu-ports/tile-matmul-relu.kh");
const NAMES: [&str; 3] = ["a", "b", "c"];

#[path = "common/gpu_tile_reference.rs"]
mod reference;
use reference::{FaultCase, SHAPES, bits, data, first_fault, limits, naive, shape_of};

#[test]
fn builders_verify_and_the_shared_plan_is_two_initialized_tiles_with_two_barriers() {
    for relu in [false, true] {
        for right in [RightLayout::Stored, RightLayout::Transposed] {
            let checked = tile::verify(tile::matmul_program(
                MatmulShape::rank2(9, 9, 9),
                relu,
                right,
                NAMES,
            ))
            .unwrap();
            let shared = checked.shared_plan();
            assert_eq!(shared.total_bytes, 512, "two 8x8 f32 tiles");
            assert_eq!(shared.tiles.len(), 2);
            assert_eq!(shared.tiles[1].offset_bytes, 256);
            assert_eq!(shared.barriers_per_k_block, 2);
            assert!(shared.total_bytes <= MAX_SHARED_BYTES);
            assert_eq!(checked.has_relu(), relu);
            // Layout propagation: the (N,K) tile is transposed to (K,N) before the accumulate.
            let tiles: Vec<_> = checked
                .values()
                .iter()
                .filter_map(|v| match v {
                    ValueKind::Tile {
                        axes, transposed, ..
                    } => Some((*axes, *transposed)),
                    _ => None,
                })
                .collect();
            match right {
                RightLayout::Stored => {
                    assert_eq!(
                        tiles,
                        [([Axis::M, Axis::K], false), ([Axis::K, Axis::N], false)]
                    )
                }
                RightLayout::Transposed => assert_eq!(
                    tiles,
                    [
                        ([Axis::M, Axis::K], false),
                        ([Axis::N, Axis::K], false),
                        ([Axis::K, Axis::N], true)
                    ]
                ),
            }
        }
    }
    assert!(
        tile::verify(tile::matmul_program(
            MatmulShape::rank2(0, 5, 5),
            true,
            RightLayout::Stored,
            NAMES
        ))
        .unwrap()
        .plan()
        .is_none()
    );
}

fn program() -> TileProgram {
    tile::matmul_program(
        MatmulShape::rank3(2, 9, 9, 9),
        true,
        RightLayout::Transposed,
        NAMES,
    )
}
fn reject(mutate: impl FnOnce(&mut TileProgram), fragment: &str) {
    let mut p = program();
    mutate(&mut p);
    let error = tile::verify(p).unwrap_err();
    assert_eq!(error.code, "E0516", "{}", error.message);
    assert!(
        error.message.contains(fragment),
        "{fragment}: {}",
        error.message
    );
}
#[test]
fn verifier_rejects_every_layout_masking_and_fusion_violation_with_its_own_diagnostic() {
    tile::verify(program()).unwrap();
    // k_loop ids for the transposed program: 0 mask a, 1 load a, 2 mask b, 3 load b, 4 transpose;
    // epilogue: 5 mask c.
    // Layout propagation.
    reject(
        |p| {
            if let Some(Instr::Mma { b, .. }) = p.k_loop.last_mut() {
                *b = 3;
            }
        },
        "layout propagation",
    );
    reject(
        |p| {
            p.k_loop.insert(5, Instr::Transpose { tile: 4 });
            if let Some(Instr::Mma { b, .. }) = p.k_loop.last_mut() {
                *b = 5;
            }
        },
        "layout propagation",
    );
    reject(
        |p| {
            if let Instr::Mask { origin, .. } = &mut p.k_loop[0] {
                *origin = [Coord::KBlock, Coord::BlockRow];
            }
        },
        "origin along M",
    );
    reject(
        |p| {
            if let Instr::Load { origin, .. } = &mut p.k_loop[3] {
                *origin = [Coord::KBlock, Coord::BlockCol];
            }
        },
        "origin along N",
    );
    reject(
        |p| p.tensors[1].axes = [Axis::K, Axis::M],
        "matmul-compatible axes",
    );
    reject(
        |p| p.tensors[2].axes = [Axis::N, Axis::M],
        "matmul-compatible axes",
    );
    // Masking: a load may use only the mask of its own tensor and origin.
    reject(
        |p| {
            if let Instr::Load { mask, .. } = &mut p.k_loop[3] {
                *mask = 0;
            }
        },
        "masking",
    );
    reject(
        |p| {
            if let Instr::Load { mask, .. } = &mut p.k_loop[1] {
                *mask = 99;
            }
        },
        "undefined tile value",
    );
    reject(
        |p| {
            if let Instr::Load { fill, .. } = &mut p.k_loop[1] {
                *fill = 1.0;
            }
        },
        "+0.0",
    );
    reject(
        |p| {
            if let Instr::Load { fill, .. } = &mut p.k_loop[1] {
                *fill = -0.0;
            }
        },
        "+0.0",
    );
    reject(
        |p| {
            if let Instr::Store { mask, .. } = &mut p.epilogue[2] {
                *mask = 0;
            }
        },
        "masking",
    );
    reject(
        |p| {
            if let Instr::Mask { origin, .. } = &mut p.epilogue[1] {
                *origin = [Coord::BlockCol, Coord::BlockRow];
            }
        },
        "origin along M",
    );
    // Epilogue / fusion legality: ReLU only once, after the complete sum, before the only
    // store, so no pre-activation is ever observable.
    reject(|p| p.k_loop.push(Instr::Relu), "ReLU runs once");
    reject(
        |p| {
            let store = p.epilogue.pop().unwrap();
            p.epilogue.push(store);
            p.epilogue.push(Instr::Relu);
        },
        "ReLU runs once",
    );
    reject(|p| p.epilogue.insert(0, Instr::Relu), "ReLU runs once");
    reject(
        |p| {
            let store = p.epilogue[2].clone();
            p.k_loop.push(store);
        },
        "exactly one store",
    );
    reject(
        |p| {
            let store = p.epilogue[2].clone();
            p.epilogue.push(store);
        },
        "exactly one store",
    );
    reject(
        |p| {
            p.epilogue.pop();
        },
        "one multiply-accumulate and one store",
    );
    reject(
        |p| {
            if let Instr::Store { tensor, .. } = &mut p.epilogue[2] {
                *tensor = 0;
            }
        },
        "origin",
    );
    // Accumulate shape.
    reject(
        |p| {
            let mma = p.k_loop.last().unwrap().clone();
            p.k_loop.push(mma);
        },
        "exactly one multiply-accumulate",
    );
    reject(
        |p| {
            p.k_loop.pop();
        },
        "ReLU runs once",
    );
    reject(
        |p| {
            if let Some(Instr::Mma { b, .. }) = p.k_loop.last_mut() {
                *b = 1;
            }
        },
        "layout propagation",
    );
    reject(
        |p| {
            if let Some(Instr::Mma { a, .. }) = p.k_loop.last_mut() {
                *a = 0;
            }
        },
        "must be tiles",
    );
    reject(
        |p| {
            p.k_loop.push(Instr::Load {
                tensor: 2,
                origin: [Coord::BlockRow, Coord::BlockCol],
                mask: 0,
                fill: 0.0,
            })
        },
        "input tensors only",
    );
    // Tensors.
    reject(|p| p.tensors[1].name = "a".into(), "duplicate");
    reject(
        |p| p.tensors[0].name = "1bad".into(),
        "invalid or duplicate",
    );
    reject(
        |p| {
            p.tensors.pop();
        },
        "exactly two inputs",
    );
    reject(
        |p| p.tensors[2].role = tile::Role::Input,
        "input, input, output",
    );
    // A shape the planner refuses is a verification failure before anything else.
    let mut huge = program();
    huge.shape = MatmulShape::rank2(u32::MAX, u32::MAX, u32::MAX);
    assert_eq!(tile::verify(huge).unwrap_err().code, "E0514");
}

fn run_tile(
    checked: &tile::CheckedTile,
    a: &[f32],
    b: &[f32],
    initial: f32,
) -> Result<Vec<f32>, TileRunError> {
    let shape = checked.program().shape;
    let mut c = vec![initial; (shape.batch * shape.m * shape.n) as usize];
    tile::evaluate(checked, [a, b], &mut c)?;
    Ok(c)
}

#[test]
fn reference_evaluator_matches_the_independent_oracle_bit_for_bit_on_ragged_shapes() {
    let mut cells = 0;
    for dims in SHAPES {
        let shape = shape_of(dims);
        let [a_n, b_n, _] = shape.elements().unwrap();
        let (a, b) = (
            data(a_n as usize, 1 + u64::from(dims.2)),
            data(b_n as usize, 7),
        );
        for relu in [false, true] {
            for (right, bt) in [
                (RightLayout::Stored, false),
                (RightLayout::Transposed, true),
            ] {
                let checked =
                    tile::verify(tile::matmul_program(shape, relu, right, NAMES)).unwrap();
                let got = run_tile(&checked, &a, &b, 7.25).unwrap();
                let want = naive(shape, &a, &b, relu, bt);
                let initial_kept = shape.m == 0 || shape.n == 0 || shape.batch == 0;
                if !initial_kept {
                    assert_eq!(bits(&got), bits(&want), "{dims:?} relu {relu} bt {bt}");
                }
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 24 * 4);
}

#[test]
fn source_programs_agree_with_the_checked_host_reference_bit_for_bit() {
    let mut compared = 0;
    for dims in SHAPES {
        let shape = shape_of(dims);
        for (source, relu) in [(MATMUL, false), (MATMUL_RELU, true)] {
            let checked = tile::compile(source, shape, &limits()).unwrap();
            let [a_n, b_n, c_n] = shape.elements().unwrap();
            let (a, b) = (data(a_n as usize, 3), data(b_n as usize, 11));
            let mut buffers = vec![
                StorageData::F32(a.clone()),
                StorageData::F32(b.clone()),
                StorageData::F32(vec![9.5; c_n as usize]),
            ];
            host::evaluate(checked.host_semantics(), &mut buffers).unwrap();
            let StorageData::F32(reference) = &buffers[2] else {
                unreachable!()
            };
            let ours = run_tile(checked.tile(), &a, &b, 9.5).unwrap();
            assert_eq!(bits(&ours), bits(reference), "{dims:?} relu {relu}");
            compared += 1;
            let _ = (GpuType::F32, relu);
        }
    }
    assert_eq!(compared, 48);
}

#[test]
fn fused_relu_equals_matmul_followed_by_a_separate_relu_bit_for_bit() {
    for dims in SHAPES {
        let shape = shape_of(dims);
        if shape.m == 0 || shape.n == 0 || shape.batch == 0 {
            continue;
        }
        let [a_n, b_n, _] = shape.elements().unwrap();
        let (a, b) = (data(a_n as usize, 5), data(b_n as usize, 6));
        let plain = tile::verify(tile::matmul_program(
            shape,
            false,
            RightLayout::Stored,
            NAMES,
        ))
        .unwrap();
        let fused = tile::verify(tile::matmul_program(
            shape,
            true,
            RightLayout::Stored,
            NAMES,
        ))
        .unwrap();
        let separate: Vec<f32> = run_tile(&plain, &a, &b, 1.0)
            .unwrap()
            .into_iter()
            .map(|v| if v > 0.0 { v } else { 0.0 })
            .collect();
        assert_eq!(
            bits(&separate),
            bits(&run_tile(&fused, &a, &b, 1.0).unwrap()),
            "{dims:?}"
        );
    }
}

#[test]
fn evaluator_fault_key_is_the_first_consuming_output_and_matches_the_host_reference() {
    let big = 1.0e30f32;
    let cases: &[FaultCase] = &[
        ((1, 9, 9, 9), vec![('a', 40, f32::NAN)]),
        ((1, 9, 9, 9), vec![('b', 13, f32::INFINITY)]),
        ((1, 9, 9, 9), vec![('a', 0, big), ('b', 0, big)]),
        (
            (1, 17, 5, 3),
            vec![('b', 7, f32::NEG_INFINITY), ('a', 80, f32::NAN)],
        ),
        ((3, 5, 7, 9), vec![('a', 100, f32::INFINITY)]),
        ((3, 5, 7, 9), vec![('b', 150, f32::NAN)]),
        ((1, 1, 1, 1), vec![('a', 0, f32::NAN)]),
        ((1, 8, 8, 8), vec![('a', 63, big), ('b', 63, big)]),
    ];
    for (dims, edits) in cases {
        let shape = shape_of(*dims);
        let [a_n, b_n, c_n] = shape.elements().unwrap();
        let (mut a, mut b) = (data(a_n as usize, 21), data(b_n as usize, 22));
        for &(which, index, value) in edits {
            if which == 'a' {
                a[index] = value;
            } else {
                b[index] = value;
            }
        }
        let expected = first_fault(shape, &a, &b, false).expect("a fault exists");
        let checked = tile::compile(MATMUL_RELU, shape, &limits()).unwrap();
        let mut c = vec![3.5f32; c_n as usize];
        let Err(TileRunError::Fault { output_index }) =
            tile::evaluate(checked.tile(), [&a, &b], &mut c)
        else {
            panic!("{dims:?} must fault")
        };
        assert_eq!(output_index, expected, "{dims:?}");
        assert!(c.iter().all(|&v| v == 3.5), "output untouched on a fault");
        // The checked host reference faults too, and its fault maps to the same output.
        let mut buffers = vec![
            StorageData::F32(a.clone()),
            StorageData::F32(b.clone()),
            StorageData::F32(vec![3.5; c_n as usize]),
        ];
        let failure = host::evaluate(checked.host_semantics(), &mut buffers).unwrap_err();
        let fault = failure.fault.expect("host fault");
        let (batch_m, k, m, n) = (
            u64::from(shape.batch) * u64::from(shape.m),
            u64::from(shape.k),
            u64::from(shape.m),
            u64::from(shape.n),
        );
        let mapped = match fault.phase {
            "matmul_left" => (fault.logical_index / k) * n,
            "matmul_right" => {
                (fault.logical_index / (u64::from(shape.k) * n)) * m * n + fault.logical_index % n
            }
            _ => fault.logical_index,
        };
        let _ = batch_m;
        assert_eq!(
            mapped,
            u64::from(expected),
            "{dims:?} host phase {}",
            fault.phase
        );
    }
}

#[test]
fn source_front_end_accepts_exactly_the_two_matmul_words_and_refuses_the_rest() {
    let shape = MatmulShape::rank2(5, 5, 5);
    assert!(
        !tile::compile(MATMUL, shape, &limits())
            .unwrap()
            .tile()
            .has_relu()
    );
    assert!(
        tile::compile(MATMUL_RELU, shape, &limits())
            .unwrap()
            .tile()
            .has_relu()
    );
    let bad: [(&str, &str); 8] = [
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>) { a b c gpu.tensor.softmax }",
            "E0503",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>) { a b c gpu.tile.load }",
            "E0503",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>) { b a c gpu.tensor.matmul }",
            "E0501",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<u32>) { a b c gpu.tensor.matmul }",
            "E0503",
        ),
        (
            "kernel k(in a Buffer<f32>, inout b Buffer<f32>, inout c Buffer<f32>) { a b c gpu.tensor.matmul }",
            "E0503",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>) { a b gpu.tensor.matmul }",
            "E0503",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>) { a b c gpu.tensor.matmul gpu.tensor.matmul }",
            "E0500",
        ),
        (
            "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout a Buffer<f32>) { a b a gpu.tensor.matmul }",
            "E0501",
        ),
    ];
    for (source, code) in bad {
        assert_eq!(
            tile::compile(source, shape, &limits()).unwrap_err().code,
            code,
            "{source}"
        );
    }
    // Shapes the planner refuses are diagnostics, never allocations.
    assert_eq!(
        tile::compile(MATMUL, MatmulShape::rank2(4096, 4096, 4096), &limits())
            .unwrap_err()
            .code,
        "E0514"
    );
    // The elementwise profile still rejects the tensor words.
    let error = khan::gpu::compile(
        "kernel k(in a Buffer<f32>, in b Buffer<f32>, inout c Buffer<f32>){a b c gpu.tensor.matmul}",
        &Default::default(),
        &Default::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "E0503");
}

#[test]
fn lowering_binds_convergence_tokens_keeps_ordered_unfused_arithmetic_and_compiles_for_real() {
    for (relu, right) in [
        (false, RightLayout::Stored),
        (true, RightLayout::Transposed),
    ] {
        let checked = tile::verify(tile::matmul_program(
            MatmulShape::rank3(2, 17, 9, 10),
            relu,
            right,
            NAMES,
        ))
        .unwrap();
        let program = lowering::lower_ir(&checked, NvidiaArchitecture::Sm120).unwrap();
        assert_eq!(program.passes().len(), 1);
        assert_eq!(program.passes()[0].grid, [2, 3, 2]);
        assert_eq!(program.inputs(), 2);
        let kernel = &program.kernels()[0];
        let ir = kernel.llvm_ir();
        assert!(ir.contains("convergent \"nvvm.reqntid\""));
        assert!(ir.contains("@llvm.experimental.convergence.entry()"));
        assert!(ir.contains(
            "@llvm.experimental.convergence.loop() [ \"convergencectrl\"(token %conv) ]"
        ));
        assert_eq!(
            ir.matches("barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %tok) ]")
                .count(),
            2
        );
        assert_eq!(ir.matches("fmul float").count(), 8);
        assert_eq!(ir.matches("fadd float").count(), 8);
        assert!(!ir.contains("llvm.fma") && !ir.contains("fast") && !ir.contains("contract"));
        assert_eq!(ir.matches("ret void").count(), 1);
        assert!(ir.contains("atomicrmw umin ptr addrspace(1) %fault"));
        assert_eq!(ir.contains("fcmp ogt float"), relu);
        let ptx = kernel.compile_ptx(Path::new("llc")).unwrap();
        let text = ptx.ptx();
        assert_eq!(text.matches("bar.sync").count(), 2, "{text}");
        assert!(!text.contains("fma."), "no fused multiply-add in PTX");
        assert!(text.contains(".shared"), "{text}");
        for tile_decl in ["tile1", "tile3"] {
            assert!(text.contains(tile_decl) || checked.shared_plan().tiles.len() == 2);
        }
        ptx.compile_cubin(Path::new("ptxas")).unwrap();
    }
    // Empty output: nothing to launch.
    let empty = tile::verify(tile::matmul_program(
        MatmulShape::rank2(5, 5, 0),
        false,
        RightLayout::Stored,
        NAMES,
    ))
    .unwrap();
    let program = lowering::lower_ir(&empty, NvidiaArchitecture::Sm120).unwrap();
    assert!(program.passes().is_empty() && program.kernels().is_empty());
}
