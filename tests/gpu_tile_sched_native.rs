//! P006-T02/T03/T04 on an sm_120 NVIDIA GPU (native AOT sm_120, PTX JIT disabled).
//!
//! * T02: larger exact tiles with coalesced loads, padded shared layouts and a `cp.async`
//!   double-buffered K pipeline are **bit-identical** to the 8x8 baseline and to the independent
//!   naive oracle over ragged shapes, both right layouts, ReLU on/off, and fault cells; every
//!   schedule of the exact search space is swept; `ptxas -v` resource reports are retained.
//! * T03: the f16/bf16 tensor-core modes stay inside the recorded tolerance contract against an
//!   independent f64 oracle on rounded inputs, are deterministic, are provably not bit-identical
//!   to the exact mode, and fault on exactly the inputs the contract names.
//! * T04: the bounded tuner validates every candidate against the oracle, stays within its
//!   budget, caches only validated winners and the cache invalidates on key changes.
//!
//! ```sh
//! CUDA_DISABLE_PTX_JIT=1 cargo test -p khan --test gpu_tile_sched_native -- --ignored --nocapture
//! ```
//! Receipts: `KHAN_GPU_SCHED_RECEIPT_DIR=/new/dir`. `KHAN_GPU_SCHED_QUICK=1` shrinks the sweeps
//! for compute-sanitizer runs.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::{
    cuda::ErrorKind,
    gpu_tile_sched::{
        CopyKind, MmaInput, NumericMode, Padding, Request, Schedule, TiledSchedule, exact_space,
        mma_space, select,
    },
    gpu_tile_tune::{
        Cache, Lookup, Outcome, Source, StopReason, TuneBudget, Tuning, resolve, tune,
    },
};
use serde_json::json;
use std::time::Duration;

#[path = "common/gpu_sched_hw.rs"]
mod hw;
#[path = "common/gpu_tile_reference.rs"]
mod reference;
use hw::*;
use reference::{FaultCase, SHAPES, bits, data, first_fault, naive, shape_of};

const BIG: [(u32, u32, u32, u32); 6] = [
    (1, 200, 199, 197),
    (1, 3, 4099, 2),
    (1, 4099, 3, 5),
    (1, 2, 5, 4099),
    (6, 65, 66, 67),
    (1, 512, 32, 512),
];

fn quick() -> bool {
    std::env::var("KHAN_GPU_SCHED_QUICK").as_deref() == Ok("1")
}
fn receipt(name: &str, value: serde_json::Value) {
    if let Ok(dir) = std::env::var("KHAN_GPU_SCHED_RECEIPT_DIR") {
        let path = std::path::Path::new(&dir).join(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            (serde_json::to_string_pretty(&value).unwrap() + "\n").as_bytes(),
        )
        .unwrap();
    }
}
fn tiled(
    bm: u32,
    bn: u32,
    bk: u32,
    tm: u32,
    tn: u32,
    copy: CopyKind,
    padding: Padding,
) -> Schedule {
    Schedule::Tiled(TiledSchedule {
        bm,
        bn,
        bk,
        tm,
        tn,
        copy,
        padding,
    })
}
/// Schedules exercised on every ragged shape: every tile dimension, K block, micro tile and
/// both copy kinds appear, plus the unpadded control.
fn selected() -> Vec<Schedule> {
    use CopyKind::{CpAsyncDoubleBuffer as Async, Sync};
    use Padding::{Padded, Unpadded};
    vec![
        tiled(16, 16, 8, 2, 2, Sync, Padded),
        tiled(32, 32, 8, 2, 2, Async, Padded),
        tiled(32, 32, 16, 4, 4, Sync, Padded),
        tiled(32, 32, 16, 2, 2, Async, Padded),
        tiled(64, 64, 16, 4, 4, Async, Padded),
        tiled(64, 64, 16, 4, 4, Sync, Padded),
        tiled(64, 32, 32, 4, 2, Async, Padded),
        tiled(32, 64, 32, 2, 4, Sync, Padded),
        tiled(16, 64, 16, 2, 4, Async, Padded),
        tiled(64, 16, 8, 4, 2, Sync, Padded),
        tiled(64, 64, 16, 4, 4, Async, Unpadded),
        tiled(32, 32, 16, 2, 2, Sync, Unpadded),
    ]
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_exact_schedules_match_baseline_and_oracle_on_ragged_shapes_and_faults() {
    let mut hw = Hw::open();
    let mut cells = Vec::new();
    let mut shapes: Vec<(u32, u32, u32, u32)> = SHAPES.to_vec();
    if !quick() {
        shapes.extend(BIG);
    }
    let schedules = selected();
    for schedule in &schedules {
        for relu in [false, true] {
            for transposed in [false, true] {
                for &dims in &shapes {
                    let shape = shape_of(dims);
                    let [a_n, b_n, c_n] = shape.elements().unwrap();
                    let empty = shape.m == 0 || shape.n == 0 || shape.batch == 0;
                    let (a, b) = (
                        data(a_n as usize, 17 + u64::from(dims.2)),
                        data(b_n as usize, 29 + u64::from(dims.3)),
                    );
                    let initial = vec![1.5f32; c_n as usize];
                    let want = naive(shape, &a, &b, relu, transposed);
                    let (_, program) = hw.lower(shape, relu, transposed, schedule);
                    let (_, baseline) = hw.lower(shape, relu, transposed, &Schedule::Baseline8x8);
                    let run = hw.dispatch(&program, &a, &b, &initial);
                    let got = run.result.unwrap_or_else(|e| {
                        panic!(
                            "{} {dims:?} relu {relu} bt {transposed}: {e}",
                            schedule.id()
                        )
                    });
                    assert!(run.valid_after);
                    if empty {
                        assert_eq!(bits(&got), bits(&initial), "empty output untouched");
                        assert!(program.passes().is_empty());
                        continue;
                    }
                    assert_eq!(
                        bits(&got),
                        bits(&want),
                        "{} vs oracle {dims:?} relu {relu} bt {transposed}",
                        schedule.id()
                    );
                    let base = hw.dispatch(&baseline, &a, &b, &initial).result.unwrap();
                    assert_eq!(
                        bits(&got),
                        bits(&base),
                        "{} vs baseline {dims:?}",
                        schedule.id()
                    );
                    cells.push((schedule.id(), dims, relu, transposed));
                }
            }
        }
    }
    println!("exact schedule cells: {}", cells.len());

    // Faults: same first-consuming-output key as the baseline and the brute-force reference.
    let big = 1.0e30f32;
    let fault_cases: &[FaultCase] = &[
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
        (
            (1, 130, 129, 131),
            vec![('a', 130 * 129 - 1, f32::INFINITY), ('b', 5000, f32::NAN)],
        ),
        ((1, 70, 70, 70), vec![('a', 69 * 70 + 69, f32::NAN)]),
    ];
    let mut faults = 0;
    for schedule in &schedules {
        for (dims, edits) in fault_cases {
            let shape = shape_of(*dims);
            let [a_n, b_n, c_n] = shape.elements().unwrap();
            for transposed in [false, true] {
                let (mut a, mut b) = (data(a_n as usize, 41), data(b_n as usize, 42));
                for &(which, index, value) in edits {
                    if which == 'a' {
                        a[index] = value;
                    } else {
                        b[index] = value;
                    }
                }
                let expected = first_fault(shape, &a, &b, transposed).expect("a fault exists");
                let (_, program) = hw.lower(shape, true, transposed, schedule);
                let run = hw.dispatch(&program, &a, &b, &vec![3.5f32; c_n as usize]);
                let failure = run.result.unwrap_err();
                assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
                assert!(
                    failure
                        .detail
                        .contains(&format!("logical index {expected};")),
                    "{} {dims:?} bt {transposed}: {failure}",
                    schedule.id()
                );
                assert!(!run.valid_after, "a faulted C is invalid");
                faults += 1;
            }
        }
    }
    println!("exact schedule fault cells: {faults}");
    receipt(
        "sm120-exact-schedules-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-sched-exact-hardware-receipt",
            "tasks": ["P006-T02"],
            "acceptance": ["K014-AC04", "K006-AC03"],
            "device": hw.device.name,
            "driverVersion": hw.device.driver_version,
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick(),
            "schedules": schedules.iter().map(Schedule::id).collect::<Vec<_>>(),
            "oracle": "independent naive matmul, separate multiply/add ascending k, bit-for-bit; also bit-identical to the baseline 8x8 kernel; faults equal the brute-force first consuming output",
            "shapeCells": cells.len(),
            "faultCells": faults,
        }),
    );
    hw.close();
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_every_exact_search_space_schedule_is_bit_identical() {
    let mut hw = Hw::open();
    let space = exact_space(&hw.caps);
    let shapes: &[(u32, u32, u32, u32)] = if quick() {
        &[(1, 70, 70, 70), (1, 17, 33, 21)]
    } else {
        &[
            (1, 70, 70, 70),
            (1, 129, 40, 131),
            (2, 33, 17, 65),
            (1, 1, 64, 130),
            (1, 130, 3, 1),
        ]
    };
    let mut cells = 0usize;
    for schedule in &space {
        for (relu, transposed) in [(false, false), (true, true)] {
            for &dims in shapes {
                let shape = shape_of(dims);
                let [a_n, b_n, c_n] = shape.elements().unwrap();
                let (a, b) = (data(a_n as usize, 5), data(b_n as usize, 6));
                let want = naive(shape, &a, &b, relu, transposed);
                let (_, program) = hw.lower(shape, relu, transposed, schedule);
                let got = hw
                    .dispatch(&program, &a, &b, &vec![9.0; c_n as usize])
                    .result
                    .unwrap();
                assert_eq!(bits(&got), bits(&want), "{} {dims:?}", schedule.id());
                cells += 1;
            }
        }
    }
    println!("full exact space: {} schedules, {cells} cells", space.len());
    receipt(
        "sm120-exact-space-sweep-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-sched-exact-space-sweep",
            "tasks": ["P006-T02", "P006-T04"],
            "acceptance": ["K016-AC02"],
            "device": hw.device.name,
            "schedules": space.iter().map(Schedule::id).collect::<Vec<_>>(),
            "shapes": shapes,
            "cells": cells,
            "claim": "every schedule the tuner may select is bit-identical to the independent oracle on these ragged shapes",
        }),
    );
    hw.close();
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_resource_reports_for_every_scheduled_family_are_retained() {
    let hw = Hw::open();
    let mut rows = Vec::new();
    let mut all: Vec<Schedule> = vec![Schedule::Baseline8x8];
    all.extend(selected());
    for input in [MmaInput::F16, MmaInput::Bf16] {
        all.extend(mma_space(&hw.caps, input).into_iter().step_by(5));
    }
    for schedule in &all {
        for transposed in [false, true] {
            let (_, program) = hw.lower(shape_of((1, 100, 70, 90)), true, transposed, schedule);
            let ptx = program.kernels()[0]
                .compile_ptx(std::path::Path::new("llc"))
                .unwrap();
            let report = ptx.resource_report(std::path::Path::new("ptxas")).unwrap();
            let plan = schedule.check(&hw.caps).unwrap();
            assert_eq!(
                report.shared_bytes,
                plan.shared_bytes,
                "{}: the planner's shared bytes must equal ptxas's",
                schedule.id()
            );
            assert_eq!(report.barriers, 1, "one named barrier per kernel");
            rows.push(json!({
                "schedule": schedule.id(),
                "rightTransposed": transposed,
                "class": schedule.class(),
                "numeric": schedule.numeric().as_str(),
                "threads": plan.threads,
                "plannedSharedBytes": plan.shared_bytes,
                "stages": plan.stages,
                "barriersPerKBlock": plan.barriers_per_k_block,
                "registers": report.registers,
                "sharedBytes": report.shared_bytes,
                "constantBytes": report.constant_bytes,
                "stackFrameBytes": report.stack_frame_bytes,
                "spillStoreBytes": report.spill_store_bytes,
                "spillLoadBytes": report.spill_load_bytes,
                "ptxasReport": report.raw,
            }));
        }
    }
    receipt(
        "ptxas-resource-reports-2026-11-14.json",
        json!({"schemaVersion": 1, "tool": "ptxas -v (pinned 12.9.86), sm_120", "reports": rows}),
    );
    println!("{} resource reports", rows.len());
}

// ------------------------------------------------------------------ T03: tensor-core modes

/// Data families chosen to stress the contract: ordinary, wide dynamic range, exact
/// cancellation, f16-subnormal magnitudes, near the f16 maximum, and full-mantissa fractions.
fn mma_data(kind: &str, count: usize, seed: u64) -> Vec<f32> {
    let mut rng = reference::Rng(seed | 1);
    (0..count)
        .map(|i| match kind {
            "uniform" => f32::from(rng.next() as i16) / 2048.0,
            "wide" => {
                let e = (rng.next() % 21) as i32 - 10;
                let m = 1.0 + (rng.next() % 1000) as f32 / 1000.0;
                let sign = if rng.next() & 1 == 1 { -1.0 } else { 1.0 };
                sign * m * f32::powi(2.0, e)
            }
            "cancel" => {
                let v = f32::from((rng.next() % 4096) as i16) / 64.0;
                if i % 2 == 0 { v } else { -v }
            }
            "tiny" => {
                (1.0 + (rng.next() % 4096) as f32 / 4096.0)
                    * 1.0e-5
                    * if rng.next() & 1 == 1 { -1.0 } else { 1.0 }
            }
            "large" => {
                (100.0 + (rng.next() % 60000) as f32) * if rng.next() & 1 == 1 { -1.0 } else { 1.0 }
            }
            "fraction" => {
                f32::from_bits((rng.next() & 0x007f_ffff) | 0x3f80_0000)
                    * if rng.next() & 1 == 1 { -1.0 } else { 1.0 }
            }
            other => panic!("{other}"),
        })
        .collect()
}
const MMA_KINDS: [&str; 6] = ["uniform", "wide", "cancel", "tiny", "large", "fraction"];

fn mma_samples(caps: &khan::gpu_tile_sched::TargetCaps, input: MmaInput) -> Vec<Schedule> {
    let all = mma_space(caps, input);
    if std::env::var("KHAN_GPU_SCHED_FULL").as_deref() == Ok("1") {
        return all;
    }
    // A fixed spread over the space: every warp layout, both K blocks, small and large tiles.
    all.iter()
        .copied()
        .step_by(if quick() { 17 } else { 7 })
        .collect()
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_mma_modes_stay_within_the_tolerance_contract_and_are_deterministic_and_not_bit_exact() {
    let mut hw = Hw::open();
    let shapes: &[(u32, u32, u32, u32)] = if quick() {
        &[
            (1, 1, 1, 1),
            (1, 17, 5, 3),
            (1, 33, 129, 31),
            (3, 5, 7, 9),
            (1, 70, 0, 70),
            (1, 130, 129, 131),
        ]
    } else {
        &[
            (1, 1, 1, 1),
            (1, 17, 5, 3),
            (1, 33, 129, 31),
            (1, 130, 129, 131),
            (3, 5, 7, 9),
            (2, 17, 9, 10),
            (1, 64, 64, 64),
            (1, 100, 4099, 7),
            (1, 70, 0, 70),
            (1, 0, 5, 5),
            (1, 1, 20_000, 1),
            (1, 200, 199, 197),
            (1, 8, 8, 8),
            (1, 16, 16, 16),
            (1, 17, 17, 17),
            (1, 1, 17, 130),
        ]
    };
    let mut worst_overall = 0.0f64;
    let mut worst_unit_overall = 0.0f64;
    let mut cells = 0usize;
    let mut differs_from_exact = 0usize;
    let mut rows = Vec::new();
    for input in [MmaInput::F16, MmaInput::Bf16] {
        for schedule in mma_samples(&hw.caps, input) {
            for (relu, transposed) in [(false, false), (true, true), (false, true)] {
                for &dims in shapes {
                    let shape = shape_of(dims);
                    let [a_n, b_n, c_n] = shape.elements().unwrap();
                    let empty = c_n == 0;
                    for kind in MMA_KINDS {
                        if (kind == "tiny" && input == MmaInput::Bf16) && false {
                            continue;
                        }
                        let a = mma_data(kind, a_n as usize, 11 + u64::from(dims.1));
                        let b = mma_data(kind, b_n as usize, 13 + u64::from(dims.3));
                        let (_, program) = hw.lower(shape, relu, transposed, &schedule);
                        let initial = vec![1.5f32; c_n as usize];
                        let run = hw.dispatch(&program, &a, &b, &initial);
                        if empty {
                            assert_eq!(bits(&run.result.unwrap()), bits(&initial));
                            continue;
                        }
                        let reference = mma_reference(shape, &a, &b, transposed, input)
                            .expect("these data families round to finite values");
                        let got = run.result.unwrap_or_else(|e| {
                            panic!(
                                "{} {dims:?} {kind} relu {relu} bt {transposed}: {e}",
                                schedule.id()
                            )
                        });
                        let (ratio, unit) = check_tolerance(&got, &reference, shape.k, relu);
                        worst_overall = worst_overall.max(ratio);
                        worst_unit_overall = worst_unit_overall.max(unit);
                        // Deterministic on one device and cubin: a second run is bit-identical.
                        let again = hw.dispatch(&program, &a, &b, &initial).result.unwrap();
                        assert_eq!(
                            bits(&got),
                            bits(&again),
                            "{} is not deterministic",
                            schedule.id()
                        );
                        // Not a bit-identity mode: count cells that differ from the exact result.
                        let exact = naive(shape, &a, &b, relu, transposed);
                        if bits(&got) != bits(&exact) {
                            differs_from_exact += 1;
                        }
                        cells += 1;
                        if cells.is_multiple_of(9) {
                            rows.push(json!({
                                "schedule": schedule.id(), "dims": dims, "kind": kind, "relu": relu,
                                "rightTransposed": transposed, "toleranceRatio": ratio, "errorInF32Roundoffs": unit,
                            }));
                        }
                    }
                }
            }
        }
    }
    println!(
        "mma cells {cells}; worst error/tolerance {worst_overall:.4}; worst error in 2^-24*sum|a'b'| units {worst_unit_overall:.3}; cells differing from the exact result {differs_from_exact}"
    );
    assert!(worst_overall <= 1.0);
    assert!(
        differs_from_exact > 0,
        "an mma mode must not be silently bit-identical; the contract is a tolerance"
    );
    receipt(
        "sm120-mma-tolerance-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-mma-tolerance-hardware-receipt",
            "tasks": ["P006-T03"],
            "acceptance": ["K006-AC03", "K008-AC04"],
            "device": hw.device.name,
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "contract": "|c - p| <= (K+1) * 2^-23 * sum|a'b'| + 2^-126 over inputs rounded to the 16-bit type (RNE), f64 reference; reduction order unspecified",
            "cells": cells,
            "worstErrorOverTolerance": worst_overall,
            "worstErrorInF32RoundoffsOfAbsSum": worst_unit_overall,
            "cellsDifferingFromExactMode": differs_from_exact,
            "sampledRows": rows,
        }),
    );
    hw.close();
}

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_mma_modes_fault_on_exactly_the_documented_inputs() {
    let mut hw = Hw::open();
    let big = 1.0e30f32;
    let schedules: Vec<Schedule> = [MmaInput::F16, MmaInput::Bf16]
        .into_iter()
        .flat_map(|i| {
            mma_space(&hw.caps, i)
                .into_iter()
                .step_by(23)
                .collect::<Vec<_>>()
        })
        .collect();
    let cases: &[FaultCase] = &[
        ((1, 9, 9, 9), vec![('a', 40, f32::NAN)]),
        ((1, 9, 9, 9), vec![('b', 13, f32::INFINITY)]),
        (
            (1, 17, 5, 3),
            vec![('b', 7, f32::NEG_INFINITY), ('a', 80, f32::NAN)],
        ),
        ((3, 5, 7, 9), vec![('a', 100, f32::INFINITY)]),
        ((1, 1, 1, 1), vec![('a', 0, f32::NAN)]),
        (
            (1, 130, 129, 131),
            vec![('a', 130 * 129 - 1, f32::INFINITY), ('b', 5000, f32::NAN)],
        ),
        // A finite f32 that does not fit f16 (65520 rounds to infinity) faults in f16 mode only;
        // bf16 keeps the f32 exponent range and computes it.
        ((1, 9, 9, 9), vec![('a', 40, 70000.0)]),
        ((1, 9, 9, 9), vec![('b', 20, -65520.0)]),
        // A product that overflows f32 makes the accumulator non-finite: the output's own key.
        ((1, 9, 9, 9), vec![('a', 0, big), ('b', 0, big)]),
        ((1, 8, 8, 8), vec![('a', 63, big), ('b', 63, big)]),
    ];
    let mut checked = 0;
    let mut f16_only = 0;
    for schedule in &schedules {
        let Schedule::Mma(m) = schedule else {
            unreachable!()
        };
        for (dims, edits) in cases {
            let shape = shape_of(*dims);
            let [a_n, b_n, c_n] = shape.elements().unwrap();
            for transposed in [false, true] {
                let (mut a, mut b) = (data(a_n as usize, 41), data(b_n as usize, 42));
                for &(which, index, value) in edits {
                    if which == 'a' {
                        a[index] = value
                    } else {
                        b[index] = value
                    }
                }
                let input_fault = first_mma_input_fault(shape, &a, &b, transposed, m.input);
                // Overflow of a product (1e30 * 1e30): the output whose dot product consumes both.
                let overflow = {
                    let (m_, k, n) = (shape.m as usize, shape.k as usize, shape.n as usize);
                    let mut first = None;
                    'scan: for z in 0..shape.batch as usize {
                        for i in 0..m_ {
                            for j in 0..n {
                                for q in 0..k {
                                    let l = a[(z * m_ + i) * k + q];
                                    let r = if transposed {
                                        b[(z * n + j) * k + q]
                                    } else {
                                        b[(z * k + q) * n + j]
                                    };
                                    if l.is_finite()
                                        && r.is_finite()
                                        && (f64::from(l) * f64::from(r)).abs() > f64::from(f32::MAX)
                                    {
                                        first = Some(((z * m_ + i) * n + j) as u32);
                                        break 'scan;
                                    }
                                }
                            }
                        }
                    }
                    first
                };
                let expected = match (input_fault, overflow) {
                    (Some(x), Some(y)) => Some(x.min(y)),
                    (x, y) => x.or(y),
                };
                let (_, program) = hw.lower(shape, true, transposed, schedule);
                let run = hw.dispatch(&program, &a, &b, &vec![3.5f32; c_n as usize]);
                match expected {
                    Some(index) => {
                        let failure = run.result.unwrap_err();
                        assert_eq!(failure.kind, ErrorKind::Numeric, "{failure}");
                        assert!(
                            failure.detail.contains(&format!("logical index {index};")),
                            "{} {dims:?} bt {transposed}: {failure}",
                            schedule.id()
                        );
                        assert!(!run.valid_after);
                        checked += 1;
                    }
                    None => {
                        // The input fits the type (bf16 for 70000): the result is computed and
                        // inside the tolerance contract.
                        f16_only += 1;
                        let reference = mma_reference(shape, &a, &b, transposed, m.input).unwrap();
                        check_tolerance(&run.result.unwrap(), &reference, shape.k, true);
                    }
                }
            }
        }
    }
    println!("mma fault cells {checked}; fits-the-type cells {f16_only}");
    assert!(
        checked > 0 && f16_only > 0,
        "both fault and fits-the-type outcomes were exercised"
    );
    receipt(
        "sm120-mma-fault-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-mma-fault-hardware-receipt",
            "tasks": ["P006-T03"],
            "contract": "NaN/infinity input or an input that rounds to infinity in the 16-bit type faults the first consuming output; a non-finite final accumulator faults its own output; a partial-sum overflow that is later cancelled is order dependent and not promised",
            "faultCells": checked,
            "fitsTheTypeCells": f16_only,
        }),
    );
    hw.close();
}

// ------------------------------------------------------------------ T04: bounded tuning on the device

#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_bounded_tuner_validates_times_caches_and_invalidates() {
    let mut hw = Hw::open();
    let mut receipts = Vec::new();
    for (mode, shape_dims) in [
        (NumericMode::ExactF32, (1u32, 200u32, 199u32, 197u32)),
        (NumericMode::MmaBf16F32, (1, 200, 199, 197)),
    ] {
        let shape = shape_of(shape_dims);
        let request = Request {
            shape,
            relu: false,
            right_transposed: false,
            mode,
        };
        let [a_n, b_n, _] = shape.elements().unwrap();
        let (a, b) = if mode.is_exact() {
            (data(a_n as usize, 3), data(b_n as usize, 4))
        } else {
            (
                mma_data("uniform", a_n as usize, 3),
                mma_data("uniform", b_n as usize, 4),
            )
        };
        let expected = naive(shape, &a, &b, false, false);
        let reference = mode
            .input()
            .map(|input| mma_reference(shape, &a, &b, false, input).unwrap());
        let tile = checked(shape, false, false);
        let key = tune_key(
            &hw,
            &tile,
            request,
            "oracle:independent-naive-or-f64|timing:median-of-5-batches-of-20",
        );
        let caps = hw.caps;
        let budget = TuneBudget {
            max_trials: 10,
            max_host_time: Duration::from_secs(600),
            max_compile_time: Duration::from_secs(600),
            max_requested_bytes: 64 << 20,
            max_outstanding_jobs: 1,
        };
        let mut runner = HwRunner {
            hw: &mut hw,
            request,
            a: a.clone(),
            b: b.clone(),
            expected: expected.clone(),
            reference: reference.clone(),
            iterations: 20,
            batches: 5,
        };
        let report = tune(&request, &caps, &budget, &mut runner).unwrap();
        let timed = report
            .trials
            .iter()
            .filter(|t| matches!(t.outcome, Outcome::Timed(_)))
            .count();
        assert_eq!(
            timed, 10,
            "exactly the trial ceiling was attempted and every candidate validated"
        );
        assert!(
            report
                .trials
                .iter()
                .all(|t| !matches!(t.outcome, Outcome::Wrong(_))),
            "{:?}",
            report.trials
        );
        assert_eq!(report.stopped, Some(StopReason::Trials));
        let (winner, time) = report.winner.unwrap();
        assert_eq!(winner.numeric(), mode);
        // The winner is the fastest validated trial.
        for t in &report.trials {
            if let Outcome::Timed(d) = t.outcome {
                assert!(time <= d);
            }
        }
        let dir = std::env::temp_dir().join(format!(
            "khan-hw-tune-{}-{}",
            std::process::id(),
            mode.as_str()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Cache::new(&dir);
        cache.store(&key, &report).unwrap();
        assert_eq!(
            cache.lookup(&key),
            Lookup::Hit {
                schedule: winner,
                timing: time
            }
        );
        // A different device identity or driver invalidates it.
        let mut other = key.clone();
        other.driver_version += 1;
        assert_eq!(cache.lookup(&other), Lookup::Miss);
        let mut other = key.clone();
        other.device_name = format!("{} (another device)", key.device_name);
        assert_eq!(cache.lookup(&other), Lookup::Miss);
        // Resolution with the warm cache runs nothing and reproduces the winner.
        let mut idle = HwRunner {
            hw: &mut hw,
            request,
            a: a.clone(),
            b: b.clone(),
            expected: expected.clone(),
            reference: reference.clone(),
            iterations: 1,
            batches: 1,
        };
        let resolved = resolve(
            &request,
            &caps,
            Some(Tuning {
                budget,
                runner: &mut idle,
                key: key.clone(),
                cache: &cache,
            }),
        )
        .unwrap();
        assert_eq!(resolved.source, Source::Cache);
        assert_eq!(resolved.schedule, winner);
        // The deterministic heuristic never consults the device or the cache and is the fallback.
        let heuristic = select(&request, &caps).unwrap();
        assert_eq!(
            resolve(&request, &caps, None).unwrap().schedule,
            heuristic.schedule
        );
        // A host-time ceiling really stops a search of the same space.
        let tight = TuneBudget {
            max_trials: 1000,
            max_host_time: Duration::from_secs(4),
            ..budget
        };
        let mut runner = HwRunner {
            hw: &mut hw,
            request,
            a: a.clone(),
            b: b.clone(),
            expected,
            reference,
            iterations: 20,
            batches: 5,
        };
        let started = std::time::Instant::now();
        let stopped = tune(&request, &caps, &tight, &mut runner).unwrap();
        assert_eq!(stopped.stopped, Some(StopReason::HostTime));
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "stopped soon after the 4 s ceiling"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        receipts.push(json!({
            "mode": mode.as_str(),
            "shape": shape_dims,
            "heuristicChoice": heuristic.schedule.id(),
            "heuristicRecord": heuristic.record(),
            "winner": winner.id(),
            "winnerTimeNs": time.as_nanos() as u64,
            "trials": report.trials.iter().map(|t| json!({
                "schedule": t.schedule.id(),
                "outcome": format!("{:?}", t.outcome),
                "compileMs": t.compile_time.as_millis() as u64,
                "hostMs": t.host_time.as_millis() as u64,
            })).collect::<Vec<_>>(),
            "tunedTrialCeiling": 10,
            "hostTimeCeilingRun": {
                "ceilingSeconds": 4,
                "stopReason": format!("{:?}", stopped.stopped),
                "trialsRecorded": stopped.trials.len(),
                "timedTrials": stopped.trials.iter().filter(|t| matches!(t.outcome, Outcome::Timed(_))).count(),
                "totalHostSeconds": stopped.total_host_time.as_secs_f64(),
            },
        }));
    }
    receipt(
        "sm120-tuner-receipt.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-tuner-hardware-receipt",
            "tasks": ["P006-T04"],
            "acceptance": ["K016-AC01", "K016-AC02", "K016-AC03"],
            "device": hw.device.name,
            "timing": "wall time per production invocation, median of 5 batches of 20 (a ranking signal for the tuner, not a benchmark claim)",
            "runs": receipts,
        }),
    );
    hw.close();
}

// ------------------------------------------------------------------ exploratory schedule timing

/// Exploratory timing of every schedule of both search spaces on the preregistered benchmark
/// shapes. This is what the heuristic's tie-breaks were informed by; it is NOT the benchmark
/// (the preregistered balanced-pair run in `tools/gpu_sched_bench.py` is) and the receipt says so.
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_exploratory_timing_of_every_schedule() {
    let mut hw = Hw::open();
    type Dims = (u32, u32, u32, u32);
    let cases: [(&str, Dims); 3] = [
        ("sq1024", (1, 1024, 1024, 1024)),
        ("ragged1000", (1, 1000, 1000, 1000)),
        ("batched16x256", (16, 256, 256, 256)),
    ];
    let mut rows = Vec::new();
    for (name, dims) in cases {
        let shape = shape_of(dims);
        let [a_n, b_n, c_n] = shape.elements().unwrap();
        let (a, b) = (
            mma_data("uniform", a_n as usize, 101),
            mma_data("uniform", b_n as usize, 202),
        );
        let initial = vec![0.5f32; c_n as usize];
        let mut all: Vec<Schedule> = exact_space(&hw.caps);
        for input in [MmaInput::F16, MmaInput::Bf16] {
            all.extend(mma_space(&hw.caps, input));
        }
        if quick() {
            all = all.into_iter().step_by(9).collect();
        }
        for schedule in all {
            let (_, program) = hw.lower(shape, false, false, &schedule);
            let time = hw.time(&program, &a, &b, &initial, 20, 5);
            rows.push(json!({"case": name, "schedule": schedule.id(), "numeric": schedule.numeric().as_str(), "medianNsPerInvocation": time.as_nanos() as u64}));
        }
        println!("{name}: {} rows so far", rows.len());
    }
    receipt(
        "sm120-exploratory-schedule-timing.json",
        json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-sched-exploratory-timing",
            "status": "EXPLORATORY: informed the heuristic tie-breaks; not a benchmark, no statistical protocol, no outputs validated here (validation is in the sweep tests)",
            "device": hw.device.name,
            "timing": "median of 5 batches of 20 production invocations, wall time per invocation, includes launch, completion wait and fault readback",
            "rows": rows,
        }),
    );
    hw.close();
}
