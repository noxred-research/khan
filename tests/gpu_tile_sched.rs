//! P006-T02/T03/T04 without a device: the capability model and legality checks, the
//! deterministic heuristic (K016-AC01), the analytic bank-conflict model, the rounding oracle,
//! and the emitted LLVM/PTX structure of every scheduled kernel family (barrier scope and
//! participation, `cp.async` arrival/wait counts, `mma.sync` counts, portable-versus-specialized
//! artifacts; K014-AC04, K008-AC04). Device behaviour is in `gpu_tile_sched_native.rs`.
use khan::gpu::NvidiaArchitecture;
use khan::gpu_tile::{self as tile, RightLayout};
use khan::gpu_tile_opt_nvptx::lower_scheduled;
use khan::gpu_tile_plan::MatmulShape;
use khan::gpu_tile_sched::*;
use khan::gpu_tile_tune::{Source, resolve};
use std::path::Path;

const NAMES: [&str; 3] = ["a", "b", "c"];
const SM80: NvidiaArchitecture = NvidiaArchitecture::Sm80;
const SM120: NvidiaArchitecture = NvidiaArchitecture::Sm120;

fn caps(architecture: NvidiaArchitecture) -> TargetCaps {
    TargetCaps::for_architecture(architecture)
}
fn rtx5090() -> TargetCaps {
    caps(SM120).with_device(170, 1024, 49152)
}
fn request(shape: MatmulShape, mode: NumericMode) -> Request {
    Request {
        shape,
        relu: false,
        right_transposed: false,
        mode,
    }
}
fn checked(shape: MatmulShape, relu: bool, transposed: bool) -> tile::CheckedTile {
    let right = if transposed {
        RightLayout::Transposed
    } else {
        RightLayout::Stored
    };
    tile::verify(tile::matmul_program(shape, relu, right, NAMES)).unwrap()
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// ------------------------------------------------------------------ heuristic (K016-AC01)

#[test]
fn heuristic_rules_cover_empty_k_zero_launch_bound_and_large_shapes() {
    let c = rtx5090();
    let d = select(
        &request(MatmulShape::rank2(0, 9, 9), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    assert_eq!(
        (d.schedule, d.reason),
        (Schedule::Baseline8x8, "empty-output")
    );
    let d = select(
        &request(MatmulShape::rank3(0, 9, 9, 9), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    assert_eq!(d.reason, "empty-output");
    let d = select(
        &request(MatmulShape::rank2(300, 0, 300), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    assert_eq!((d.schedule, d.reason), (Schedule::Baseline8x8, "k-zero"));
    let d = select(
        &request(MatmulShape::rank2(8, 8, 8), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    assert_eq!(
        (d.schedule, d.reason),
        (Schedule::Baseline8x8, "launch-bound")
    );
    // Exactly at the launch-bound threshold the baseline stops being chosen.
    let at = SMALL_WORK_MACS;
    let side = (at as f64).cbrt().ceil() as u32 + 1;
    let d = select(
        &request(
            MatmulShape::rank2(side * 8, side, side * 8),
            NumericMode::ExactF32,
        ),
        &c,
    )
    .unwrap();
    assert!(matches!(d.schedule, Schedule::Tiled(_)), "{}", d.record());

    let big = select(
        &request(MatmulShape::rank2(1024, 1024, 1024), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    let Schedule::Tiled(t) = big.schedule else {
        panic!("{}", big.record())
    };
    assert_eq!(big.reason, "fills-device-low-waste-largest-tile");
    assert_eq!(
        (t.bm, t.bn),
        (64, 64),
        "the largest tile that still gives every multiprocessor a workgroup"
    );
    assert_eq!(t.bk, PREFERRED_K_BLOCK);
    assert_eq!(t.padding, Padding::Padded);
    assert_eq!(big.ranked[0], big.schedule);
    // Few workgroups cannot fill the device: the most workgroups win instead of the largest tile.
    let skinny = select(
        &request(MatmulShape::rank2(48, 4096, 48), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    assert_eq!(
        skinny.reason,
        "cannot-fill-device-most-workgroups",
        "{}",
        skinny.record()
    );
}

#[test]
fn heuristic_is_a_pure_function_across_calls_threads_and_orderings() {
    let c = rtx5090();
    let shapes: Vec<MatmulShape> = [
        (1, 1024, 1024, 1024),
        (1, 130, 129, 131),
        (6, 65, 66, 67),
        (1, 1, 4096, 200),
        (1, 512, 32, 512),
    ]
    .iter()
    .map(|&(b, m, k, n)| {
        if b == 1 {
            MatmulShape::rank2(m, k, n)
        } else {
            MatmulShape::rank3(b, m, k, n)
        }
    })
    .collect();
    let serial: Vec<String> = shapes
        .iter()
        .map(|&s| {
            select(&request(s, NumericMode::ExactF32), &c)
                .unwrap()
                .record()
        })
        .collect();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let shapes = shapes.clone();
            std::thread::spawn(move || {
                // Different evaluation orders per thread.
                let mut out = vec![String::new(); shapes.len()];
                let mut order: Vec<usize> = (0..shapes.len()).collect();
                if i % 2 == 1 {
                    order.reverse();
                }
                for k in order {
                    out[k] = select(&request(shapes[k], NumericMode::ExactF32), &rtx5090())
                        .unwrap()
                        .record();
                }
                out
            })
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().unwrap(), serial);
    }
    // The decision is recorded: an identity digest binds request, target and result.
    let a = select(&request(shapes[0], NumericMode::ExactF32), &c).unwrap();
    let b = select(&request(shapes[0], NumericMode::ExactF32), &caps(SM120)).unwrap();
    assert_ne!(
        a.identity(),
        b.identity(),
        "a different target is a different decision identity"
    );
    assert_eq!(
        a.identity(),
        select(&request(shapes[0], NumericMode::ExactF32), &c)
            .unwrap()
            .identity()
    );
}

#[test]
fn heuristic_golden_decisions_pin_the_scoring_and_revision() {
    // Changing the scoring, spaces or tie-breaks changes these records: that is a schedule
    // revision (`gpu_tile_tune::SCHEDULE_REVISION`) and must be a deliberate edit.
    let c = rtx5090();
    let cases = [
        (
            MatmulShape::rank2(1024, 1024, 1024),
            "tiled-64x64x16-t4x4-sync-padded",
        ),
        (
            MatmulShape::rank2(130, 129, 131),
            "tiled-16x16x8-t2x2-sync-padded",
        ),
        (MatmulShape::rank2(8, 8, 8), "baseline-8x8x8-w64"),
    ];
    for (shape, want) in cases {
        let d = select(&request(shape, NumericMode::ExactF32), &c).unwrap();
        assert_eq!(d.schedule.id(), want, "{}", d.record());
    }
}

#[test]
fn heuristic_properties_over_random_shapes() {
    let c = rtx5090();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut seen_classes = std::collections::BTreeSet::new();
    for _ in 0..3000 {
        let pick = |rng: &mut Rng| -> u32 {
            match rng.below(4) {
                0 => rng.below(10) as u32,
                1 => 1 << rng.below(11),
                2 => (1u32 << rng.below(10)) + rng.below(3) as u32 - 1,
                _ => rng.below(700) as u32,
            }
        };
        let (m, k, n) = (pick(&mut rng), pick(&mut rng), pick(&mut rng));
        let batch = 1 + rng.below(4) as u32;
        let shape = MatmulShape::rank3(batch, m, k, n);
        for mode in [
            NumericMode::ExactF32,
            NumericMode::MmaF16F32,
            NumericMode::MmaBf16F32,
        ] {
            let Ok(d) = select(&request(shape, mode), &c) else {
                // Only an oversized plan may refuse.
                assert!(shape.elements().unwrap().iter().any(|&e| e > 1_048_576) || batch > 65_535);
                continue;
            };
            // Always admissible on the target, never another numeric mode.
            d.schedule.check(&c).unwrap();
            assert_eq!(
                d.schedule.numeric(),
                if d.reason == "empty-output" && mode != NumericMode::ExactF32 {
                    d.schedule.numeric()
                } else {
                    mode
                }
            );
            if mode == NumericMode::ExactF32 {
                assert!(!matches!(d.schedule, Schedule::Mma(_)));
            } else {
                assert!(matches!(d.schedule, Schedule::Mma(_)), "{}", d.record());
            }
            // Deterministic: a second evaluation is identical.
            assert_eq!(
                d.record(),
                select(&request(shape, mode), &c).unwrap().record()
            );
            seen_classes.insert(d.reason);
            if let Schedule::Tiled(t) = d.schedule {
                assert!(t.bk <= shape.k.max(1).next_power_of_two().max(8));
                assert!(t.copy == CopyKind::Sync || shape.k >= 2 * t.bk);
            }
        }
    }
    for reason in [
        "empty-output",
        "k-zero",
        "launch-bound",
        "fills-device-low-waste-largest-tile",
        "cannot-fill-device-most-workgroups",
        "every-candidate-wasteful-least-waste",
    ] {
        assert!(
            seen_classes.contains(reason),
            "{reason} never exercised: {seen_classes:?}"
        );
    }
}

#[test]
fn heuristic_on_an_older_target_never_uses_cp_async_or_tensor_cores() {
    let c = caps(NvidiaArchitecture::Sm70);
    let d = select(
        &request(MatmulShape::rank2(1024, 1024, 1024), NumericMode::ExactF32),
        &c,
    )
    .unwrap();
    let Schedule::Tiled(t) = d.schedule else {
        panic!("{}", d.record())
    };
    assert_eq!(t.copy, CopyKind::Sync);
    assert_eq!(d.schedule.class(), "portable-exact");
    for s in &d.ranked {
        assert_eq!(s.class(), "portable-exact");
    }
    for mode in [NumericMode::MmaF16F32, NumericMode::MmaBf16F32] {
        let err = select(&request(MatmulShape::rank2(64, 64, 64), mode), &c).unwrap_err();
        assert_eq!(err.code, "E0517");
        assert!(err.message.contains("not substituted"), "{}", err.message);
        assert!(err.message.contains("sm_70"), "{}", err.message);
    }
    // An oversized plan is refused by the planner before any schedule is considered.
    let err = select(
        &request(MatmulShape::rank2(2000, 2000, 2000), NumericMode::ExactF32),
        &rtx5090(),
    )
    .unwrap_err();
    assert_eq!(err.code, "E0514");
}

#[test]
fn untuned_resolution_is_exactly_the_heuristic_and_names_no_cache_or_runner() {
    let c = rtx5090();
    let r = request(MatmulShape::rank2(700, 300, 500), NumericMode::ExactF32);
    let resolved = resolve(&r, &c, None).unwrap();
    assert_eq!(resolved.source, Source::Heuristic);
    assert_eq!(resolved.schedule, select(&r, &c).unwrap().schedule);
    assert_eq!(
        resolved.heuristic.record(),
        select(&r, &c).unwrap().record()
    );
}

// ------------------------------------------------------------------ capability and legality

#[test]
fn checks_refuse_unavailable_instructions_with_no_fallback_and_bad_geometry() {
    let mma = Schedule::Mma(MmaSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        warps_m: 2,
        warps_n: 2,
        input: MmaInput::Bf16,
    });
    let cp = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    });
    let old = caps(NvidiaArchitecture::Sm70);
    let err = mma.check(&old).unwrap_err();
    assert_eq!(err.code, "E0517");
    assert!(
        err.message.contains("tensor-core") && err.message.contains("no silent fallback"),
        "{}",
        err.message
    );
    let err = cp.check(&old).unwrap_err();
    assert!(err.message.contains("cp.async"), "{}", err.message);
    for architecture in [SM80, NvidiaArchitecture::Sm90, SM120] {
        mma.check(&caps(architecture)).unwrap();
        cp.check(&caps(architecture)).unwrap();
    }
    // A capability flag overrides the architecture table in the same direction.
    let mut no_mma = caps(SM120);
    no_mma.mma_m16n8k16 = false;
    assert!(mma.check(&no_mma).is_err());
    let mut no_async = caps(SM120);
    no_async.cp_async = false;
    assert!(cp.check(&no_async).is_err());
    // Geometry: tiles outside the space, thread counts, uneven cooperative loads, limits.
    let bad = |t: TiledSchedule| Schedule::Tiled(t).check(&caps(SM120)).unwrap_err().message;
    let base = TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Padded,
    };
    assert!(bad(TiledSchedule { bm: 24, ..base }).contains("outside the tiled schedule space"));
    assert!(bad(TiledSchedule { bk: 4, ..base }).contains("outside the tiled schedule space"));
    assert!(
        bad(TiledSchedule {
            bm: 16,
            bn: 16,
            tm: 4,
            tn: 4,
            ..base
        })
        .contains("threads")
    );
    assert!(
        bad(TiledSchedule {
            bm: 64,
            bn: 64,
            tm: 1,
            tn: 1,
            ..base
        })
        .contains("threads")
    );
    let limited = caps(SM120).with_device(170, 1024, 4096);
    let big_shared = Schedule::Tiled(TiledSchedule {
        bm: 64,
        bn: 64,
        bk: 32,
        tm: 4,
        tn: 4,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    });
    assert!(
        big_shared
            .check(&limited)
            .unwrap_err()
            .message
            .contains("bytes of static shared memory")
    );
    let wide = Schedule::Tiled(TiledSchedule {
        bm: 64,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Padded,
    });
    assert!(
        wide.check(&caps(SM120).with_device(170, 128, 49152))
            .unwrap_err()
            .message
            .contains("threads")
    );
    // Device limits only ever tighten.
    let tight = caps(SM120).with_device(1, 99999, 99999);
    assert_eq!(tight.max_threads_per_block, 1024);
    assert_eq!(tight.max_shared_bytes_per_block, 48 * 1024);
}

#[test]
fn scheduled_lowering_refuses_unavailable_targets_before_any_tool_runs() {
    let tile = checked(MatmulShape::rank2(40, 40, 40), false, false);
    let mma = Schedule::Mma(MmaSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        warps_m: 2,
        warps_n: 2,
        input: MmaInput::F16,
    });
    let err = lower_scheduled(&tile, &mma, NvidiaArchitecture::Sm70).unwrap_err();
    assert_eq!(err.code, "E0517");
    let cp = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    });
    assert_eq!(
        lower_scheduled(&tile, &cp, NvidiaArchitecture::Sm70)
            .unwrap_err()
            .code,
        "E0517"
    );
    // The synchronous schedule and the baseline remain available on the older target.
    let sync = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Padded,
    });
    lower_scheduled(&tile, &sync, NvidiaArchitecture::Sm70).unwrap();
    lower_scheduled(&tile, &Schedule::Baseline8x8, NvidiaArchitecture::Sm70).unwrap();
}

#[test]
fn llc_itself_rejects_the_specialized_instructions_for_sm70_so_the_refusal_is_not_optional() {
    // Evidence that the capability gate matters: the pinned llc cannot select cp.async for sm_70.
    // (The test builds the offending IR by lowering for sm_80 and retargeting the text.)
    let tile = checked(MatmulShape::rank2(40, 40, 40), false, false);
    let cp = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    });
    let program = lower_scheduled(&tile, &cp, SM80).unwrap();
    let dir = std::env::temp_dir().join(format!("khan-sched-sm70-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ll = dir.join("k.ll");
    std::fs::write(&ll, program.kernels()[0].llvm_ir()).unwrap();
    let out = std::process::Command::new("llc")
        .args([
            "-mtriple=nvptx64-nvidia-cuda",
            "-mcpu=sm_70",
            "-mattr=+ptx60",
        ])
        .arg(&ll)
        .args(["-o"])
        .arg(dir.join("k.ptx"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "llc must reject cp.async for sm_70");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Cannot select"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn spaces_are_fixed_ordered_unique_and_admissible() {
    let c = rtx5090();
    let exact = exact_space(&c);
    assert_eq!(exact[0], Schedule::Baseline8x8);
    let unique: std::collections::BTreeSet<_> = exact.iter().collect();
    assert_eq!(unique.len(), exact.len());
    for s in &exact {
        s.check(&c).unwrap();
        assert_eq!(s.numeric(), NumericMode::ExactF32);
        if let Schedule::Tiled(t) = s {
            assert_eq!(
                t.padding,
                Padding::Padded,
                "the unpadded control is never searched"
            );
        }
    }
    for input in [MmaInput::F16, MmaInput::Bf16] {
        let mma = mma_space(&c, input);
        assert!(!mma.is_empty());
        for s in &mma {
            s.check(&c).unwrap();
            assert_eq!(s.numeric(), input.mode());
            assert_eq!(s.class(), "specialized-nvidia");
        }
        assert!(mma_space(&caps(NvidiaArchitecture::Sm70), input).is_empty());
    }
    assert_eq!(exact_space(&c), exact_space(&c));
    // Ids are unique and filesystem/identifier safe.
    let ids: std::collections::BTreeSet<String> = exact.iter().map(Schedule::id).collect();
    assert_eq!(ids.len(), exact.len());
    for id in ids {
        assert!(
            id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "{id}"
        );
    }
}

// ------------------------------------------------------------------ bank-conflict model

#[test]
fn bank_conflict_degree_counts_distinct_words_per_bank_and_broadcasts_identical_words() {
    assert_eq!(bank_conflict_degree(&(0..32).collect::<Vec<_>>()), 1);
    assert_eq!(
        bank_conflict_degree(&(0..32).map(|i| i * 2).collect::<Vec<_>>()),
        2
    );
    assert_eq!(
        bank_conflict_degree(&(0..32).map(|i| i * 32).collect::<Vec<_>>()),
        32
    );
    assert_eq!(
        bank_conflict_degree(&[7; 32]),
        1,
        "one word broadcast to all lanes"
    );
    assert_eq!(bank_conflict_degree(&[1, 33]), 2);
    assert_eq!(bank_conflict_degree(&[]), 1);
}

#[test]
fn padding_chosen_by_the_bank_model_never_worsens_and_usually_removes_conflicts() {
    // The pad is a pure function of the tile shape chosen by the analytic model over both right
    // layouts; it removes most but not all conflicts (2-way residuals remain for some tile
    // shapes), so the claim is "never worse, strictly better in aggregate, bounded at 2-way".
    let (mut better, mut equal, mut total) = (0, 0, 0);
    for t in exact_space(&rtx5090()).into_iter().filter_map(|s| match s {
        Schedule::Tiled(t) => Some(t),
        _ => None,
    }) {
        // One pad serves both right-operand layouts, so compare the worst over both layouts.
        let plain_t = TiledSchedule {
            padding: Padding::Unpadded,
            ..t
        };
        let worst = |t: &TiledSchedule| {
            let (x, y) = (tiled_bank_model(t, false), tiled_bank_model(t, true));
            SharedAccessModel {
                a_read: x.a_read.max(y.a_read),
                b_read: x.b_read.max(y.b_read),
                a_store: x.a_store.max(y.a_store),
                b_store: x.b_store.max(y.b_store),
            }
        };
        let (padded, plain) = (worst(&t), worst(&plain_t));
        // The pad minimizes the worst of an operand's read and store degree, so that is the
        // quantity that must not get worse (it may trade a store for a read).
        for (p, u, what) in [
            (
                padded.a_read.max(padded.a_store),
                plain.a_read.max(plain.a_store),
                "A worst",
            ),
            (
                padded.b_read.max(padded.b_store),
                plain.b_read.max(plain.b_store),
                "B worst",
            ),
        ] {
            assert!(p <= 2, "{t:?} {what}: padded degree {p}");
            assert!(p <= u, "{t:?} {what}: padding worsened {u} -> {p}");
        }
        let sum = |m: SharedAccessModel| m.a_read + m.b_read + m.a_store + m.b_store;
        total += 1;
        if sum(padded) < sum(plain) {
            better += 1;
        } else if sum(padded) == sum(plain) {
            equal += 1;
        }
    }
    assert!(
        better * 2 > total,
        "padding improved only {better} of {total} (equal {equal})"
    );
    // The unpadded control exhibits conflicts padding removes: some tile has a 4-way or worse
    // unpadded degree that the padded layout brings to at most 2-way.
    let worst_case = exact_space(&rtx5090())
        .into_iter()
        .filter_map(|s| match s {
            Schedule::Tiled(t) => Some(t),
            _ => None,
        })
        .map(|t| {
            let plain = tiled_bank_model(
                &TiledSchedule {
                    padding: Padding::Unpadded,
                    ..t
                },
                false,
            );
            (
                plain
                    .a_read
                    .max(plain.b_read)
                    .max(plain.a_store)
                    .max(plain.b_store),
                t,
            )
        })
        .max_by_key(|(degree, _)| *degree)
        .unwrap();
    assert!(worst_case.0 >= 4, "{worst_case:?}");
    let padded = tiled_bank_model(&worst_case.1, false);
    assert!(
        padded
            .a_read
            .max(padded.b_read)
            .max(padded.a_store)
            .max(padded.b_store)
            <= 2,
        "{padded:?}"
    );
    // A transposed right operand stores along k: unpadded, the store collides badly.
    let t = TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Unpadded,
    };
    assert!(tiled_bank_model(&t, true).b_store > 1);
    assert_eq!(
        tiled_bank_model(
            &TiledSchedule {
                padding: Padding::Padded,
                ..t
            },
            true
        )
        .b_store,
        1
    );
}

#[test]
fn mma_swizzle_is_a_bijection_and_every_operand_access_is_conflict_free() {
    let mut seen = std::collections::BTreeSet::new();
    for j in 0..8u32 {
        seen.insert(mma_swizzle(j * 4));
    }
    assert_eq!(seen.len(), 8);
    for row in 0..128u32 {
        let words: std::collections::BTreeSet<u32> =
            (0..8).map(|kp| mma_panel_word(row, kp)).collect();
        assert_eq!(
            words.len(),
            8,
            "row {row} maps its eight K pairs to eight words"
        );
        assert!(
            words.iter().all(|w| *w / 8 == row),
            "swizzle stays inside the row"
        );
    }
    for transposed in [false, true] {
        for s in mma_space(&rtx5090(), MmaInput::F16) {
            let Schedule::Mma(m) = s else { unreachable!() };
            let model = mma_bank_model(&m, transposed);
            assert_eq!(
                model,
                SharedAccessModel {
                    a_read: 1,
                    b_read: 1,
                    a_store: 1,
                    b_store: 1
                },
                "{} {transposed}",
                s.id()
            );
        }
    }
}

// ------------------------------------------------------------------ rounding oracle

fn reference_f16(x: f32) -> Option<f64> {
    let b = x.to_bits();
    let sign = if b >> 31 == 1 { -1.0 } else { 1.0 };
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return None;
    }
    if exp == 0 {
        return Some(0.0 * sign);
    }
    let e16 = exp - 127;
    if e16 > 15 {
        return None;
    }
    let mant24 = u64::from(0x80_0000 | man);
    let (mut q, mut e16, shift) = if e16 >= -14 {
        (mant24 >> 13, e16, 13)
    } else {
        let shift = 13 + (-14 - e16) as u32;
        if shift > 40 {
            return Some(0.0 * sign);
        }
        (mant24 >> shift, e16, shift)
    };
    let rem = mant24 & ((1u64 << shift) - 1);
    let half = 1u64 << (shift - 1);
    if rem > half || (rem == half && q & 1 == 1) {
        q += 1;
    }
    let value = if e16 >= -14 {
        if q == 2048 {
            q = 1024;
            e16 += 1;
            if e16 > 15 {
                return None;
            }
        }
        f64::from(q as u32) * f64::powi(2.0, e16 - 10)
    } else {
        f64::from(q as u32) * f64::powi(2.0, -24)
    };
    Some(value * sign)
}
fn reference_bf16(x: f32) -> Option<f64> {
    let b = x.to_bits();
    if (b >> 23) & 0xff == 0xff {
        return None;
    }
    let rounded = b.wrapping_add(0x7fff + ((b >> 16) & 1));
    if (rounded >> 23) & 0xff == 0xff {
        return None;
    }
    Some(f64::from(f32::from_bits(rounded & 0xffff_0000)))
}

#[test]
fn round_input_agrees_with_independent_bit_level_conversions() {
    let mut rng = Rng(0xDEAD_BEEF_1234_5678);
    let mut specials: Vec<f32> = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        65504.0,
        65519.99,
        65520.0,
        -65520.0,
        65536.0,
        1e30,
        3.4028235e38,
        f32::MAX,
        f32::MIN_POSITIVE,
        5.960_464_5e-8,
        2.980_232_2e-8,
        2.980_232_4e-8,
        6.1035156e-5,
        6.097555e-5,
        1.000_488_3,
        1.000_732_4,
        1.0 + f32::EPSILON,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        3.389_531_4e38,
        3.3961775e38,
        f32::MIN_POSITIVE,
        1e-45,
    ];
    for exponent in -30..=17 {
        for tie in [0x1000u32, 0x0fff, 0x1001, 0x3000, 0x2000] {
            let b = (((exponent + 127) as u32) << 23) | (tie << 10) | 0x400;
            specials.push(f32::from_bits(b));
            specials.push(f32::from_bits(b ^ 0x8000_0000));
        }
    }
    for _ in 0..300_000 {
        specials.push(f32::from_bits(rng.next() as u32));
    }
    for _ in 0..200_000 {
        // Concentrate on the f16 range and its boundaries.
        let e = rng.below(48) as i32 - 30;
        let m = rng.next() as u32 & 0x7f_ffff;
        specials.push(f32::from_bits(
            (((e + 127) as u32) << 23) | m | ((rng.next() as u32 & 1) << 31),
        ));
    }
    for x in specials {
        let got_f16 = round_input(MmaInput::F16, x);
        let want_f16 = reference_f16(x);
        assert_eq!(
            got_f16.map(f64::to_bits),
            want_f16.map(f64::to_bits),
            "f16 {x:e} ({:#010x})",
            x.to_bits()
        );
        assert_eq!(
            round_input(MmaInput::Bf16, x).map(f64::to_bits),
            reference_bf16(x).map(f64::to_bits),
            "bf16 {x:e} ({:#010x})",
            x.to_bits()
        );
    }
}

#[test]
fn tolerance_contract_is_normwise_and_monotone() {
    assert!(
        mma_tolerance(0, 0.0) > 0.0,
        "an underflow floor keeps the bound positive"
    );
    assert!(mma_tolerance(16, 1.0) < mma_tolerance(17, 1.0));
    assert!(mma_tolerance(16, 1.0) < mma_tolerance(16, 2.0));
    // (K+1) * 2^-23 relative to sum|a'b'|.
    let t = mma_tolerance(7, 1.0);
    assert!((t - 8.0 * f64::powi(2.0, -23)).abs() < 1e-30);
}

// ------------------------------------------------------------------ emitted structure (K014-AC04, K008-AC04)

struct Emitted {
    llvm: String,
    ptx: String,
    reflection: String,
}
fn emit(schedule: &Schedule, transposed: bool, relu: bool) -> Emitted {
    let tile = checked(MatmulShape::rank2(100, 70, 90), relu, transposed);
    let program = lower_scheduled(&tile, schedule, SM120).unwrap();
    let kernel = &program.kernels()[0];
    let ptx = kernel.compile_ptx(Path::new("llc")).unwrap();
    ptx.clone().compile_cubin(Path::new("ptxas")).unwrap();
    Emitted {
        llvm: kernel.llvm_ir().to_string(),
        ptx: ptx.ptx().to_string(),
        reflection: kernel.reflection().to_string(),
    }
}
fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}
const BARRIER: &str = "call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0)";

fn assert_barrier_discipline(e: &Emitted, llvm_barriers: usize) {
    // Scope and participation: every barrier is the CTA-wide aligned barrier 0 bound to a
    // convergence token, the kernel is convergent, and there is exactly one return, reached by
    // all threads after the last barrier (no early exit can skip a barrier).
    assert_eq!(
        count(&e.llvm, BARRIER),
        llvm_barriers,
        "{}",
        e.llvm
            .lines()
            .filter(|l| l.contains("barrier"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(
        count(
            &e.llvm,
            "barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token"
        ),
        llvm_barriers
    );
    assert!(
        e.llvm.contains("convergent \"nvvm.reqntid\""),
        "kernel must be convergent"
    );
    assert_eq!(count(&e.llvm, "ret void"), 1);
    let last_barrier = e.llvm.rfind(BARRIER).unwrap();
    let ret = e.llvm.find("ret void").unwrap();
    assert!(last_barrier < ret);
    assert_eq!(
        count(&e.ptx, "bar.sync"),
        llvm_barriers,
        "PTX keeps every barrier"
    );
    let on_zero = e
        .ptx
        .lines()
        .filter(|l| {
            l.trim().starts_with("bar.sync")
                && l.trim().trim_end_matches(';').split_whitespace().last() == Some("0")
        })
        .count();
    assert_eq!(on_zero, llvm_barriers, "all on barrier 0 (full CTA)");
    assert_eq!(count(&e.ptx, "\tret;"), 1);
}

#[test]
fn synchronous_tiled_kernel_has_two_aligned_barriers_per_k_block_and_no_specialized_instruction() {
    let s = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Padded,
    });
    for (transposed, relu) in [(false, false), (true, true)] {
        let e = emit(&s, transposed, relu);
        assert_barrier_discipline(&e, 2);
        for needle in ["cp.async", "mma.sync", "cvt.rn.f16", "cvt.rn.bf16"] {
            assert!(!e.ptx.contains(needle), "portable kernel contains {needle}");
        }
        assert!(!e.llvm.contains("llvm.nvvm.cp.async") && !e.llvm.contains("llvm.nvvm.mma"));
        assert!(
            e.reflection
                .contains("\"variant\":{\"class\":\"portable-exact\""),
            "{}",
            e.reflection
        );
        assert!(e.reflection.contains("\"numeric\":\"exact-f32\""));
        // Ordered separate f32 multiply/add: no fused multiply-add anywhere.
        assert_eq!(count(&e.ptx, "fma."), 0, "no FMA in the exact kernel");
        assert!(
            count(&e.ptx, "mul.rn.f32") + count(&e.ptx, "mul.f32") >= 16 * 4,
            "ordered multiplies are present"
        );
    }
}

#[test]
fn cp_async_kernel_has_one_barrier_per_k_block_and_checked_arrival_and_wait_counts() {
    let t = TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::CpAsyncDoubleBuffer,
        padding: Padding::Padded,
    };
    let s = Schedule::Tiled(t);
    let plan = s.check(&rtx5090()).unwrap();
    for (transposed, relu) in [(false, false), (true, true)] {
        let e = emit(&s, transposed, relu);
        assert_barrier_discipline(&e, 1);
        // One copy per staged element, twice (prologue block and prefetch of the next block).
        let per_thread = plan.global_elements_per_thread_per_k_block as usize;
        assert_eq!(
            count(
                &e.llvm,
                "call void @llvm.nvvm.cp.async.ca.shared.global.4.s("
            ),
            2 * per_thread
        );
        assert_eq!(count(&e.ptx, "cp.async.ca.shared.global"), 2 * per_thread);
        // Arrival: every issuing path commits exactly one group; wait: the loop waits for all.
        assert_eq!(
            count(&e.llvm, "call void @llvm.nvvm.cp.async.commit.group()"),
            2
        );
        assert_eq!(count(&e.ptx, "cp.async.commit_group"), 2);
        assert_eq!(
            count(&e.llvm, "call void @llvm.nvvm.cp.async.wait.group(i32 0)"),
            1
        );
        assert_eq!(count(&e.ptx, "cp.async.wait_group"), 1);
        assert!(
            e.ptx
                .lines()
                .any(|l| l.trim().starts_with("cp.async.wait_group")
                    && l.trim().trim_end_matches(';').ends_with('0'))
        );
        // The wait precedes the barrier that publishes the stage; the prefetch follows it.
        let wait = e.llvm.find("cp.async.wait.group").unwrap();
        let barrier = e.llvm.find(BARRIER).unwrap();
        let prefetch = e.llvm.rfind("cp.async.ca.shared.global.4.s(").unwrap();
        assert!(wait < barrier && barrier < prefetch);
        assert!(
            e.reflection.contains("\"class\":\"specialized-nvidia\""),
            "{}",
            e.reflection
        );
        assert_eq!(count(&e.ptx, "fma."), 0);
        assert_eq!(plan.async_groups_per_k_block, 1);
        assert_eq!(plan.barriers_per_k_block, 1);
    }
}

#[test]
fn mma_kernel_issues_exactly_the_planned_tensor_instructions_with_one_barrier_per_k_block() {
    for (input, ptx_types) in [
        (MmaInput::F16, "f32.f16.f16.f32"),
        (MmaInput::Bf16, "f32.bf16.bf16.f32"),
    ] {
        let m = MmaSchedule {
            bm: 32,
            bn: 32,
            bk: 32,
            warps_m: 2,
            warps_n: 2,
            input,
        };
        let s = Schedule::Mma(m);
        let (mt, nt) = m.mma_tiles();
        for (transposed, relu) in [(false, false), (true, true)] {
            let e = emit(&s, transposed, relu);
            assert_barrier_discipline(&e, 1);
            let planned = (mt * nt * (m.bk / 16)) as usize;
            assert_eq!(
                count(
                    &e.ptx,
                    &format!("mma.sync.aligned.m16n8k16.row.col.{ptx_types}")
                ),
                planned
            );
            assert_eq!(
                count(&e.ptx, "mma.sync"),
                planned,
                "no other tensor instruction"
            );
            // Every mma is controlled by the loop's convergence token: all 32 lanes participate.
            assert_eq!(
                count(&e.llvm, "@llvm.nvvm.mma.m16n8k16.row.col"),
                planned + 1,
                "declaration plus calls"
            );
            assert_eq!(
                count(&e.llvm, "[ \"convergencectrl\"(token %tok) ]"),
                planned + 1,
                "mma calls and the barrier"
            );
            assert!(
                e.reflection
                    .contains(&format!("\"numeric\":\"{}\"", input.mode().as_str()))
            );
            assert!(e.reflection.contains("\"class\":\"specialized-nvidia\""));
            assert_eq!(count(&e.ptx, "cp.async"), 0);
            assert!(count(&e.ptx, "cvt.rn.") >= 1);
        }
    }
}

#[test]
fn every_scheduled_family_is_distinguished_in_its_artifact_identity() {
    let base = checked(MatmulShape::rank2(50, 50, 50), false, false);
    let baseline = lower_scheduled(&base, &Schedule::Baseline8x8, SM120).unwrap();
    assert!(
        !baseline.kernels()[0].reflection().contains("\"variant\""),
        "the baseline artifact is unchanged"
    );
    let schedules = [
        Schedule::Tiled(TiledSchedule {
            bm: 32,
            bn: 32,
            bk: 16,
            tm: 2,
            tn: 2,
            copy: CopyKind::Sync,
            padding: Padding::Padded,
        }),
        Schedule::Tiled(TiledSchedule {
            bm: 32,
            bn: 32,
            bk: 16,
            tm: 2,
            tn: 2,
            copy: CopyKind::CpAsyncDoubleBuffer,
            padding: Padding::Padded,
        }),
        Schedule::Mma(MmaSchedule {
            bm: 32,
            bn: 32,
            bk: 16,
            warps_m: 2,
            warps_n: 2,
            input: MmaInput::F16,
        }),
        Schedule::Mma(MmaSchedule {
            bm: 32,
            bn: 32,
            bk: 16,
            warps_m: 2,
            warps_n: 2,
            input: MmaInput::Bf16,
        }),
    ];
    let mut identities = std::collections::BTreeSet::new();
    identities.insert(baseline.source_sha256().to_string());
    let mut contracts = std::collections::BTreeSet::new();
    for s in &schedules {
        let p = lower_scheduled(&base, s, SM120).unwrap();
        assert!(p.source_sha256().contains(&s.id()));
        assert!(identities.insert(p.source_sha256().to_string()));
        assert!(contracts.insert(p.kernels()[0].reflection().to_string()));
        let reflection = p.kernels()[0].reflection();
        assert!(reflection.contains(&format!("\"schedule\":\"{}\"", s.id())));
        assert!(reflection.contains(&format!("\"class\":\"{}\"", s.class())));
    }
    // The numeric mode is part of the contract, never inferred from the schedule shape alone.
    assert_eq!(contracts.len(), schedules.len());
}

#[test]
fn non_canonical_programs_and_empty_outputs_are_handled_without_a_scheduled_kernel() {
    // Empty output: nothing to launch under any schedule, identical to the baseline program.
    let tile = checked(MatmulShape::rank2(0, 5, 5), false, false);
    let s = Schedule::Tiled(TiledSchedule {
        bm: 32,
        bn: 32,
        bk: 16,
        tm: 2,
        tn: 2,
        copy: CopyKind::Sync,
        padding: Padding::Padded,
    });
    assert!(
        lower_scheduled(&tile, &s, SM120)
            .unwrap()
            .passes()
            .is_empty()
    );
    // K = 0 is a real dispatch that writes zeros.
    let tile = checked(MatmulShape::rank2(9, 0, 9), false, false);
    assert_eq!(lower_scheduled(&tile, &s, SM120).unwrap().passes().len(), 1);
}
