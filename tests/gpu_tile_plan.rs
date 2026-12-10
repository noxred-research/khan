//! P006-T01 groundwork: tile/mask planning, exhaustive masked-access audits and ReLU-epilogue
//! fusion legality for the fixed 8x8 f32 matmul, against a frozen corpus whose expectations
//! were computed independently (`conformance/gpu-tile-v1.gen.py`), plus differential execution
//! of every fusion decision on the checked host reference and a seeded size/stride sweep.
use khan::gpu::{GpuType, StorageData};
use khan::gpu_collectives as host;
use khan::gpu_tile_plan::{
    self as plan, FusionRefusal, FusionVerdict, GraphStep, GraphTensor, MatmulShape, TensorRole,
    TileGraph,
};
use serde_json::Value;

const CORPUS: &str = include_str!("../conformance/gpu-tile-v1.json");

fn corpus() -> Value {
    serde_json::from_str(CORPUS).unwrap()
}
fn shape_of(value: &Value) -> MatmulShape {
    let field = |name: &str| value[name].as_u64().unwrap();
    MatmulShape {
        rank: field("rank") as u8,
        batch: field("batch") as u32,
        m: field("m") as u32,
        k: field("k") as u32,
        n: field("n") as u32,
    }
}

#[test]
fn corpus_is_frozen_and_covers_the_required_ragged_classes() {
    let corpus = corpus();
    assert_eq!(corpus["corpus_version"], "gpu-tile-plan-1");
    let ids: Vec<&str> = corpus["mask_cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    // K008-AC02 classes: M=1, N=1, K below the tile, a zero extent.
    for id in [
        "rank2-m1-k5-n1",
        "rank2-m1-k0-n1",
        "rank2-m0-k5-n5",
        "rank2-m5-k5-n0",
        "rank2-m7-k9-n5",
        "rank3-b4-m0-k3-n3",
    ] {
        assert!(ids.contains(&id), "{id}");
    }
}

#[test]
fn planner_and_exhaustive_audit_match_the_independent_mask_expectations() {
    for case in corpus()["mask_cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let expect = &case["expect"];
        let shape = shape_of(&case["shape"]);
        let elements: Vec<u64> = expect["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(shape.elements().unwrap().to_vec(), elements, "{id}");
        let planned = plan::plan_matmul(shape).unwrap();
        if expect["empty"].as_bool().unwrap() {
            assert!(planned.is_none(), "{id}: empty output dispatches nothing");
            continue;
        }
        let planned = planned.unwrap_or_else(|| panic!("{id}: expected a dispatch"));
        let grid: Vec<u64> = expect["grid"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(
            planned
                .grid()
                .iter()
                .map(|&g| u64::from(g))
                .collect::<Vec<_>>(),
            grid,
            "{id}"
        );
        assert_eq!(
            u64::from(planned.k_blocks()),
            expect["k_blocks"].as_u64().unwrap(),
            "{id}"
        );
        assert_eq!(
            planned.barriers_per_workgroup(),
            expect["barriers_per_workgroup"].as_u64().unwrap(),
            "{id}"
        );
        assert_eq!(
            u64::from(planned.shared_bytes()),
            expect["shared_bytes"].as_u64().unwrap()
        );
        let audit = plan::audit_masked_accesses(&planned, 10_000_000)
            .unwrap_or_else(|e| panic!("{id}: {}", e.message));
        for (name, value) in [
            ("a_loads", audit.a_loads),
            ("a_masked_off", audit.a_masked_off),
            ("b_loads", audit.b_loads),
            ("b_masked_off", audit.b_masked_off),
            ("stores", audit.stores),
            ("stores_masked_off", audit.stores_masked_off),
        ] {
            assert_eq!(value, expect[name].as_u64().unwrap(), "{id}: {name}");
        }
    }
}

#[test]
fn oversized_and_overflowing_shapes_are_rejected_before_any_allocation() {
    for case in corpus()["rejections"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let error = plan::plan_matmul(shape_of(&case["shape"])).unwrap_err();
        assert_eq!(error.code, case["code"].as_str().unwrap(), "{id}");
        assert!(
            error.message.contains(case["contains"].as_str().unwrap()),
            "{id}: {}",
            error.message
        );
    }
    // The audit itself refuses an over-budget walk instead of sampling.
    let big = plan::plan_matmul(MatmulShape::rank2(64, 64, 64))
        .unwrap()
        .unwrap();
    assert!(plan::audit_masked_accesses(&big, 10).is_err());
}

#[test]
fn tile_mask_is_true_exactly_inside_the_extent_without_wraparound() {
    let mask = plan::tile_mask([0, 0], [8, 8]);
    assert!(mask.iter().flatten().all(|&v| v));
    let mask = plan::tile_mask([8, 0], [11, 3]);
    for (i, row) in mask.iter().enumerate() {
        for (j, &v) in row.iter().enumerate() {
            assert_eq!(v, i < 3 && j < 3, "({i},{j})");
        }
    }
    assert!(
        plan::tile_mask([0, 0], [0, 8])
            .iter()
            .flatten()
            .all(|&v| !v)
    );
    assert!(
        plan::tile_mask([u32::MAX, 0], [u32::MAX, 8])
            .iter()
            .flatten()
            .all(|&v| !v)
    );
    // Coordinate addition never wraps: origin near the index maximum with a huge extent.
    let mask = plan::tile_mask([u32::MAX - 2, 0], [u32::MAX, 8]);
    for (i, row) in mask.iter().enumerate() {
        assert!(row.iter().all(|&v| v == (i < 2)), "row {i}");
    }
}

/// Deterministic xorshift64*; no external generator and no host-dependent seeds.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
}

#[test]
fn ten_thousand_seeded_sizes_agree_with_wide_integer_admission_and_cover_overflow_classes() {
    // Sizes {0, 1, 2^k +- 1, values near the index maximum divided by the element stride}.
    let mut pool: Vec<u32> = vec![0, 1, 2, 3];
    for k in 3..=20u32 {
        pool.extend([(1u32 << k) - 1, 1 << k, (1 << k) + 1]);
    }
    pool.extend([
        u32::MAX / 4,
        u32::MAX / 8,
        u32::MAX / 16,
        u32::MAX / 3,
        u32::MAX - 1,
        u32::MAX,
    ]);
    let small: Vec<u32> = pool.iter().copied().filter(|&v| v <= 65).collect();
    let big = vec![u32::MAX, u32::MAX - 1, u32::MAX / 3, u32::MAX / 4];
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let (mut accepted, mut empty, mut audited, mut over_u32, mut over_u64) = (0, 0, 0, 0, 0);
    for case in 0..10_000u32 {
        // Half the cases are small enough to admit and audit; a quarter use only values near
        // the index maximum so 32- and 64-bit index x stride overflow are each well over 10%.
        let from = match case % 4 {
            0 | 2 => &small,
            1 => &big,
            _ => &pool,
        };
        let pick = |rng: &mut Rng| from[rng.next() as usize % from.len()];
        let rank3 = case % 3 == 0;
        let shape = if rank3 {
            let batch = [0u32, 1, 2, 3, 5, 65_535, 65_536, u32::MAX][rng.next() as usize % 8];
            MatmulShape::rank3(batch, pick(&mut rng), pick(&mut rng), pick(&mut rng))
        } else {
            MatmulShape::rank2(pick(&mut rng), pick(&mut rng), pick(&mut rng))
        };
        let (b, m, k, n) = (
            u128::from(shape.batch),
            u128::from(shape.m),
            u128::from(shape.k),
            u128::from(shape.n),
        );
        let wide = [b * m * k, b * k * n, b * m * n];
        // Independent index/stride overflow accounting (element index times 4 bytes).
        over_u32 += usize::from(wide.iter().any(|&e| e * 4 > u128::from(u32::MAX)));
        over_u64 += usize::from(
            wide.iter().any(|&e| e * 4 > u128::from(u64::MAX)) || b * m * k * n > u128::MAX / 2,
        );
        let admissible =
            wide.iter().all(|&e| e <= u128::from(plan::MAX_ELEMENTS)) && shape.batch <= 65_535;
        match plan::plan_matmul(shape) {
            Ok(planned) => {
                assert!(admissible, "{shape:?} must have been rejected");
                accepted += 1;
                match planned {
                    None => {
                        empty += 1;
                        assert!(shape.m == 0 || shape.n == 0 || shape.batch == 0);
                    }
                    Some(planned) => {
                        let slots =
                            planned.workgroups() * u64::from(planned.k_blocks().max(1)) * 64;
                        if slots <= 300_000 {
                            plan::audit_masked_accesses(&planned, 300_000)
                                .unwrap_or_else(|e| panic!("{shape:?}: {}", e.message));
                            audited += 1;
                        }
                    }
                }
            }
            Err(error) => {
                assert!(!admissible, "{shape:?} must have been admitted");
                assert_eq!(error.code, "E0514");
            }
        }
    }
    assert!(
        accepted >= 1_500 && empty >= 100 && audited >= 1_000,
        "{accepted} {empty} {audited}"
    );
    assert!(over_u32 >= 1_000, "u32 overflow cases: {over_u32}");
    assert!(over_u64 >= 1_000, "u64 overflow cases: {over_u64}");
}

// ------------------------------------------------------------------ fusion corpus

fn graph_of(case: &Value) -> (TileGraph, Vec<String>) {
    let tensors: Vec<GraphTensor> = case["tensors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| GraphTensor {
            name: t["name"].as_str().unwrap().into(),
            shape: t["shape"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap())
                .collect(),
            element: match t["element"].as_str().unwrap() {
                "f32" => GpuType::F32,
                "i32" => GpuType::I32,
                other => panic!("{other}"),
            },
            role: match t["role"].as_str().unwrap() {
                "input" => TensorRole::Input,
                "output" => TensorRole::Output,
                "scratch" => TensorRole::Scratch,
                other => panic!("{other}"),
            },
        })
        .collect();
    let names: Vec<String> = tensors.iter().map(|t| t.name.clone()).collect();
    let resolve = |value: &Value| match value {
        Value::String(name) => names.iter().position(|n| n == name).unwrap(),
        Value::Number(n) => n.as_u64().unwrap() as usize,
        other => panic!("{other}"),
    };
    let steps = case["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| match s["op"].as_str().unwrap() {
            "matmul" => GraphStep::Matmul {
                left: resolve(&s["left"]),
                right: resolve(&s["right"]),
                output: resolve(&s["output"]),
            },
            "matmul_relu" => GraphStep::MatmulRelu {
                left: resolve(&s["left"]),
                right: resolve(&s["right"]),
                output: resolve(&s["output"]),
            },
            "relu" => GraphStep::Relu {
                input: resolve(&s["input"]),
                output: resolve(&s["output"]),
            },
            other => panic!("{other}"),
        })
        .collect();
    (TileGraph { tensors, steps }, names)
}
fn verdict_name(verdict: &FusionVerdict) -> String {
    match verdict {
        FusionVerdict::Fused { .. } => "fused".into(),
        FusionVerdict::Kept { reason, .. } => format!("kept:{}", reason.as_str()),
    }
}

/// Finite inputs including exact zeros, -0.0 and values whose products land on either side of
/// zero; every non-input tensor starts as nonzero garbage that must be fully replaced.
fn buffers(graph: &TileGraph, seed: u64) -> Vec<StorageData> {
    let mut rng = Rng(seed | 1);
    graph
        .tensors
        .iter()
        .map(|t| {
            let count: u64 = t.shape.iter().product();
            StorageData::F32(
                (0..count)
                    .map(|i| match (t.role, i % 11) {
                        (TensorRole::Input, 0) => 0.0,
                        (TensorRole::Input, 1) => -0.0,
                        (TensorRole::Input, _) => f32::from(rng.next() as i16) / 4096.0,
                        _ => 7.5,
                    })
                    .collect(),
            )
        })
        .collect()
}
fn run_host(graph: &TileGraph, seed: u64) -> Vec<StorageData> {
    let program = plan::host_program(graph).unwrap();
    let checked = host::verify(program, &host::Limits::default()).unwrap();
    let mut data = buffers(graph, seed);
    host::evaluate(&checked, &mut data).unwrap();
    data
}

#[test]
fn fusion_corpus_verdicts_and_every_illegal_fusion_diagnostic_match_the_frozen_expectations() {
    let mut fused = 0;
    let mut kept = 0;
    let mut errors = 0;
    for case in corpus()["fusion_cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let (graph, names) = graph_of(case);
        let expect = &case["expect"];
        match plan::fuse(&graph) {
            Err(error) => {
                let want = &expect["error"];
                assert!(want.is_object(), "{id}: unexpected error {}", error.message);
                assert_eq!(error.code, want["code"].as_str().unwrap(), "{id}");
                assert!(
                    error.message.contains(want["contains"].as_str().unwrap()),
                    "{id}: {}",
                    error.message
                );
                errors += 1;
            }
            Ok(result) => {
                let want: Vec<&str> = expect["verdicts"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{id}: expected an error, got a plan"))
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                let got: Vec<String> = result.verdicts.iter().map(verdict_name).collect();
                assert_eq!(got, want, "{id}");
                let eliminated: Vec<&str> = result
                    .eliminated
                    .iter()
                    .map(|&t| names[t].as_str())
                    .collect();
                let want_eliminated: Vec<&str> = expect["eliminated"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap())
                    .collect();
                assert_eq!(eliminated, want_eliminated, "{id}");
                fused += got.iter().filter(|v| *v == "fused").count();
                kept += got.iter().filter(|v| v.starts_with("kept")).count();
            }
        }
    }
    // Every refusal reason and several malformed-graph classes are exercised.
    assert!(
        fused >= 6 && kept >= 8 && errors >= 10,
        "{fused} {kept} {errors}"
    );
    let reasons: std::collections::BTreeSet<&str> = [
        FusionRefusal::NoMatmulProducer,
        FusionRefusal::PreActivationObservable,
        FusionRefusal::PreActivationConsumed,
        FusionRefusal::DestinationHazard,
        FusionRefusal::DestinationAliasesOperand,
    ]
    .iter()
    .map(|r| r.as_str())
    .collect();
    let text = CORPUS;
    for reason in reasons {
        assert!(text.contains(&format!("kept:{reason}")), "{reason}");
    }
}

#[test]
fn every_fusion_decision_preserves_all_caller_visible_outputs_bit_for_bit_on_the_host_reference() {
    let mut compared = 0;
    for case in corpus()["fusion_cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let (graph, _) = graph_of(case);
        let Ok(result) = plan::fuse(&graph) else {
            continue;
        };
        for seed in [1u64, 2, 3, 0xFEED] {
            let original = run_host(&graph, seed);
            let transformed = run_host(&result.graph, seed);
            for (index, tensor) in graph.tensors.iter().enumerate() {
                if tensor.role == TensorRole::Output {
                    let bits = |data: &StorageData| match data {
                        StorageData::F32(v) => v.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                        _ => unreachable!(),
                    };
                    assert_eq!(
                        bits(&original[index]),
                        bits(&transformed[index]),
                        "{id}: output `{}` seed {seed}",
                        tensor.name
                    );
                    compared += 1;
                }
            }
        }
    }
    assert!(compared >= 70, "{compared}");
}

#[test]
fn an_illegal_fusion_would_change_observable_results_which_is_why_it_is_refused() {
    // The mutant: fuse a matmul whose pre-activation is a caller-visible output. The fused
    // program no longer writes that output, so it diverges from the original.
    let case = corpus()["fusion_cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "kept-pre-activation-is-output")
        .unwrap()
        .clone();
    let (graph, _) = graph_of(&case);
    let mutant = TileGraph {
        tensors: graph.tensors.clone(),
        steps: vec![GraphStep::MatmulRelu {
            left: 0,
            right: 1,
            output: 3,
        }],
    };
    let original = run_host(&graph, 9);
    let fused = run_host(&mutant, 9);
    let (StorageData::F32(before), StorageData::F32(after)) = (&original[2], &fused[2]) else {
        unreachable!()
    };
    assert_ne!(
        before, after,
        "the observable pre-activation is lost by the illegal fusion"
    );
}
