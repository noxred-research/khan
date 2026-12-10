//! P004-T01 / P010-T01 / K014: the Proposed `structured-workgroup-0` profile: bounded `if` /
//! `repeat`, workgroup memory and the workgroup barrier for the elementwise source profile.
//! Provenance-aware uniformity analysis (ADR-K014-AC01 with an executed repro), the secret-role
//! source-shape lint, the workgroup-memory race discipline, the CPU reference, NVPTX and WGSL
//! lowering, and hardware/browser-adjacent runs on an sm_120 NVIDIA GPU.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "common/pinned_tools.rs"]
mod pinned_tools;
use khan::{
    Span,
    cuda::{CudaOptions, CudaRuntime},
    gpu::{
        Access, BindingDescriptor, GpuLimits, GpuType, LaunchLimits, NvidiaArchitecture,
        NvptxOptions, Parameter, ParameterKind, Scalar, Schedule, StorageData,
    },
    gpu_structured::{self as structured, Level, Node, StructuredIr, ValueKind},
    source::Diagnostic,
};
use std::path::Path;

const REVERSE: &str = include_str!("../examples/gpu-structured/tile-reverse-u32.kh");
const SUM: &str = include_str!("../examples/gpu-structured/tile-sum-u32.kh");
const SCAN: &str = include_str!("../examples/gpu-structured/tile-scan-u32.kh");
const PHASES: &str = include_str!("../examples/gpu-structured/tile-phases-u32.kh");
const PHASE_FIRST: &str = include_str!("../examples/gpu-structured/tile-phase-workgroup-u32.kh");
const SECRET_MIX: &str = include_str!("../examples/gpu-structured/secret-mix-u32.kh");

const SENTINEL: u32 = 0xDEAD_BEEF;
const WORKGROUPS: [u32; 10] = [1, 2, 3, 7, 32, 33, 64, 100, 255, 256];

fn limits() -> GpuLimits {
    GpuLimits {
        max_reference_steps: 4_000_000_000,
        ..GpuLimits::default()
    }
}
fn schedule(workgroup_size: u32) -> Schedule {
    Schedule { workgroup_size }
}
fn compile(source: &str, workgroup_size: u32) -> structured::CheckedStructured {
    structured::compile(source, &limits(), &schedule(workgroup_size))
        .unwrap_or_else(|d| panic!("{d}\n{source}"))
}
fn reject(source: &str, workgroup_size: u32) -> Diagnostic {
    structured::compile(source, &limits(), &schedule(workgroup_size)).unwrap_err()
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
fn inputs(length: usize, seed: u64) -> Vec<u32> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed ^ ((length as u64) << 20));
    (0..length)
        .map(|i| match i % 7 {
            0 => u32::MAX - i as u32,
            1 => 0,
            _ => rng.next(),
        })
        .collect()
}

// ---------------------------------------------------------------- independent oracles

/// One workgroup's tile: its active elements, zero-padded to the workgroup size.
fn tile(x: &[u32], wg: usize, group: usize) -> Vec<u32> {
    (0..wg)
        .map(|lane| x.get(group * wg + lane).copied().unwrap_or(0))
        .collect()
}
#[derive(Clone, Copy, Debug)]
enum Port {
    Reverse,
    Sum,
    Scan,
    Phases(bool),
    PhaseFirst,
}
impl Port {
    fn source(self) -> &'static str {
        match self {
            Port::Reverse => REVERSE,
            Port::Sum => SUM,
            Port::Scan => SCAN,
            Port::Phases(_) => PHASES,
            Port::PhaseFirst => PHASE_FIRST,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Port::Reverse => "tile-reverse",
            Port::Sum => "tile-sum",
            Port::Scan => "tile-scan",
            Port::Phases(true) => "tile-phases-twice",
            Port::Phases(false) => "tile-phases-once",
            Port::PhaseFirst => "tile-phase-first",
        }
    }
    fn scalars(self) -> Vec<Scalar> {
        match self {
            Port::Phases(twice) => vec![Scalar::Bool(twice)],
            _ => vec![],
        }
    }
    fn expected(self, x: &[u32], wg: usize) -> Vec<u32> {
        let groups = x.len().div_ceil(wg);
        let mut out = Vec::with_capacity(x.len());
        for group in 0..groups {
            let t = tile(x, wg, group);
            let end = (x.len() - group * wg).min(wg);
            let row: Vec<u32> = match self {
                Port::Reverse => (0..wg).map(|l| t[wg - 1 - l]).collect(),
                Port::Sum => {
                    let total = t.iter().fold(0u32, |a, v| a.wrapping_add(*v));
                    vec![total; wg]
                }
                Port::Scan => {
                    let mut acc = 0u32;
                    t.iter()
                        .map(|v| {
                            acc = acc.wrapping_add(*v);
                            acc
                        })
                        .collect()
                }
                Port::Phases(true) => (0..wg).map(|l| t[wg - 1 - l].wrapping_add(1)).collect(),
                Port::Phases(false) => t.clone(),
                Port::PhaseFirst => {
                    if group == 0 {
                        (0..wg).map(|l| t[wg - 1 - l].wrapping_mul(3)).collect()
                    } else {
                        t.clone()
                    }
                }
            };
            out.extend_from_slice(&row[..end]);
        }
        out
    }
}
const PORTS: [Port; 6] = [
    Port::Reverse,
    Port::Sum,
    Port::Scan,
    Port::Phases(true),
    Port::Phases(false),
    Port::PhaseFirst,
];
fn lengths(wg: u32) -> Vec<u32> {
    let mut v = vec![
        0,
        1,
        2,
        wg.saturating_sub(1),
        wg,
        wg + 1,
        3 * wg + 5,
        1025,
        4099,
    ];
    v.sort_unstable();
    v.dedup();
    v
}

#[test]
fn structured_examples_verify_and_the_reference_matches_independent_oracles() {
    let mut cells = 0;
    for port in PORTS {
        for wg in WORKGROUPS {
            let kernel = compile(port.source(), wg);
            assert!(kernel.barriers_static() >= 1, "{}", port.name());
            for length in lengths(wg) {
                let x = inputs(length as usize, 7);
                let mut y = vec![SENTINEL; length as usize + 9];
                let result = structured::evaluate(
                    &kernel,
                    length,
                    &port.scalars(),
                    vec![StorageData::U32(x.clone()), StorageData::U32(y.clone())],
                )
                .unwrap_or_else(|d| panic!("{} wg {wg} length {length}: {d}", port.name()));
                let expected = port.expected(&x, wg as usize);
                y.splice(..length as usize, expected);
                assert_eq!(
                    result[1],
                    StorageData::U32(y),
                    "{} wg {wg} length {length}",
                    port.name()
                );
                cells += 1;
            }
        }
    }
    assert!(cells > 400, "{cells}");
}

#[test]
fn bounded_loops_are_unrolled_and_counted_per_invocation() {
    let kernel = compile(SUM, 64);
    // One barrier before the loop plus two per round, eight rounds.
    assert_eq!(kernel.barriers_static(), 3);
    assert_eq!(kernel.barriers_executed(), 1 + 2 * 8);
    let kernel = compile(PHASES, 64);
    assert_eq!(kernel.barriers_static(), 2);
    assert_eq!(kernel.barriers_executed(), 2);
    assert_eq!(kernel.workgroup_bytes(), 256);
}

#[test]
fn levels_track_launch_workgroup_and_invocation_scopes() {
    let kernel = compile(PHASE_FIRST, 64);
    let levels = kernel.levels();
    assert!(levels.contains(&Level::Launch));
    assert!(levels.contains(&Level::Workgroup));
    assert!(levels.contains(&Level::Invocation));
    // The branch condition `gpu.workgroup.id 0u32 ==` is workgroup-uniform, not launch-uniform.
    let condition = kernel
        .ir()
        .body
        .iter()
        .find_map(|node| match node {
            Node::If { condition, .. } => Some(*condition),
            _ => None,
        })
        .unwrap();
    assert_eq!(levels[condition], Level::Workgroup);
    let kernel = compile(PHASES, 64);
    let condition = kernel
        .ir()
        .body
        .iter()
        .find_map(|node| match node {
            Node::If { condition, .. } => Some(*condition),
            _ => None,
        })
        .unwrap();
    assert_eq!(kernel.levels()[condition], Level::Launch);
}

// ---------------------------------------------------------------- K014: divergent barriers

fn line_col(source: &str, needle: &str, occurrence: usize) -> String {
    let at = source.match_indices(needle).nth(occurrence).unwrap().0;
    let prefix = &source[..at];
    format!(
        "{}:{}",
        prefix.matches('\n').count() + 1,
        prefix.rsplit('\n').next().unwrap().chars().count() + 1
    )
}

/// ADR-K014-AC01: the barrier is rejected and the diagnostic names the source of the
/// non-uniformity with its location, for every shape of non-uniform condition.
#[test]
fn k014_ac01_a_barrier_under_a_varying_condition_reports_the_source_of_nonuniformity() {
    struct Case {
        source: &'static str,
        origin: &'static str,
        origin_at: (&'static str, usize),
        hops: &'static [&'static str],
    }
    let cases = [
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-local-index.kh"),
            origin: "gpu.local.index",
            origin_at: ("gpu.local.index 4u32 <", 0),
            hops: &["`<`"],
        },
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-tail-mask.kh"),
            origin: "gpu.active",
            origin_at: ("gpu.active if", 0),
            hops: &[],
        },
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-loaded-data.kh"),
            origin: "gpu.load",
            origin_at: ("gpu.load 0u32", 0),
            hops: &["`!=`"],
        },
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-select-chain.kh"),
            origin: "gpu.local.index",
            origin_at: ("gpu.local.index 1u32", 0),
            hops: &["`gpu.add.wrap`", "`<`", "`select`"],
        },
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-nested.kh"),
            origin: "gpu.local.index",
            origin_at: ("gpu.local.index 0u32", 0),
            hops: &["`==`"],
        },
        Case {
            source: include_str!("../examples/gpu-structured/rejected/divergent-in-repeat.kh"),
            origin: "gpu.index",
            origin_at: ("gpu.index 7u32", 0),
            hops: &["`>`"],
        },
    ];
    for case in cases {
        for wg in [1, 64, 256] {
            let error = reject(case.source, wg);
            assert_eq!(error.code, "E0521", "{}\n{}", error.message, case.source);
            // The primary span is the barrier itself.
            assert_eq!(
                &case.source[error.span.start..error.span.end],
                "gpu.workgroup.barrier"
            );
            let origin = format!(
                "`{}` at {}",
                case.origin,
                line_col(case.source, case.origin_at.0, case.origin_at.1)
            );
            assert!(
                error.message.contains(&origin),
                "missing `{origin}` in: {}",
                error.message
            );
            let mut cursor = 0;
            for hop in case.hops {
                let at = error.message[cursor..]
                    .find(hop)
                    .unwrap_or_else(|| panic!("missing hop {hop} in: {}", error.message));
                cursor += at;
            }
            assert!(error.message.contains("non-uniform control flow"));
        }
    }
}

#[test]
fn k014_ac01_hand_built_ir_gets_the_same_rejection_without_a_parser() {
    // `if (gpu.local.index < 4) { barrier }` assembled directly: verification, not the
    // parser, owns the rule.
    let span = Span::new(0, 1);
    let parameters = vec![
        Parameter {
            name: "x".into(),
            kind: ParameterKind::Storage {
                element: GpuType::U32,
                access: Access::Read,
            },
            span,
        },
        Parameter {
            name: "y".into(),
            kind: ParameterKind::Storage {
                element: GpuType::U32,
                access: Access::InOut,
            },
            span,
        },
    ];
    let value = |id, kind| Node::Value { id, kind, span };
    let build = |barrier_inside: bool| StructuredIr {
        name: "bar".into(),
        parameters: parameters.clone(),
        secret: vec![false, false],
        arrays: vec![],
        body: vec![
            value(0, ValueKind::LocalIndex),
            value(1, ValueKind::Constant(Scalar::U32(4))),
            value(
                2,
                ValueKind::Binary {
                    op: structured::SBinary::Lt,
                    left: 0,
                    right: 1,
                },
            ),
            Node::If {
                condition: 2,
                then: if barrier_inside {
                    vec![Node::Barrier { span }]
                } else {
                    vec![]
                },
                otherwise: vec![],
                span,
            },
            value(3, ValueKind::GlobalIndex),
            value(4, ValueKind::Load { binding: 0 }),
            Node::Store {
                binding: 1,
                value: 4,
                span,
            },
        ],
        source_bytes: 8,
    };
    let error = structured::verify(build(true), &limits(), &schedule(64)).unwrap_err();
    assert_eq!(error.code, "E0521");
    assert!(
        error.message.contains("`gpu.local.index` at bytes 0..1"),
        "{}",
        error.message
    );
    // The same IR without the barrier is accepted: the rule is about the barrier.
    structured::verify(build(false), &limits(), &schedule(64)).unwrap();
}

#[test]
fn k014_ac03_early_exit_words_do_not_exist_and_masked_tails_participate() {
    let error = reject(
        include_str!("../examples/gpu-structured/rejected/early-return.kh"),
        64,
    );
    assert_eq!(error.code, "E0503");
    assert!(error.message.contains("return"), "{}", error.message);
    for word in ["break", "continue", "discard", "while", "loop"] {
        let source = format!(
            "kernel k(in x Buffer<u32>, inout y Buffer<u32>) {{ gpu.workgroup.barrier {word} y gpu.index x gpu.index gpu.load gpu.store }}"
        );
        let error = reject(&source, 64);
        assert_eq!(error.code, "E0503", "{word}");
    }
    // Positive: the tail workgroup participates in the barrier. A length of one in a
    // workgroup of 64 leaves 63 inactive invocations that still reach it; the reference
    // would report R006 if any invocation skipped the barrier.
    let kernel = compile(REVERSE, 64);
    let out = structured::evaluate(
        &kernel,
        1,
        &[],
        vec![StorageData::U32(vec![9]), StorageData::U32(vec![SENTINEL])],
    )
    .unwrap();
    // Slot 0 mirrors slot 63, which holds the inactive-load fill.
    assert_eq!(out[1], StorageData::U32(vec![0]));
}

// ---------------------------------------------------------------- P010-T01: secret roles

#[test]
fn p010_t01_secret_indexed_memory_and_secret_control_flow_are_rejected() {
    let indexed = reject(
        include_str!("../examples/gpu-structured/rejected/secret-indexed.kh"),
        64,
    );
    assert_eq!(indexed.code, "E0524");
    assert!(
        indexed.message.contains("secret-indexed memory access"),
        "{}",
        indexed.message
    );
    assert!(
        indexed.message.contains("secret `binding key` at 7:37"),
        "{}",
        indexed.message
    );
    let branch = reject(
        include_str!("../examples/gpu-structured/rejected/secret-branch.kh"),
        64,
    );
    assert_eq!(branch.code, "E0524");
    assert!(
        branch.message.contains("secret-dependent control flow"),
        "{}",
        branch.message
    );
    let through = reject(
        include_str!("../examples/gpu-structured/rejected/secret-through-memory.kh"),
        64,
    );
    assert_eq!(through.code, "E0524");
    assert!(
        through.message.contains("secret-indexed memory access"),
        "{}",
        through.message
    );
    // A secret scalar parameter is tracked as well.
    let scalar = reject(
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>, secret s u32) { workgroup t u32 t gpu.local.index x gpu.index gpu.load gpu.workgroup.store gpu.workgroup.barrier y gpu.index t s gpu.workgroup.load gpu.store }",
        64,
    );
    assert_eq!(scalar.code, "E0524");
    assert!(
        scalar.message.contains("secret `parameter s` at"),
        "{}",
        scalar.message
    );
    let scalar_branch = reject(
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>, secret s bool) { s if { y gpu.index 1u32 gpu.store } }",
        64,
    );
    assert_eq!(scalar_branch.code, "E0524");
    // Secret data may flow into arithmetic, select data and stores.
    let kernel = compile(SECRET_MIX, 64);
    let out = structured::evaluate(
        &kernel,
        3,
        &[Scalar::U32(10)],
        vec![
            StorageData::U32(vec![1, 2, 3]),
            StorageData::U32(vec![5, 6, 7]),
            StorageData::U32(vec![0; 3]),
        ],
    );
    // Parameter order is key, x, y: `x` holds the key row here, `y` is the third binding.
    assert!(out.is_ok(), "{out:?}");
    // The role marker is defined only here: other profiles refuse it explicitly.
    let elementwise = khan::gpu::compile(
        "kernel k(in secret key Buffer<u32>, inout y Buffer<u32>) { y gpu.index key gpu.index gpu.load gpu.store }",
        &GpuLimits::default(),
        &Schedule::default(),
    )
    .unwrap_err();
    assert_eq!(elementwise.code, "E0503");
    assert!(elementwise.message.contains("structured workgroup profile"));
}

// ---------------------------------------------------------------- workgroup memory discipline

#[test]
fn workgroup_memory_races_uninitialized_reads_and_foreign_stores_are_rejected() {
    let header = "kernel k(in x Buffer<u32>, inout y Buffer<u32>) {\n workgroup t u32\n";
    let store = " t gpu.local.index x gpu.index gpu.load gpu.workgroup.store\n";
    let mirror =
        " t gpu.workgroup.size 1u32 gpu.sub.wrap gpu.local.index gpu.sub.wrap gpu.workgroup.load\n";
    let out = " y gpu.index";
    let finish = " gpu.store\n}";
    let cases: Vec<(String, &str)> = vec![
        // read-after-write: a foreign read right after the store
        (
            format!("{header}{store}{out}{mirror}{finish}"),
            "read-after-write race",
        ),
        // write-after-read: the foreign read is not separated from the next store
        (
            format!(
                "{header}{store} gpu.workgroup.barrier\n{mirror} let m\n t gpu.local.index m gpu.workgroup.store\n{out} m{finish}"
            ),
            "write-after-read race",
        ),
        // a store at a slot that is not gpu.local.index
        (
            format!(
                "{header}{store} gpu.workgroup.barrier\n t gpu.local.index 1u32 gpu.add.wrap 5u32 gpu.workgroup.store\n{out} 0u32{finish}"
            ),
            "must use gpu.local.index",
        ),
        // read before any write
        (
            format!("{header}{out} t gpu.local.index gpu.workgroup.load{finish}"),
            "before every slot is written",
        ),
        // a conditional store does not initialize the array
        (
            format!(
                "{header} gpu.local.index 4u32 < if {{{store} }}\n gpu.workgroup.barrier\n{out}{mirror}{finish}"
            ),
            "before every slot is written",
        ),
        // branches that may run concurrently conflict on the array
        (
            format!(
                "{header}{store} gpu.workgroup.barrier\n gpu.local.index 4u32 < if {{\n{mirror} let m\n }} else {{\n t gpu.local.index 0u32 gpu.workgroup.store\n }}\n{out} 0u32{finish}"
            ),
            "may run concurrently",
        ),
    ];
    for (source, expected) in cases {
        let error = reject(&source, 64);
        assert_eq!(error.code, "E0522", "{source}\n{}", error.message);
        assert!(
            error.message.contains(expected),
            "{source}\n{}",
            error.message
        );
    }
    // The corrected forms are accepted: barrier between store and foreign read, and the
    // foreign read is separated from the next store by a barrier.
    let ok = format!(
        "{header}{store} gpu.workgroup.barrier\n{mirror} let m\n gpu.workgroup.barrier\n t gpu.local.index m gpu.workgroup.store\n gpu.workgroup.barrier\n y gpu.index t gpu.local.index gpu.workgroup.load{finish}"
    );
    let kernel = compile(&ok, 64);
    assert_eq!(kernel.barriers_executed(), 3);
}

#[test]
fn structure_budget_and_type_rules_are_enforced() {
    let wrap = |body: &str| {
        format!(
            "kernel k(in x Buffer<u32>, inout y Buffer<u32>) {{ {body} y gpu.index x gpu.index gpu.load gpu.store }}"
        )
    };
    // (source, code, message fragment)
    let cases: Vec<(String, &str, &str)> = vec![
        (wrap("repeat 0u32 { }"), "E0502", "trip count"),
        (wrap("repeat 1025u32 { }"), "E0502", "trip count"),
        (wrap("repeat 5 { }"), "E0503", "literal"),
        (
            wrap(
                "repeat 4u32 { repeat 4u32 { repeat 4u32 { repeat 4u32 { repeat 4u32 { repeat 4u32 { gpu.workgroup.barrier } } } } } }",
            ),
            "E0502",
            "unrolled instruction budget",
        ),
        (wrap("gpu.repeat.index let i"), "E0501", "inside a repeat"),
        (wrap("1u32 if { }"), "E0501", "bool condition"),
        (wrap("true if { 1u32 }"), "E0501", "empty"),
        (wrap("else { }"), "E0500", "else"),
        (wrap("true if { } else"), "E0500", ""),
        (wrap("workgroup t f32"), "E0503", "u32 or i32"),
        (
            wrap("workgroup a u32 workgroup b u32 workgroup c u32 workgroup d u32 workgroup e u32"),
            "E0502",
            "workgroup array budget",
        ),
        (
            wrap("gpu.workgroup.barrier workgroup t u32"),
            "E0501",
            "precede",
        ),
        (wrap("1.5f32 drop"), "E0503", "f32"),
        (
            wrap("1u32 2i32 gpu.add.wrap drop"),
            "E0501",
            "unsupported GPU operation",
        ),
        (
            wrap("1u32 2u32 + drop"),
            "E0503",
            "checked integer arithmetic",
        ),
        (
            wrap("1i32 2u32 gpu.shl.mod drop"),
            "E0501",
            "unsupported GPU operation",
        ),
        (wrap("x gpu.atomic.add"), "E0503", "gpu.atomic.add"),
        (wrap("y 0u32 gpu.load drop"), "E0503", "proved gpu.index"),
        (wrap("y 0u32 1u32 gpu.store"), "E0503", "proved gpu.index"),
    ];
    for (source, code, fragment) in cases {
        let error = reject(&source, 64);
        assert_eq!(error.code, code, "{source}\n{}", error.message);
        assert!(
            error.message.contains(fragment),
            "{source}\n{}",
            error.message
        );
    }
    assert_eq!(
        structured::compile(REVERSE, &limits(), &schedule(0))
            .unwrap_err()
            .code,
        "E0502"
    );
    assert_eq!(
        structured::compile(REVERSE, &limits(), &schedule(257))
            .unwrap_err()
            .code,
        "E0502"
    );
    // The elementwise front end is unchanged: its structured words stay E0503 there.
    let error = khan::gpu::compile(
        include_str!("../examples/gpu-structured/rejected/divergent-local-index.kh"),
        &GpuLimits::default(),
        &Schedule::default(),
    )
    .unwrap_err();
    assert_eq!(error.code, "E0503");
    assert!(structured::uses_structured_profile(REVERSE));
    assert!(!structured::uses_structured_profile(
        "kernel k(in workgroup Buffer<u32>, inout y Buffer<u32>) { y gpu.index workgroup gpu.index gpu.load gpu.store }"
    ));
}

// ---------------------------------------------------------------- lowering structure

#[test]
fn nvptx_lowering_binds_every_barrier_to_the_entry_convergence_token_and_never_exits_early() {
    for (source, wg) in [
        (REVERSE, 64),
        (SUM, 64),
        (SCAN, 33),
        (PHASES, 256),
        (PHASE_FIRST, 1),
    ] {
        let kernel = compile(source, wg);
        let artifact = structured::emit_nvptx(
            &kernel,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
        )
        .unwrap();
        let ir = artifact.llvm_ir();
        assert!(ir.contains("convergent"), "{ir}");
        let barriers = ir
            .matches("call void @llvm.nvvm.barrier.cta.sync.aligned.all")
            .count();
        assert_eq!(barriers as u64, kernel.barriers_executed());
        assert_eq!(
            ir.matches("[ \"convergencectrl\"(token %conv) ]").count(),
            barriers
        );
        assert_eq!(ir.matches("ret void").count(), 1, "no early exit: {ir}");
        assert_eq!(ir.matches("convergence.entry()").count(), 2, "{ir}");
        assert!(ir.contains(&format!("\"nvvm.reqntid\"=\"{wg},1,1\"")));
        assert!(
            artifact.reflection().contains("structured-workgroup-0"),
            "{}",
            artifact.reflection()
        );
    }
}

#[test]
fn wgsl_lowering_keeps_every_barrier_in_uniform_control_and_masks_only_global_access() {
    for (source, wg) in [(REVERSE, 64), (SUM, 64), (PHASES, 33), (PHASE_FIRST, 256)] {
        let kernel = compile(source, wg);
        let artifact = structured::emit_wgsl(&kernel, "examples/test.kh").unwrap();
        let wgsl = &artifact.wgsl;
        assert_eq!(
            wgsl.matches("workgroupBarrier();").count() as u64,
            kernel.barriers_executed(),
            "{wgsl}"
        );
        assert!(!wgsl.contains("return"), "no early exit: {wgsl}");
        assert!(wgsl.contains(&format!("@workgroup_size({wg}, 1, 1)")));
        assert!(
            artifact
                .reflection
                .contains("\"abiVersion\":\"structured-workgroup-wgsl-0\"")
        );
        assert!(
            artifact
                .reflection
                .contains("\"maxComputeWorkgroupStorageSize\":")
        );
        // The global store is masked by `live`; the barrier never is.
        assert!(wgsl.contains("if (live) { b1[gid] ="), "{wgsl}");
        assert_eq!(wgsl.matches("// khan.abi ").count(), 1);
    }
}

#[test]
fn dispatch_plan_uses_the_elementwise_launch_contract() {
    let kernel = compile(REVERSE, 64);
    let binding = |identity, count: u64| BindingDescriptor {
        identity,
        element_count: count,
        byte_length: count * 4,
        byte_offset: 0,
        initialized: true,
    };
    let plan = structured::plan_dispatch(
        &kernel,
        1000,
        &[binding(1, 1000), binding(2, 1000)],
        &LaunchLimits::default(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.dimensions(), [16, 1, 1]);
    assert!(
        structured::plan_dispatch(
            &kernel,
            0,
            &[binding(1, 1000), binding(2, 1000)],
            &LaunchLimits::default()
        )
        .unwrap()
        .is_none()
    );
    // Short binding, aliased bindings and an uninitialized one are refused before any launch.
    assert!(
        structured::plan_dispatch(
            &kernel,
            1000,
            &[binding(1, 1000), binding(2, 999)],
            &LaunchLimits::default()
        )
        .is_err()
    );
    assert!(
        structured::plan_dispatch(
            &kernel,
            1000,
            &[binding(1, 1000), binding(1, 1000)],
            &LaunchLimits::default()
        )
        .is_err()
    );
    let mut cold = binding(2, 1000);
    cold.initialized = false;
    assert!(
        structured::plan_dispatch(
            &kernel,
            1000,
            &[binding(1, 1000), cold],
            &LaunchLimits::default()
        )
        .is_err()
    );
    let packed = kernel.pack_parameters(1000, &[]).unwrap();
    assert_eq!(packed.len(), 16);
    assert_eq!(&packed[..4], &1000u32.to_le_bytes());
}

// ---------------------------------------------------------------- signed i32 workgroup memory

const SIGNED: &str = include_str!("../examples/gpu-structured/tile-signed-max-i32.kh");

/// Independent oracle: y = max(own, mirrored) * -3 (wrapping) over each zero-padded tile.
fn signed_expected(x: &[i32], wg: usize) -> Vec<i32> {
    let mut out = Vec::with_capacity(x.len());
    for group in 0..x.len().div_ceil(wg) {
        let tile: Vec<i32> = (0..wg)
            .map(|lane| x.get(group * wg + lane).copied().unwrap_or(0))
            .collect();
        let end = (x.len() - group * wg).min(wg);
        out.extend((0..end).map(|l| tile[l].max(tile[wg - 1 - l]).wrapping_mul(-3)));
    }
    out
}
fn signed_inputs(length: usize, seed: u64) -> Vec<i32> {
    inputs(length, seed).into_iter().map(|v| v as i32).collect()
}

#[test]
fn signed_i32_workgroup_kernel_matches_an_independent_oracle_on_ragged_sizes() {
    for wg in WORKGROUPS {
        let kernel = compile(SIGNED, wg);
        assert_eq!(kernel.barriers_executed(), 1);
        for length in lengths(wg) {
            let x = signed_inputs(length as usize, 13);
            let result = structured::evaluate(
                &kernel,
                length,
                &[],
                vec![
                    StorageData::I32(x.clone()),
                    StorageData::I32(vec![i32::MIN; length as usize + 3]),
                ],
            )
            .unwrap();
            let mut expected = vec![i32::MIN; length as usize + 3];
            expected.splice(..length as usize, signed_expected(&x, wg as usize));
            assert_eq!(
                result[1],
                StorageData::I32(expected),
                "wg {wg} length {length}"
            );
        }
    }
    // A mixed-type store is refused: i32 workgroup memory takes only i32 values.
    let error = reject(
        "kernel k(in x Buffer<u32>, inout y Buffer<u32>) { workgroup t i32 t gpu.local.index x gpu.index gpu.load gpu.workgroup.store y gpu.index 0u32 gpu.store }",
        64,
    );
    assert_eq!(error.code, "E0501");
}

// ---------------------------------------------------------------- fault protocol

const GATHER: &str = include_str!("../examples/gpu-structured/tile-gather-u32.kh");

#[test]
fn out_of_range_workgroup_index_faults_the_minimum_active_invocation_and_keeps_converging() {
    for wg in [1u32, 5, 64, 256] {
        let kernel = compile(GATHER, wg);
        // In range everywhere: pick[i] = (i * 7) % wg is a permutation-free gather.
        for length in [0u32, 1, wg, wg + 3, 1000] {
            let pick: Vec<u32> = (0..length).map(|i| (i * 7) % wg).collect();
            let x = inputs(length as usize, 3);
            let out = structured::evaluate(
                &kernel,
                length,
                &[],
                vec![
                    StorageData::U32(pick.clone()),
                    StorageData::U32(x.clone()),
                    StorageData::U32(vec![SENTINEL; length as usize]),
                ],
            )
            .unwrap();
            let expected: Vec<u32> = (0..length as usize)
                .map(|i| {
                    let group = i / wg as usize;
                    tile(&x, wg as usize, group)[pick[i] as usize]
                })
                .collect();
            assert_eq!(
                out[2],
                StorageData::U32(expected),
                "wg {wg} length {length}"
            );
        }
        // Several failing lanes: the minimum failing invocation is reported, and a failing
        // tail lane (an index at or beyond the logical length) cannot fault.
        let length = 3 * wg + 2;
        let mut pick: Vec<u32> = (0..length).map(|i| i % wg).collect();
        pick[(length - 1) as usize] = wg;
        pick[(length - 2) as usize] = u32::MAX;
        pick[(wg / 2 + wg) as usize] = wg + 5;
        let error = structured::evaluate(
            &kernel,
            length,
            &[],
            vec![
                StorageData::U32(pick),
                StorageData::U32(inputs(length as usize, 3)),
                StorageData::U32(vec![0; length as usize]),
            ],
        )
        .unwrap_err();
        assert_eq!(error.code, "R005");
        assert!(
            error
                .message
                .contains(&format!("at invocation {}", wg / 2 + wg)),
            "wg {wg}: {}",
            error.message
        );
    }
}

// ---------------------------------------------------------------- soundness differential

fn generate(rng: &mut Rng, depth: usize, lets: &mut usize, repeats: usize) -> String {
    let mut out = String::new();
    let count = 2 + rng.next() as usize % 4;
    for _ in 0..count {
        let array = ["a", "b"][rng.next() as usize % 2];
        let other = ["a", "b"][rng.next() as usize % 2];
        let index = [
            "gpu.local.index",
            "gpu.workgroup.size 1u32 gpu.sub.wrap gpu.local.index gpu.sub.wrap",
            "0u32",
            "gpu.local.index gpu.local.index 1u32 gpu.add.wrap gpu.local.index 1u32 gpu.add.wrap gpu.workgroup.size < select",
        ][rng.next() as usize % 4];
        let value = match rng.next() % 4 {
            0 => "x gpu.index gpu.load".to_string(),
            1 => "gpu.local.index".to_string(),
            2 => format!("{}u32", rng.next() % 100),
            _ => format!("{other} {index} gpu.workgroup.load"),
        };
        match rng.next() % 10 {
            0..=2 => out += &format!("{array} gpu.local.index {value} gpu.workgroup.store\n"),
            3 | 4 => out += "gpu.workgroup.barrier\n",
            5 => out += &format!("y gpu.index {other} {index} gpu.workgroup.load gpu.store\n"),
            6 if depth < 3 => {
                let condition = [
                    "gpu.local.index 5u32 <",
                    "gpu.workgroup.id 0u32 ==",
                    "flag",
                    "gpu.active",
                ][rng.next() as usize % 4];
                out += &format!(
                    "{condition} if {{\n{}}}",
                    generate(rng, depth + 1, lets, repeats)
                );
                if rng.next().is_multiple_of(2) {
                    out += &format!(" else {{\n{}}}", generate(rng, depth + 1, lets, repeats));
                }
                out += "\n";
            }
            7 if depth < 3 && repeats < 2 => {
                out += &format!(
                    "repeat {}u32 {{\n{}}}\n",
                    1 + rng.next() % 3,
                    generate(rng, depth + 1, lets, repeats + 1)
                );
            }
            8 => {
                *lets += 1;
                out += &format!("{other} {index} gpu.workgroup.load let v{lets}\n");
                out += &format!("{array} gpu.local.index v{lets} gpu.workgroup.store\n");
            }
            _ => out += "gpu.workgroup.barrier\n",
        }
    }
    out
}

/// The static discipline must be sound against the dynamic detector: no accepted program may
/// hit a workgroup-memory race (R007), an uninitialized read or a barrier reached by a subset
/// (R006). Out-of-range loads are allowed to fault (R005); everything else is a flaw.
#[test]
fn accepted_random_programs_never_race_uninitialize_or_diverge_in_the_reference() {
    let mut rng = Rng(0xC0FFEE);
    let (mut accepted, mut rejected, mut executed) = (0, 0, 0);
    let mut reasons: std::collections::BTreeMap<&'static str, usize> = Default::default();
    for _ in 0..6000 {
        let mut lets = 0;
        let body = generate(&mut rng, 0, &mut lets, 0);
        let source = format!(
            "kernel k(in x Buffer<u32>, inout y Buffer<u32>, flag bool) {{\nworkgroup a u32\nworkgroup b u32\na gpu.local.index x gpu.index gpu.load gpu.workgroup.store\nb gpu.local.index gpu.local.index gpu.workgroup.store\n{body}y gpu.index x gpu.index gpu.load gpu.store\n}}"
        );
        for wg in [1u32, 3, 32, 64] {
            match structured::compile(&source, &limits(), &schedule(wg)) {
                Err(error) => {
                    rejected += 1;
                    *reasons.entry(error.code).or_default() += 1;
                }
                Ok(kernel) => {
                    accepted += 1;
                    for length in [0u32, 1, 5, wg, 2 * wg + 3, 150] {
                        for flag in [false, true] {
                            let x = inputs(length as usize, 11);
                            match structured::evaluate(
                                &kernel,
                                length,
                                &[Scalar::Bool(flag)],
                                vec![
                                    StorageData::U32(x),
                                    StorageData::U32(vec![SENTINEL; length as usize]),
                                ],
                            ) {
                                Ok(_) => executed += 1,
                                Err(error) if error.code == "R005" => executed += 1,
                                Err(error) => {
                                    panic!(
                                        "accepted program failed dynamically: {error}\nwg {wg} length {length}\n{source}"
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "differential: {accepted} accepted, {rejected} rejected {reasons:?}, {executed} executions"
    );
    assert!(accepted > 300, "{accepted}");
    assert!(
        reasons.get("E0522").copied().unwrap_or(0) > 300,
        "{reasons:?}"
    );
    assert!(
        reasons.get("E0521").copied().unwrap_or(0) > 20,
        "{reasons:?}"
    );
}

/// Deleting any one barrier of a verified example is a racy mutant; the static discipline must
/// refuse it (or, if some barrier is redundant, the mutant must still be dynamically race free).
#[test]
fn deleting_any_barrier_from_a_verified_example_is_refused_statically() {
    let mut total = 0;
    for source in [REVERSE, SUM, SCAN, PHASES, PHASE_FIRST, GATHER] {
        let positions: Vec<usize> = source
            .match_indices("gpu.workgroup.barrier")
            .map(|(at, _)| at)
            .filter(|at| {
                !source[..*at]
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim_start()
                    .starts_with('#')
            })
            .collect();
        assert!(!positions.is_empty());
        for at in positions {
            let mut mutant = source.to_string();
            mutant.replace_range(at..at + "gpu.workgroup.barrier".len(), "");
            total += 1;
            let error = structured::compile(&mutant, &limits(), &schedule(64))
                .expect_err(&format!("barrier at byte {at} is redundant?\n{mutant}"));
            assert_eq!(error.code, "E0522", "{}\n{mutant}", error.message);
        }
    }
    assert!(total >= 12, "{total}");
}

#[test]
fn optimized_ptx_keeps_every_barrier_and_the_convergent_structure() {
    for (source, wg) in [
        (REVERSE, 64),
        (SUM, 256),
        (SCAN, 33),
        (PHASES, 128),
        (PHASE_FIRST, 1),
        (GATHER, 64),
    ] {
        let kernel = compile(source, wg);
        let artifact = structured::emit_nvptx(
            &kernel,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm120,
            },
        )
        .unwrap();
        let ptx = artifact.compile_ptx(Path::new("llc")).unwrap();
        let text = ptx.ptx();
        let barriers = text.matches("bar.sync").count() as u64;
        assert_eq!(barriers, kernel.barriers_executed(), "{text}");
        assert!(text.contains(&format!(".reqntid {wg}, 1, 1")), "{text}");
        assert_eq!(text.matches("\n\tret;").count(), 1, "{text}");
    }
}

// ---------------------------------------------------------------- Naga validation and control

fn naga(path: &Path) -> std::process::Output {
    std::process::Command::new("naga")
        .args(["--capabilities", "none"])
        .arg(path)
        .output()
        .expect("Naga executable unavailable")
}

/// The pinned Naga validates every structured shader. It also ACCEPTS the same shader once a barrier
/// is moved under a varying condition: Naga does not implement `workgroupBarrier` uniformity
/// analysis, so it cannot serve as the WGSL-side control for K014-AC01 (the browser's own
/// compiler does; see `evidence/web/webgpu-structured/`). The acceptance is pinned here as an
/// observed limitation of the pinned tool, not as a property of the language.
#[test]
#[ignore = "requires the installed Naga CLI pinned in ci/policy.json; explicit offline validation is not browser/driver qualification"]
fn actual_offline_naga_validates_structured_shaders_and_does_not_check_barrier_uniformity() {
    let version = std::process::Command::new("naga")
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        pinned_tools::pinned_naga_version()
    );
    let dir = std::env::temp_dir().join(format!("khan-gpu-structured-naga-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut valid, mut mutants_accepted) = (0, 0);
    for (name, source) in [
        ("reverse", REVERSE),
        ("sum", SUM),
        ("scan", SCAN),
        ("phases", PHASES),
        ("phase-first", PHASE_FIRST),
        ("gather", GATHER),
        ("signed", SIGNED),
        ("secret-mix", SECRET_MIX),
    ] {
        for wg in [1u32, 33, 64, 256] {
            let wgsl = structured::emit_wgsl(&compile(source, wg), "private/test.kh")
                .unwrap()
                .wgsl;
            let path = dir.join(format!("{name}-{wg}.wgsl"));
            std::fs::write(&path, &wgsl).unwrap();
            let result = naga(&path);
            assert!(
                result.status.success(),
                "{name} wg {wg}: {}\n{wgsl}",
                String::from_utf8_lossy(&result.stderr)
            );
            valid += 1;
            // Control: the first barrier under a condition that varies per invocation.
            let Some(at) = wgsl.find("workgroupBarrier();") else {
                continue;
            };
            for (label, condition) in [("local-index", "lid < 4u"), ("tail-mask", "inside")] {
                let mut mutant = wgsl.clone();
                mutant.replace_range(
                    at..at + "workgroupBarrier();".len(),
                    &format!("if ({condition}) {{ workgroupBarrier(); }}"),
                );
                let path = dir.join(format!("{name}-{wg}-{label}.wgsl"));
                std::fs::write(&path, &mutant).unwrap();
                let result = naga(&path);
                assert!(
                    result.status.success(),
                    "{name} wg {wg} {label}: Naga now rejects the divergent barrier; update the control: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
                mutants_accepted += 1;
            }
        }
    }
    eprintln!(
        "Naga {}: {valid} structured shaders valid; {mutants_accepted} divergent-barrier mutants also accepted (no barrier uniformity analysis)",
        pinned_tools::pinned_naga_version()
    );
    assert_eq!(valid, 32);
    assert_eq!(mutants_accepted, 56);
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------- production CLI

fn cli(args: &[&dyn AsRef<std::ffi::OsStr>]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_khan"))
        .args(args.iter().map(|a| a.as_ref()))
        .output()
        .unwrap()
}

#[test]
fn production_cli_builds_structured_kernels_and_refuses_divergent_barriers_without_artifacts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("khan-gpu-structured-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "tile-reverse-u32",
        "tile-sum-u32",
        "tile-scan-u32",
        "tile-phases-u32",
        "tile-phase-workgroup-u32",
        "tile-gather-u32",
        "tile-signed-max-i32",
        "secret-mix-u32",
    ] {
        let source = root.join(format!("examples/gpu-structured/{name}.kh"));
        let wgsl = dir.join(format!("{name}.wgsl"));
        let result = cli(&[
            &"build",
            &source,
            &"--target",
            &"webgpu-wgsl",
            &"--workgroup-size",
            &"64",
            &"-o",
            &wgsl,
        ]);
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let text = std::fs::read_to_string(&wgsl).unwrap();
        assert!(text.contains("@workgroup_size(64, 1, 1)"), "{name}");
        let reflection = std::fs::read_to_string(dir.join(format!("{name}.reflect.json"))).unwrap();
        assert!(
            reflection.contains("\"abiVersion\":\"structured-workgroup-wgsl-0\""),
            "{name}"
        );
        let package = std::fs::read_to_string(dir.join(format!("{name}.gpu.json"))).unwrap();
        assert!(
            package.contains("\"abi_version\":\"structured-workgroup-wgsl-0\""),
            "{package}"
        );
        let ptx = dir.join(format!("{name}.ptx"));
        let result = cli(&[
            &"build",
            &source,
            &"--target",
            &"nvptx64",
            &"--gpu-arch",
            &"sm_120",
            &"--workgroup-size",
            &"64",
            &"-o",
            &ptx,
        ]);
        assert!(
            result.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let text = std::fs::read_to_string(&ptx).unwrap();
        assert_eq!(
            text.matches("bar.sync").count(),
            if name == "secret-mix-u32" {
                0
            } else {
                compile(&std::fs::read_to_string(&source).unwrap(), 64).barriers_executed() as usize
            },
            "{name}"
        );
        // The same sources stay refused by the AMDGPU target, which has no structured lowering.
        if name == "tile-reverse-u32" {
            let hsaco = dir.join("reverse.hsaco");
            let result = cli(&[
                &"build",
                &source,
                &"--target",
                &"amdgpu",
                &"--gpu-arch",
                &"gfx1030",
                &"-o",
                &hsaco,
            ]);
            assert_eq!(result.status.code(), Some(1));
            assert!(
                String::from_utf8_lossy(&result.stderr).contains("E0503"),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(!hsaco.exists());
        }
    }
    // Divergent barriers: refused on both targets, with the source of the non-uniformity, and
    // neither an output nor a sidecar is created.
    let fresh = dir.join("rejected");
    std::fs::create_dir_all(&fresh).unwrap();
    for name in [
        "divergent-local-index",
        "divergent-tail-mask",
        "divergent-loaded-data",
        "divergent-select-chain",
        "divergent-nested",
        "divergent-in-repeat",
    ] {
        let source = root.join(format!("examples/gpu-structured/rejected/{name}.kh"));
        for (target, output, extra) in [
            ("webgpu-wgsl", "out.wgsl", vec![]),
            ("nvptx64", "out.ptx", vec!["--gpu-arch", "sm_120"]),
        ] {
            let out = fresh.join(output);
            let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> =
                vec![&"build", &source, &"--target", &target];
            args.extend(extra.iter().map(|a| a as &dyn AsRef<std::ffi::OsStr>));
            args.extend::<[&dyn AsRef<std::ffi::OsStr>; 2]>([&"-o", &out]);
            let result = cli(&args);
            assert_eq!(result.status.code(), Some(1), "{name} {target}");
            let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
            assert!(
                stderr.contains("E0521: workgroup barrier is under non-uniform control flow"),
                "{name} {target}: {stderr}"
            );
            assert!(
                stderr.contains("derived from `gpu."),
                "{name} {target}: {stderr}"
            );
            assert_eq!(
                std::fs::read_dir(&fresh).unwrap().count(),
                0,
                "{name} {target}: artifacts left"
            );
        }
    }
    // The ADR-K014-AC01 repro that used to stop at E0503 is now a valid kernel: its barrier is at
    // top level, where every invocation reaches it.
    let repro = dir.join("repro.kh");
    std::fs::write(
        &repro,
        "kernel k(inout y Buffer<u32>) { y gpu.index 0u32 gpu.workgroup.barrier gpu.store }",
    )
    .unwrap();
    let out = dir.join("repro.wgsl");
    let result = cli(&[&"build", &repro, &"--target", &"webgpu-wgsl", &"-o", &out]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------- hardware

fn image(source: &str, workgroup_size: u32) -> khan::gpu::CompiledCubinArtifact {
    static CACHE: std::sync::Mutex<Vec<(String, khan::gpu::CompiledCubinArtifact)>> =
        std::sync::Mutex::new(Vec::new());
    let artifact = structured::emit_nvptx(
        &compile(source, workgroup_size),
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm120,
        },
    )
    .unwrap();
    let mut cache = CACHE.lock().unwrap();
    if let Some((_, image)) = cache.iter().find(|(text, _)| text == artifact.llvm_ir()) {
        return image.clone();
    }
    let image = artifact
        .compile_ptx(Path::new("llc"))
        .unwrap()
        .compile_cubin(Path::new("ptxas"))
        .unwrap();
    cache.push((artifact.llvm_ir().to_owned(), image.clone()));
    image
}
fn bytes(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect()
}
const PAD: usize = 256;
const LARGE_PRIME: u32 = 1_048_573;

/// Run only on an sm_120 NVIDIA GPU (compute capability 12.0; the receipt records the device). Missing tools/device are hard failures.
/// ```sh
/// CUDA_DISABLE_PTX_JIT=1 KHAN_GPU_STRUCTURED_RECEIPT=/new/path.json cargo test -p khan \
///   --test gpu_structured sm120 -- --ignored --nocapture
/// ```
/// `KHAN_GPU_STRUCTURED_QUICK=1` caps lengths at 4099 (used under compute-sanitizer).
#[test]
#[ignore = "requires an sm_120 NVIDIA GPU and CUDA_DISABLE_PTX_JIT=1"]
fn sm120_structured_kernels_match_cpu_reference_on_ragged_sizes_and_the_fault_protocol() {
    assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
    assert_ne!(std::env::var("CUDA_FORCE_PTX_JIT").as_deref(), Ok("1"));
    let quick = std::env::var("KHAN_GPU_STRUCTURED_QUICK").as_deref() == Ok("1");
    // 6 sources x 8 workgroup sizes (phases loads its image twice) plus 4 gather images.
    let options = CudaOptions {
        max_modules: 64,
        ..CudaOptions::native_aot()
    };
    let mut runtime = unsafe { CudaRuntime::load("libcuda.so.1", options) }.unwrap();
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.compute_capability, (12, 0));
    let stream = runtime.create_stream().unwrap();
    let sizes = [1u32, 2, 3, 33, 64, 100, 255, 256];
    let mut cells = 0usize;
    let mut rows = Vec::new();
    for port in PORTS {
        for wg in sizes {
            let image = image(port.source(), wg);
            let kernel = runtime.load_native_kernel(&image).unwrap();
            let checked = compile(port.source(), wg);
            let mut run_lengths = Vec::new();
            let mut list = lengths(wg);
            if matches!(wg, 33 | 64 | 100 | 255 | 256) {
                list.extend([65_521, 262_139, LARGE_PRIME]);
            }
            for length in list {
                if (wg <= 3 && length > 4099) || (quick && length > 4099) {
                    continue;
                }
                for pad in [0usize, PAD] {
                    let x = inputs(length as usize, 5);
                    let expected = port.expected(&x, wg as usize);
                    let mut input = x.clone();
                    input.extend(vec![0xA5A5_A5A5; pad]);
                    let mut output = vec![SENTINEL; length as usize];
                    output.extend(vec![SENTINEL; pad]);
                    let buffers = [
                        runtime.upload(GpuType::U32, &bytes(&input)).unwrap(),
                        runtime.upload(GpuType::U32, &bytes(&output)).unwrap(),
                    ];
                    let job = runtime
                        .submit(kernel, stream, &buffers, &port.scalars(), length, None)
                        .unwrap();
                    let done = runtime.wait(job).unwrap();
                    assert_eq!(
                        done.cubin_sha256.as_deref(),
                        Some(image.cubin_sha256()),
                        "native-only execution identity"
                    );
                    let result = words(&runtime.read(buffers[1]).unwrap());
                    let width = length as usize;
                    assert_eq!(
                        &result[..width],
                        &expected[..],
                        "{} wg {wg} length {length}: first mismatch {:?}",
                        port.name(),
                        result[..width]
                            .iter()
                            .zip(&expected)
                            .position(|(g, e)| g != e)
                    );
                    assert!(
                        result[width..].iter().all(|w| *w == SENTINEL),
                        "{} wg {wg} length {length}: logical tail was written",
                        port.name()
                    );
                    assert_eq!(words(&runtime.read(buffers[0]).unwrap()), input);
                    // The checked CPU reference is a third, separately derived answer.
                    if length <= 4099 && pad == 0 {
                        let reference = structured::evaluate(
                            &checked,
                            length,
                            &port.scalars(),
                            vec![StorageData::U32(x), StorageData::U32(output.clone())],
                        )
                        .unwrap();
                        assert_eq!(reference[1], StorageData::U32(result.clone()));
                    }
                    for buffer in buffers {
                        runtime.free(buffer).unwrap();
                    }
                    cells += 1;
                }
                run_lengths.push(length);
            }
            rows.push(serde_json::json!({
                "port": port.name(),
                "sourceSha256": khan::digest::sha256_hex(port.source().as_bytes()),
                "workgroupSize": wg,
                "cubinSha256": image.cubin_sha256(),
                "barriersPerInvocation": checked.barriers_executed(),
                "workgroupBytes": checked.workgroup_bytes(),
                "lengths": run_lengths,
            }));
        }
    }
    // Signed i32 workgroup memory: bit-exact against the signed oracle on the device.
    for wg in [1u32, 3, 33, 64, 100, 255, 256] {
        let image = image(SIGNED, wg);
        let kernel = runtime.load_native_kernel(&image).unwrap();
        let checked = compile(SIGNED, wg);
        let mut list = lengths(wg);
        if wg >= 33 {
            list.extend([65_521, LARGE_PRIME]);
        }
        let mut run_lengths = Vec::new();
        for length in list {
            if (wg <= 3 && length > 4099) || (quick && length > 4099) {
                continue;
            }
            let x = signed_inputs(length as usize, 21);
            let expected = signed_expected(&x, wg as usize);
            let as_words =
                |values: &[i32]| -> Vec<u32> { values.iter().map(|v| *v as u32).collect() };
            let mut input = as_words(&x);
            input.extend(vec![0xA5A5_A5A5; PAD]);
            let mut output = vec![SENTINEL; length as usize + PAD];
            let buffers = [
                runtime.upload(GpuType::I32, &bytes(&input)).unwrap(),
                runtime.upload(GpuType::I32, &bytes(&output)).unwrap(),
            ];
            let job = runtime
                .submit(kernel, stream, &buffers, &[], length, None)
                .unwrap();
            runtime.wait(job).unwrap();
            output = words(&runtime.read(buffers[1]).unwrap());
            assert_eq!(
                &output[..length as usize],
                &as_words(&expected)[..],
                "tile-signed-max wg {wg} length {length}"
            );
            assert!(output[length as usize..].iter().all(|w| *w == SENTINEL));
            if length <= 4099 {
                let reference = structured::evaluate(
                    &checked,
                    length,
                    &[],
                    vec![
                        StorageData::I32(x),
                        StorageData::I32(vec![i32::MIN; length as usize]),
                    ],
                )
                .unwrap();
                assert_eq!(reference[1], StorageData::I32(expected));
            }
            for buffer in buffers {
                runtime.free(buffer).unwrap();
            }
            cells += 1;
            run_lengths.push(length);
        }
        rows.push(serde_json::json!({
            "port": "tile-signed-max-i32",
            "sourceSha256": khan::digest::sha256_hex(SIGNED.as_bytes()),
            "workgroupSize": wg,
            "cubinSha256": image.cubin_sha256(),
            "barriersPerInvocation": checked.barriers_executed(),
            "workgroupBytes": checked.workgroup_bytes(),
            "lengths": run_lengths,
        }));
    }

    // Fault protocol on the device: a data-dependent workgroup index out of range by an active
    // invocation yields the minimum failing global invocation, matches the checked reference,
    // invalidates the output and never skips the barrier (the kernel completes).
    let mut faults = Vec::new();
    for wg in [1u32, 3, 64, 256] {
        let image = image(GATHER, wg);
        let kernel = runtime.load_native_kernel(&image).unwrap();
        let checked = compile(GATHER, wg);
        for (length, bad) in [
            (1u32, vec![0usize]),
            (wg + 1, vec![wg as usize]),
            (2 * wg + 3, vec![2 * wg as usize + 2, wg as usize + 1, 1]),
            (1000, vec![999, 998, 500]),
            (4099, vec![4098, 2048, 65]),
        ] {
            if bad.iter().any(|b| *b >= length as usize) {
                continue;
            }
            let mut pick: Vec<u32> = (0..length).map(|i| i % wg).collect();
            for (n, &position) in bad.iter().enumerate() {
                pick[position] = if n == 0 { u32::MAX } else { wg + n as u32 };
            }
            let first = (0..length as usize)
                .find(|&i| pick[i] >= wg)
                .expect("a failing invocation exists");
            let x = inputs(length as usize, 9);
            let reference = structured::evaluate(
                &checked,
                length,
                &[],
                vec![
                    StorageData::U32(pick.clone()),
                    StorageData::U32(x.clone()),
                    StorageData::U32(vec![0; length as usize]),
                ],
            )
            .unwrap_err();
            assert!(
                reference
                    .message
                    .contains(&format!("at invocation {first};"))
            );
            let buffers = [
                runtime.upload(GpuType::U32, &bytes(&pick)).unwrap(),
                runtime.upload(GpuType::U32, &bytes(&x)).unwrap(),
                runtime
                    .upload(GpuType::U32, &bytes(&vec![0; length as usize]))
                    .unwrap(),
            ];
            let job = runtime
                .submit(kernel, stream, &buffers, &[], length, None)
                .unwrap();
            let failure = runtime.wait(job).unwrap_err();
            assert!(
                failure
                    .detail
                    .contains(&format!("bounds fault lane {first};")),
                "wg {wg} length {length}: {failure}"
            );
            assert!(!runtime.inspect(buffers[2]).unwrap().validity);
            for buffer in buffers {
                runtime.free(buffer).unwrap();
            }
            faults.push(serde_json::json!({
                "workgroupSize": wg, "length": length,
                "failingInvocations": bad, "reportedMinimumInvocation": first,
            }));
        }
    }
    assert!(!faults.is_empty());

    runtime.destroy_stream(stream).unwrap();
    runtime.dispose().unwrap();
    let final_state = runtime.snapshot();
    assert_eq!(final_state.allocated_bytes, 0);
    assert_eq!(
        (
            final_state.buffers,
            final_state.streams,
            final_state.pending_jobs,
            final_state.modules
        ),
        (0, 0, 0, 0)
    );
    println!(
        "sm_120 structured: {cells} cells, {} fault cells passed; final state {final_state:?}",
        faults.len()
    );
    if let Ok(path) = std::env::var("KHAN_GPU_STRUCTURED_RECEIPT") {
        let receipt = serde_json::json!({
            "schemaVersion": 1,
            "kind": "khan-gpu-structured-hardware-receipt",
            "task": "P004-T01",
            "acceptance": "K014-AC01/02/03/04, P010-T01",
            "profile": "structured-workgroup-0 (Proposed choices in gpu.md)",
            "device": {
                "driverVersion": snapshot.driver_version,
                "computeCapability": [snapshot.compute_capability.0, snapshot.compute_capability.1],
            },
            "execution": "native-aot-sm120-ptx-jit-disabled",
            "quick": quick,
            "paddings": [0, PAD],
            "largePrime": LARGE_PRIME,
            "cellsPassed": cells,
            "oracle": "independent Rust per-workgroup tile arithmetic, bit-exact; checked CPU reference compared for lengths up to 4099; logical tail sentinel and input immutability checked",
            "kernels": rows,
            "faultCells": faults,
            "finalState": format!("{final_state:?}"),
        });
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        std::io::Write::write_all(
            &mut file,
            (serde_json::to_string_pretty(&receipt).unwrap() + "\n").as_bytes(),
        )
        .unwrap();
    }
}
