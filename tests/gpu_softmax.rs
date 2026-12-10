//! P004-T05 softmax (K006-AC03): the Proposed `exp-neg-approx-0` contract. The CPU
//! [`gpu_softmax::evaluate`] is the bit-exact definition (separate multiply/add, fixed lane and
//! tree order); the independent oracle is real `f64` exp with the documented tolerance. The device
//! kernel must equal the definition bit for bit and stay inside the tolerance of the oracle.
//!
//! ```sh
//! CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_SOFTMAX_RECEIPT_DIR=/new/dir cargo test -p khan \
//!   --test gpu_softmax -- --ignored --nocapture
//! ```
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::{CudaOptions, CudaRuntime, ErrorKind},
    gpu::{GpuType, NvidiaArchitecture},
    gpu_softmax::{self as softmax, SoftmaxFault, SoftmaxShape},
};
use serde_json::json;
use std::path::Path;

const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / 16_777_216.0
    }
}
fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| f32::from_le_bytes(*w))
        .collect()
}
fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}
fn shape(rows: u32, cols: u32) -> SoftmaxShape {
    SoftmaxShape { rows, cols }
}

/// Input families: ordinary, wide (differences beyond the cutoff), all equal, tiny/subnormal,
/// signed zeros, large-but-safe magnitudes, and a ramp that puts elements exactly at the cutoff.
fn data(kind: &str, count: usize, cols: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng(seed | 1);
    (0..count)
        .map(|i| match kind {
            "uniform" => (rng.unit() - 0.5) * 10.0,
            "wide" => (rng.unit() - 0.5) * 200.0,
            "equal" => 3.25,
            "tiny" => {
                f32::from_bits(rng.next() & 0x007f_ffff)
                    * if rng.next() & 1 == 1 { -1.0 } else { 1.0 }
            }
            "zeros" => {
                if i % 2 == 0 {
                    0.0
                } else {
                    -0.0
                }
            }
            "large" => 1.0e30 + (rng.unit() - 0.5) * 1.0e24,
            "cutoff" => {
                -((i % cols.max(1)) as f32) * 80.0 / cols.max(2) as f32 * 1.0
                    - 80.0 * ((i % 3) as f32) / 3.0
            }
            other => panic!("{other}"),
        })
        .collect()
}
const KINDS: [&str; 7] = [
    "uniform", "wide", "equal", "tiny", "zeros", "large", "cutoff",
];

/// Independent oracle: real exp with the spec's cutoff, f64 arithmetic, any order.
fn oracle(shape: SoftmaxShape, x: &[f32]) -> Vec<(f64, f64)> {
    let (rows, cols) = (shape.rows as usize, shape.cols as usize);
    let mut out = vec![(0.0, 0.0); rows * cols];
    for r in 0..rows {
        let row = &x[r * cols..(r + 1) * cols];
        let max = row
            .iter()
            .fold(f64::NEG_INFINITY, |a, &b| a.max(f64::from(b)));
        let terms: Vec<(f64, f64)> = row
            .iter()
            .map(|&v| {
                let d = f64::from(v) - max;
                (if d < -80.0 { 0.0 } else { d.exp() }, d)
            })
            .collect();
        let sum: f64 = terms.iter().map(|t| t.0).sum();
        for (c, (e, d)) in terms.iter().enumerate() {
            out[r * cols + c] = (e / sum, *d);
        }
    }
    out
}
/// The documented tolerance: `|p - r| <= r*(2^-20 + |d|*2^-23 + (ceil(cols/256)+8)*2^-23) + 2^-100`.
fn tolerance(cols: u32, reference: f64, d: f64) -> f64 {
    let blocks = f64::from(cols.div_ceil(256)) + 8.0;
    reference * (f64::powi(2.0, -20) + d.abs() * f64::powi(2.0, -23) + blocks * f64::powi(2.0, -23))
        + f64::powi(2.0, -100)
}
/// Largest error/tolerance ratio and largest relative error against the oracle.
fn check(shape: SoftmaxShape, x: &[f32], y: &[f32]) -> (f64, f64) {
    let (mut worst, mut relative) = (0.0f64, 0.0f64);
    let reference = oracle(shape, x);
    for (i, (&p, &(r, d))) in y.iter().zip(&reference).enumerate() {
        let error = (f64::from(p) - r).abs();
        let bound = tolerance(shape.cols, r, d);
        assert!(
            error <= bound,
            "element {i}: device {p:e} vs reference {r:e}, error {error:e} > {bound:e}"
        );
        worst = worst.max(error / bound);
        if r > 1e-30 {
            relative = relative.max(error / r);
        }
    }
    (worst, relative)
}

// ------------------------------------------------------------------ no device

#[test]
fn exp_neg_approx_0_matches_real_exp_and_its_rounding_constants_are_the_specified_ones() {
    let c = softmax::coefficients();
    assert_eq!(c[0].to_bits(), 1.0f32.to_bits());
    assert_eq!(c[1].to_bits(), 1.0f32.to_bits());
    assert_eq!(c[2], 0.5);
    assert_eq!(c[3].to_bits(), ((1.0f64 / 6.0) as f32).to_bits());
    assert_eq!(c[7].to_bits(), ((1.0f64 / 5040.0) as f32).to_bits());
    assert_eq!(
        softmax::C1.to_bits(),
        (0.693_145_751_953_125_f64 as f32).to_bits()
    );
    assert_eq!(softmax::exp_neg_approx_0(0.0), 1.0);
    assert_eq!(
        softmax::exp_neg_approx_0(-80.000_01).to_bits(),
        0,
        "below the cutoff is +0.0"
    );
    assert_eq!(softmax::exp_neg_approx_0(f32::MIN).to_bits(), 0);
    let (mut worst, mut worst_at) = (0.0f64, 0.0f32);
    let mut count = 0u64;
    let mut t = 0.0f32;
    // Every f32 in [-80, 0] up to a stride that keeps the sweep around two million points,
    // plus every power-of-two boundary neighbourhood.
    let mut rng = Rng(99);
    while t >= -80.0 {
        for probe in [t, f32::from_bits(t.to_bits().wrapping_add(1))] {
            if (-80.0..=0.0).contains(&probe) {
                let got = f64::from(softmax::exp_neg_approx_0(probe));
                let want = f64::from(probe).exp();
                let relative = (got - want).abs() / want;
                if relative > worst {
                    worst = relative;
                    worst_at = probe;
                }
                count += 1;
            }
        }
        t -= 0.00004 + rng.unit() * 0.00002;
    }
    assert!(count > 1_000_000, "{count}");
    assert!(
        worst <= f64::powi(2.0, -20),
        "worst relative error {worst:e} at {worst_at}"
    );
    println!(
        "exp-neg-approx-0: {count} probes, worst relative error {worst:e} (2^{:.1}) at {worst_at}",
        worst.log2()
    );
}

#[test]
fn reference_stays_inside_the_tolerance_is_nonnegative_normalized_and_deterministic() {
    let mut cases = 0;
    for &(rows, cols) in &[
        (1, 1),
        (1, 2),
        (3, 1),
        (4, 255),
        (4, 256),
        (4, 257),
        (2, 511),
        (2, 513),
        (1, 4099),
        (7, 33),
        (1, 20_000),
    ] {
        for kind in KINDS {
            let sh = shape(rows, cols);
            let x = data(kind, (rows * cols) as usize, cols as usize, 5);
            let mut y = vec![0.0; x.len()];
            softmax::evaluate(sh, &x, &mut y).unwrap();
            let (worst, _) = check(sh, &x, &y);
            assert!(worst <= 1.0);
            let mut again = vec![0.0; x.len()];
            softmax::evaluate(sh, &x, &mut again).unwrap();
            assert_eq!(bits(&y), bits(&again));
            for r in 0..rows as usize {
                let row = &y[r * cols as usize..(r + 1) * cols as usize];
                assert!(row.iter().all(|p| *p >= 0.0 && p.is_finite()), "{kind}");
                let sum: f64 = row.iter().map(|&p| f64::from(p)).sum();
                assert!(
                    (sum - 1.0).abs() <= f64::from(cols.div_ceil(256) + 16) * f64::powi(2.0, -20),
                    "{kind} row {r} sums to {sum}"
                );
            }
            cases += 1;
        }
    }
    // One column: every element is exactly 1.0.
    let mut y = [0.0; 3];
    softmax::evaluate(shape(3, 1), &[-5.0, 0.0, 7.0], &mut y).unwrap();
    assert_eq!(y, [1.0; 3]);
    println!("{cases} reference cases");
}

#[test]
fn faults_use_the_minimum_linear_index_of_a_nonfinite_input_or_difference() {
    let sh = shape(3, 4);
    let base = vec![0.5f32; 12];
    let run = |edits: &[(usize, f32)]| {
        let mut x = base.clone();
        for &(i, v) in edits {
            x[i] = v;
        }
        let mut y = vec![7.0; 12];
        let result = softmax::evaluate(sh, &x, &mut y);
        (result, y)
    };
    for (edits, expected) in [
        (vec![(9, f32::NAN)], 9),
        (vec![(2, f32::INFINITY), (9, f32::NAN)], 2),
        (vec![(11, f32::NEG_INFINITY), (5, f32::NAN)], 5),
        // x - max overflows: 3e38 - (-3e38) is infinite; the lower index (the small element) faults.
        (vec![(4, 3.0e38), (6, -3.0e38)], 6),
    ] {
        let (result, y) = run(&edits);
        assert_eq!(
            result,
            Err(SoftmaxFault::Fault { index: expected }),
            "{edits:?}"
        );
        assert_eq!(y, vec![7.0; 12], "a fault leaves the output untouched");
    }
    // A finite extreme pair that does not overflow the difference is fine.
    let (result, y) = run(&[(4, 1.0e38), (6, -1.0e38)]);
    result.unwrap();
    assert!(y[4] == 1.0 && y[6] == 0.0);
    // Empty extents dispatch nothing and have no program.
    assert!(
        softmax::lower(shape(0, 5), SM120)
            .unwrap()
            .passes()
            .is_empty()
    );
    assert!(
        softmax::lower(shape(5, 0), SM120)
            .unwrap()
            .passes()
            .is_empty()
    );
    assert_eq!(
        softmax::lower(shape(1025, 1024), SM120).unwrap_err().code,
        "E0519"
    );
}

#[test]
fn emitted_kernel_has_nineteen_aligned_barriers_no_approximate_instructions_and_ieee_division() {
    let program = softmax::lower(shape(7, 300), SM120).unwrap();
    assert_eq!(program.passes().len(), 1);
    assert_eq!(program.passes()[0].grid, [7, 1, 1]);
    let kernel = &program.kernels()[0];
    let llvm = kernel.llvm_ir();
    let barrier = "call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %conv) ]";
    assert_eq!(llvm.matches(barrier).count(), 19);
    assert!(llvm.contains("convergent \"nvvm.reqntid\"=\"256,1,1\""));
    assert!(
        !llvm.contains("@llvm.exp2")
            && !llvm.contains("@llvm.exp.")
            && !llvm.contains("@llvm.fma")
            && !llvm.contains(" fast ")
    );
    assert!(
        kernel
            .reflection()
            .contains("\"family\":\"softmax-f32-rows\"")
    );
    let ptx = kernel.compile_ptx(Path::new("llc")).unwrap();
    let text = ptx.ptx();
    assert_eq!(text.matches("bar.sync").count(), 19, "{text}");
    for banned in [
        "ex2",
        "lg2",
        "fma.",
        "div.approx",
        "rcp.approx",
        "div.full",
        "sqrt",
    ] {
        assert!(!text.contains(banned), "the exact kernel contains {banned}");
    }
    assert!(text.contains("div.rn.f32"), "IEEE division");
    assert_eq!(text.matches("\tret;").count(), 1);
    assert!(text.contains("cvt.rmi.f32.f32"), "exact floor");
    ptx.compile_cubin(Path::new("ptxas")).unwrap();
    // Shape independence: the kernel image never depends on the extents.
    let other = softmax::lower(shape(1, 1), SM120).unwrap();
    assert_eq!(other.kernels()[0].llvm_ir(), llvm);
}

// ------------------------------------------------------------------ RTX 5090

fn receipt(name: &str, value: serde_json::Value) {
    if let Ok(dir) = std::env::var("KHAN_GPU_SOFTMAX_RECEIPT_DIR") {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(Path::new(&dir).join(name))
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            (serde_json::to_string_pretty(&value).unwrap() + "\n").as_bytes(),
        )
        .unwrap();
    }
}
fn quick() -> bool {
    std::env::var("KHAN_GPU_SOFTMAX_QUICK").as_deref() == Ok("1")
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_softmax_is_bit_identical_to_the_definition_and_inside_the_tolerance_on_ragged_shapes() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    let mut runtime =
        unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap();
    assert_eq!(runtime.snapshot().compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let image = {
        let program = softmax::lower(shape(1, 1), SM120).unwrap();
        program
            .compile(Path::new("llc"), Path::new("ptxas"))
            .unwrap()
    };
    let mut shapes: Vec<(u32, u32)> = vec![
        (1, 1),
        (1, 2),
        (3, 1),
        (5, 63),
        (5, 255),
        (5, 256),
        (5, 257),
        (3, 511),
        (2, 512),
        (2, 513),
        (9, 1025),
        (1, 4099),
        (1000, 3),
        (64, 4097),
        (1, 20_000),
        (257, 65),
    ];
    if !quick() {
        shapes.extend([
            (1031, 1017),
            (1, 1_048_573),
            (1_048_573, 1),
            (4, 262_139),
            (2048, 511),
        ]);
    }
    // `KHAN_GPU_SOFTMAX_SHAPES=RxC,RxC` replaces the shape list: used to time single shapes under a sanitizer.
    if let Ok(list) = std::env::var("KHAN_GPU_SOFTMAX_SHAPES") {
        shapes = list
            .split(',')
            .map(|item| {
                let (rows, cols) = item.split_once('x').expect("shape RxC");
                (rows.parse().unwrap(), cols.parse().unwrap())
            })
            .collect();
    }
    let mut cells = 0usize;
    let (mut worst, mut worst_rel) = (0.0f64, 0.0f64);
    let started = std::time::Instant::now();
    for &(rows, cols) in &shapes {
        println!(
            "softmax shape {rows}x{cols} ({} elements) starting at {:.1?}",
            u64::from(rows) * u64::from(cols),
            started.elapsed()
        );
        let sh = shape(rows, cols);
        let n = sh.elements().unwrap() as usize;
        let program = softmax::lower(sh, SM120).unwrap();
        let compiled = program.bind_images(image.images().to_vec()).unwrap();
        let kernels = runtime.load_native_collective(&compiled).unwrap();
        for kind in KINDS {
            let x = data(kind, n, cols as usize, 11 + u64::from(rows));
            let mut want = vec![0.0f32; n];
            softmax::evaluate(sh, &x, &mut want).unwrap();
            let xb = runtime.upload_f32_bit_patterns(&bytes(&x)).unwrap();
            let yb = runtime.upload(GpuType::F32, &bytes(&vec![9.0; n])).unwrap();
            runtime
                .run_native_program(stream, &compiled, &kernels, &[xb], yb)
                .unwrap();
            let got = floats(&runtime.read(yb).unwrap());
            assert_eq!(
                bits(&got),
                bits(&want),
                "{rows}x{cols} {kind}: device differs from the definition"
            );
            let (ratio, relative) = check(sh, &x, &got);
            worst = worst.max(ratio);
            worst_rel = worst_rel.max(relative);
            assert_eq!(runtime.read(xb).unwrap(), bytes(&x), "input is read-only");
            runtime.free(xb).unwrap();
            runtime.free(yb).unwrap();
            cells += 1;
        }
    }
    // Empty tensors launch nothing.
    for (rows, cols) in [(0, 5), (5, 0), (0, 0)] {
        let sh = shape(rows, cols);
        let program = softmax::lower(sh, SM120).unwrap();
        let compiled = program.bind_images(vec![]).unwrap();
        let kernels = runtime.load_native_collective(&compiled).unwrap();
        let xb = runtime.upload_f32_bit_patterns(&[]).unwrap();
        let yb = runtime.upload(GpuType::F32, &[]).unwrap();
        runtime
            .run_native_program(stream, &compiled, &kernels, &[xb], yb)
            .unwrap();
        runtime.free(xb).unwrap();
        runtime.free(yb).unwrap();
    }
    println!(
        "softmax cells {cells}; worst error/tolerance {worst:.4}; worst relative error {worst_rel:e}"
    );
    assert!(worst <= 1.0);

    // Faults: first consuming index; output invalid; resources released; async job too.
    let sh = shape(5, 70);
    let n = 350usize;
    let mut fault_cells = 0;
    let program = softmax::lower(sh, SM120).unwrap();
    let compiled = program.bind_images(image.images().to_vec()).unwrap();
    let kernels = runtime.load_native_collective(&compiled).unwrap();
    let cases: Vec<Vec<(usize, f32)>> = vec![
        vec![(0, f32::NAN)],
        vec![(349, f32::INFINITY)],
        vec![(140, f32::NEG_INFINITY), (71, f32::NAN)],
        vec![(255, 3.0e38), (210, -3.0e38)],
        vec![(69, f32::NAN), (70, f32::INFINITY)],
        vec![(300, f32::NAN), (120, 3.0e38), (121, -3.0e38)],
    ];
    for edits in cases {
        let mut x = data("uniform", n, 70, 3);
        for &(i, v) in &edits {
            x[i] = v;
        }
        let mut sink = vec![0.0; n];
        let SoftmaxFault::Fault { index } = softmax::evaluate(sh, &x, &mut sink).unwrap_err();
        let xb = runtime.upload_f32_bit_patterns(&bytes(&x)).unwrap();
        let yb = runtime.upload(GpuType::F32, &bytes(&vec![9.0; n])).unwrap();
        let base = runtime.snapshot();
        let job = runtime
            .submit_native_program(stream, &compiled, &kernels, &[xb], yb)
            .unwrap();
        let failure = runtime.wait(job).unwrap_err();
        assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
        assert!(
            failure.detail.contains(&format!("logical index {index};")),
            "{edits:?}: {failure} (expected {index})"
        );
        assert!(!runtime.inspect(yb).unwrap().validity);
        assert_eq!(
            runtime.snapshot().buffers,
            base.buffers,
            "scratch and fault word released"
        );
        runtime.free(xb).unwrap();
        runtime.free(yb).unwrap();
        fault_cells += 1;
    }
    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    let end = runtime.snapshot();
    assert_eq!(
        (
            end.buffers,
            end.streams,
            end.pending_jobs,
            end.modules,
            end.allocated_bytes
        ),
        (0, 0, 0, 0, 0)
    );
    receipt(
        "sm120-softmax-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-softmax-hardware-receipt",
            "task": "P004-T05",
            "acceptance": ["K006-AC03", "K008-AC01"],
            "contract": "exp-neg-approx-0; bit-identical to gpu_softmax::evaluate (fixed 256-lane order); tolerance vs f64 real exp |p-r| <= r*(2^-20 + |d|*2^-23 + (ceil(cols/256)+8)*2^-23) + 2^-100",
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick(),
            "shapes": shapes,
            "dataFamilies": KINDS,
            "cells": cells,
            "faultCells": fault_cells,
            "worstErrorOverTolerance": worst,
            "worstRelativeErrorOverRealExp": worst_rel,
        }),
    );
}
