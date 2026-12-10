//! P005-T03: executed reference-model cases for subgroup/barrier/memory-scope/masked-tail
//! semantics of the emitted AMDGPU IR. The model (`khan::amdgpu::refmodel`) is a CPU
//! interpreter of the IR *text*; every expectation below comes from an independent oracle
//! (wrapping sums, exclusive prefix, histogram counts, naive ascending-k f32 matmul, bit-move
//! transpose), never from the host evaluator or from the interpreter. This proves IR-level
//! semantics only. It is not hardware evidence: this host has no `/dev/kfd`, nothing here ran
//! on an AMD device, and the model does not execute the code objects `llc` produces.
use khan::{
    amdgpu::{
        self, AmdArchitecture, AmdOptions, corpus,
        refmodel::{self, Binding, LaneOrder, Launch, ModelError, ProgramOutcome},
    },
    gpu::{self, GpuType, LaunchLimits, NvidiaArchitecture},
    gpu_collective_dag as dag, gpu_collective_source as collective, gpu_histogram,
    gpu_native_collective::{self as native, ResourceRole},
    gpu_tile, gpu_tile_nvptx,
    gpu_tile_plan::MatmulShape,
    gpu_transpose as transpose,
};

const HISTOGRAM: &str = include_str!("../examples/gpu-ports/histogram.kh");
const REDUCE: &str = include_str!("fixtures/collective-reduce.kh");
const SCAN: &str = include_str!("fixtures/collective-scan.kh");
const TRANSPOSE: &str = include_str!("fixtures/transpose-f32.kh");
const MATMUL: &str = include_str!("../examples/gpu-ports/tile-matmul.kh");
const MATMUL_RELU: &str = include_str!("../examples/gpu-ports/tile-matmul-relu.kh");
const SAXPY: &str = include_str!("../examples/saxpy.kh");
const SAXPY_RELU: &str = include_str!("../examples/gpu-ports/saxpy-relu.kh");
const VECTOR_ADD_F32: &str = include_str!("../examples/gpu-ports/vector-add-f32.kh");
const VECTOR_ADD_U32: &str = include_str!("../examples/gpu-ports/vector-add-u32.kh");
const SCATTER_ADD_U32: &str = include_str!("../examples/gpu-ports/atomic-scatter-add-u32.kh");
const NV: NvidiaArchitecture = NvidiaArchitecture::Sm80;
const TARGET: AmdArchitecture = AmdArchitecture::Gfx942;
const SENTINEL: u32 = 0xDEAD_BEEF;
const NO_FAULT: u32 = u32::MAX;
const ORDERS: [LaneOrder; 4] = [
    LaneOrder::Forward,
    LaneOrder::Reverse,
    LaneOrder::Shuffled(0x5EED),
    LaneOrder::Shuffled(0xC0FF_EE11),
];
const RAGGED: [u32; 11] = [0, 1, 2, 63, 64, 65, 127, 128, 129, 1025, 4097];

/// Deterministic xorshift64*; no external generator.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
    /// Finite f32 in roughly [-2, 2) with a full mantissa, so rounding matters.
    fn small_f32(&mut self) -> f32 {
        let unit = (self.next() >> 8) as f32 / (1u32 << 24) as f32;
        unit * 4.0 - 2.0
    }
}

fn limits() -> collective::Limits {
    let mut limits = collective::Limits::default();
    limits.host.max_work = 1_000_000_000;
    limits.host.max_scratch_bytes = 512 * 1024 * 1024;
    limits.host.max_staging_bytes = 512 * 1024 * 1024;
    limits
}
fn launch_limits() -> LaunchLimits {
    LaunchLimits {
        max_total_bytes: 134_217_728,
        ..LaunchLimits::default()
    }
}

// ---------------------------------------------------------------------------------------------
// Independent oracles
// ---------------------------------------------------------------------------------------------

fn wrapping_sum(values: &[u32]) -> u32 {
    values.iter().fold(0u32, |a, &b| a.wrapping_add(b))
}
fn exclusive_scan(values: &[u32]) -> Vec<u32> {
    let mut running = 0u32;
    values
        .iter()
        .map(|&v| {
            let before = running;
            running = running.wrapping_add(v);
            before
        })
        .collect()
}
fn finite_bits(bits: u32) -> bool {
    (bits >> 23) & 0xff != 0xff
}

#[derive(Clone, Copy, Debug)]
enum Pattern {
    Random,
    /// Every word 0xFFFFFFFF: every partial sum wraps.
    AllOnes,
    Ramp,
}
fn data(pattern: Pattern, length: u32) -> Vec<u32> {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03 ^ u64::from(length));
    (0..length)
        .map(|i| match pattern {
            Pattern::Random => rng.next(),
            Pattern::AllOnes => u32::MAX,
            Pattern::Ramp => i.wrapping_mul(2_654_435_761).wrapping_add(7),
        })
        .collect()
}

/// Naive row-major matmul, ascending k, separately rounded multiply and add (no FMA). Returns
/// the output bits and the minimum fault key under the documented fault classes: a nonfinite
/// A element faults the first output of its row, a nonfinite B element the first output of its
/// column, and a nonfinite product or running sum the output element itself. Nonfinite inputs
/// enter the chain as zero.
fn matmul_oracle(
    a: &[f32],
    b: &[f32],
    (m, k, n): (usize, usize, usize),
    relu: bool,
) -> (Vec<u32>, u32) {
    let mut fault = NO_FAULT;
    let mut note = |key: usize| fault = fault.min(key as u32);
    let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
    for r in 0..m {
        for kk in 0..k {
            if !a[r * k + kk].is_finite() {
                note(r * n);
            }
        }
    }
    for kk in 0..k {
        for c in 0..n {
            if !b[kk * n + c].is_finite() {
                note(c);
            }
        }
    }
    let mut out = vec![0u32; m * n];
    for r in 0..m {
        for c in 0..n {
            let mut acc = 0.0f32;
            let mut bad = false;
            for kk in 0..k {
                let product = clean(a[r * k + kk]) * clean(b[kk * n + c]);
                acc += product;
                bad |= !product.is_finite() || !acc.is_finite();
            }
            if bad {
                note(r * n + c);
            }
            if relu {
                acc = if acc > 0.0 { acc } else { 0.0 };
            }
            out[r * n + c] = acc.to_bits();
        }
    }
    (out, fault)
}

// ---------------------------------------------------------------------------------------------
// Corpus cases
// ---------------------------------------------------------------------------------------------

/// A checked NVPTX-side program, its caller inputs and the oracle's expectation.
struct Case {
    name: String,
    nv: native::NativeProgram,
    inputs: Vec<Binding>,
    /// Expected output bits; `None` when a fault leaves the output unspecified.
    expected: Option<Vec<u32>>,
    fault: u32,
}
impl Case {
    fn resources(&self, program: &corpus::AmdProgram) -> Vec<Binding> {
        let mut inputs = self.inputs.iter();
        program
            .resources()
            .iter()
            .map(|resource| {
                let filler = |n: u32, bits: u32| match resource.element {
                    GpuType::F32 => Binding::F32(vec![f32::from_bits(bits); n as usize]),
                    _ => Binding::U32(vec![bits; n as usize]),
                };
                match resource.role {
                    ResourceRole::Input => inputs.next().unwrap().clone(),
                    ResourceRole::Output => filler(resource.elements, SENTINEL),
                    ResourceRole::Scratch => filler(resource.elements, 0xA5A5_A5A5),
                }
            })
            .collect()
    }
    fn run(&self, program: &corpus::AmdProgram, order: LaneOrder) -> ProgramOutcome {
        refmodel::run_program(program, self.resources(program), order)
            .unwrap_or_else(|e| panic!("{}: {order:?}: {e}", self.name))
    }
    /// Run under every order, assert identical results, and check the oracle.
    fn verify(&self, architecture: AmdArchitecture, orders: &[LaneOrder]) -> ProgramOutcome {
        let program = corpus::port(&self.nv, architecture).unwrap();
        let first = self.run(&program, orders[0]);
        for &order in &orders[1..] {
            let again = self.run(&program, order);
            assert_eq!(first.fault, again.fault, "{}: {order:?}", self.name);
            assert_eq!(
                bits(&first.resources),
                bits(&again.resources),
                "{}: {order:?} differs from {:?}",
                self.name,
                orders[0]
            );
            assert_eq!(first.passes, again.passes, "{}: {order:?}", self.name);
        }
        assert_eq!(first.fault, self.fault, "{}: fault word", self.name);
        if let Some(expected) = &self.expected {
            let output = self.nv.inputs();
            assert_eq!(
                &first.resources[output].words(),
                expected,
                "{}: output",
                self.name
            );
        }
        first
    }
}
fn bits(resources: &[Binding]) -> Vec<Vec<u32>> {
    resources.iter().map(Binding::words).collect()
}

fn histogram_case(name: &str, indices: Vec<u32>, bins: u32) -> Case {
    let length = indices.len() as u32;
    let checked = gpu_histogram::compile(HISTOGRAM, length, bins, &limits()).unwrap();
    let nv = native::from_histogram(&checked, NV).unwrap();
    let mut counts = vec![0u32; bins as usize];
    let mut fault = NO_FAULT;
    for (lane, &index) in indices.iter().enumerate() {
        match counts.get_mut(index as usize) {
            Some(count) => *count += 1,
            None => fault = fault.min(lane as u32),
        }
    }
    Case {
        name: name.into(),
        nv,
        inputs: vec![Binding::U32(indices)],
        expected: Some(counts),
        fault,
    }
}
fn reduce_case(name: &str, input: Vec<u32>) -> Case {
    let checked = collective::compile(REDUCE, input.len() as u32, &limits()).unwrap();
    let nv =
        native::from_collective(&checked, NV, &launch_limits(), &dag::Limits::default()).unwrap();
    Case {
        name: name.into(),
        nv,
        expected: Some(vec![wrapping_sum(&input)]),
        inputs: vec![Binding::U32(input)],
        fault: NO_FAULT,
    }
}
fn scan_case(name: &str, input: Vec<u32>) -> Case {
    let checked = collective::compile(SCAN, input.len() as u32, &limits()).unwrap();
    let nv =
        native::from_collective(&checked, NV, &launch_limits(), &dag::Limits::default()).unwrap();
    let expected = exclusive_scan(&input);
    Case {
        name: name.into(),
        nv,
        // An empty scan dispatches nothing: the output (also empty) is trivially unchanged.
        expected: Some(expected),
        inputs: vec![Binding::U32(input)],
        fault: NO_FAULT,
    }
}
fn transpose_case(name: &str, rows: u32, columns: u32, source: Vec<u32>) -> Case {
    let options = transpose::SourceLimits {
        host: limits().host,
        ..Default::default()
    };
    let checked = transpose::compile(TRANSPOSE, rows, columns, &options).unwrap();
    let nv = native::from_transpose(
        &checked,
        NV,
        &launch_limits(),
        &transpose::Limits::default(),
    )
    .unwrap();
    let mut expected = vec![SENTINEL; source.len()];
    let mut fault = NO_FAULT;
    for r in 0..rows as usize {
        for c in 0..columns as usize {
            let linear = r * columns as usize + c;
            if finite_bits(source[linear]) {
                expected[c * rows as usize + r] = source[linear];
            } else {
                fault = fault.min(linear as u32);
            }
        }
    }
    Case {
        name: name.into(),
        nv,
        inputs: vec![Binding::F32(
            source.iter().map(|&b| f32::from_bits(b)).collect(),
        )],
        expected: Some(expected),
        fault,
    }
}
fn matmul_case(name: &str, relu: bool, shape: (u32, u32, u32), a: Vec<f32>, b: Vec<f32>) -> Case {
    let (m, k, n) = shape;
    let source = if relu { MATMUL_RELU } else { MATMUL };
    let checked = gpu_tile::compile(source, MatmulShape::rank2(m, k, n), &limits()).unwrap();
    let nv = gpu_tile_nvptx::lower_source(&checked, NV).unwrap();
    let (expected, fault) = matmul_oracle(&a, &b, (m as usize, k as usize, n as usize), relu);
    Case {
        name: name.into(),
        nv,
        inputs: vec![Binding::F32(a), Binding::F32(b)],
        // A fault leaves the output unspecified (the device invalidates it).
        expected: (fault == NO_FAULT).then_some(expected),
        fault,
    }
}
fn random_matrix(seed: u64, len: usize) -> Vec<f32> {
    let mut rng = Rng(seed);
    (0..len).map(|_| rng.small_f32()).collect()
}

// ---------------------------------------------------------------------------------------------
// Histogram
// ---------------------------------------------------------------------------------------------

#[test]
fn histogram_collisions_zero_bins_and_faults_match_the_counting_oracle() {
    let mut rng = Rng(0xABCD_1234);
    let uniform = |rng: &mut Rng, n: u32, bins: u32| -> Vec<u32> {
        (0..n).map(|_| rng.next() % bins).collect()
    };
    let cases: Vec<(&str, Vec<u32>, u32)> = vec![
        ("uniform 1000x17", uniform(&mut rng, 1000, 17), 17),
        ("all one bin", vec![5; 1000], 17),
        ("single bin table", vec![0; 300], 1),
        (
            "one hot bin plus noise",
            {
                let mut v = uniform(&mut rng, 777, 64);
                v.iter_mut().step_by(3).for_each(|x| *x = 9);
                v
            },
            64,
        ),
        ("descending", (0..257).rev().map(|i| i % 31).collect(), 31),
        (
            "strided across workgroups",
            (0..4097).map(|i| (i * 64) % 4093 % 40).collect(),
            40,
        ),
        ("zero length", vec![], 17),
        ("zero length zero bins", vec![], 0),
        ("one lane", vec![3], 4),
        // An empty bin table faults every index; the minimum failing lane is 0.
        ("zero bins", vec![0, 1, 2], 0),
        (
            "one out-of-range index",
            {
                let mut v = uniform(&mut rng, 500, 17);
                v[321] = 17;
                v
            },
            17,
        ),
        (
            "many out-of-range, minimum wins",
            {
                let mut v = uniform(&mut rng, 700, 17);
                for lane in [650, 300, 299, 64, 699, 400] {
                    v[lane] = 17 + lane as u32;
                }
                v
            },
            17,
        ),
        (
            "out-of-range at lane 0 of a later group",
            {
                let mut v = uniform(&mut rng, 200, 8);
                v[128] = u32::MAX;
                v
            },
            8,
        ),
    ];
    for (name, indices, bins) in cases {
        let case = histogram_case(name, indices, bins);
        let outcome = case.verify(TARGET, &ORDERS);
        // Fill + count are barrier-free.
        assert!(
            outcome.passes.iter().all(|p| p.barriers_released == 0),
            "{name}"
        );
    }
    // The all-one-bin case really collides: every lane lands in the same word.
    let case = histogram_case("collide", vec![5; 4096], 17);
    let outcome = case.verify(TARGET, &ORDERS);
    assert_eq!(outcome.resources[1].words()[5], 4096);
}

// ---------------------------------------------------------------------------------------------
// Reduce and scan
// ---------------------------------------------------------------------------------------------

#[test]
fn reduce_matches_the_wrapping_sum_on_ragged_lengths() {
    for length in RAGGED {
        for pattern in [Pattern::Random, Pattern::AllOnes, Pattern::Ramp] {
            let name = format!("reduce {length} {pattern:?}");
            let case = reduce_case(&name, data(pattern, length));
            case.verify(TARGET, &ORDERS);
        }
    }
}

#[test]
fn scan_matches_the_exclusive_prefix_on_ragged_lengths() {
    for length in RAGGED {
        for pattern in [Pattern::Random, Pattern::AllOnes, Pattern::Ramp] {
            let name = format!("scan {length} {pattern:?}");
            let case = scan_case(&name, data(pattern, length));
            let outcome = case.verify(TARGET, &ORDERS);
            if length == 0 {
                assert!(
                    outcome.passes.is_empty(),
                    "an empty scan dispatches nothing"
                );
            }
        }
    }
}

#[test]
fn multi_pass_reduce_and_scan_up_to_65k_elements_match_the_oracles() {
    let orders = [LaneOrder::Forward, LaneOrder::Shuffled(0xABAD_1DEA)];
    for pattern in [Pattern::Random, Pattern::AllOnes, Pattern::Ramp] {
        let reduce = reduce_case("reduce 65521", data(pattern, 65_521));
        let outcome = reduce.verify(TARGET, &orders);
        assert!(
            outcome.passes.len() >= 3,
            "65521 elements plan several passes"
        );
        scan_case("scan 65521", data(pattern, 65_521)).verify(TARGET, &orders);
    }
}

// ---------------------------------------------------------------------------------------------
// Transpose
// ---------------------------------------------------------------------------------------------

fn transpose_source(rows: u32, columns: u32) -> Vec<u32> {
    let mut rng = Rng(0xABCD_EF01 ^ u64::from(rows * columns) ^ (u64::from(rows) << 32));
    let mut source: Vec<u32> = (0..rows * columns)
        .map(|_| {
            let mut value = rng.next();
            if !finite_bits(value) {
                value &= !(1 << 23);
            }
            value
        })
        .collect();
    for (i, word) in source.iter_mut().enumerate() {
        match i % 97 {
            0 => *word = 0x8000_0000, // -0.0
            1 => *word = 0x0000_0001, // smallest subnormal
            2 => *word = 0x7f7f_ffff, // f32::MAX
            _ => {}
        }
    }
    source
}

#[test]
fn transpose_moves_bits_exactly_on_ragged_tile_edges() {
    for (rows, columns) in [(1, 1), (8, 8), (13, 29), (64, 9), (9, 64), (7, 1), (1, 8)] {
        let name = format!("transpose {rows}x{columns}");
        let outcome = transpose_case(&name, rows, columns, transpose_source(rows, columns))
            .verify(TARGET, &ORDERS);
        // One barrier per workgroup, every workgroup of the 8x8-tile grid participates.
        let groups = u64::from(rows.div_ceil(8) * columns.div_ceil(8));
        assert_eq!(outcome.passes[0].barriers_released, groups, "{name}");
    }
}

#[test]
fn transpose_nonfinite_sources_fault_the_minimum_source_index_and_store_nothing() {
    // (rows, columns, [(source-linear position, bits)]); the oracle takes the minimum.
    type BadSources = Vec<(usize, u32)>;
    let cases: [(u32, u32, BadSources); 5] = [
        (1, 1, vec![(0, 0x7f80_0000)]),
        (9, 9, vec![(80, 0x7fc0_0000)]),
        (
            9,
            9,
            vec![(80, 0xff80_0000), (40, 0x7f80_0001), (41, 0x7fff_ffff)],
        ),
        (17, 15, vec![(254, 0xffc0_0000), (100, 0x7f80_0000)]),
        (
            3,
            100,
            vec![(299, 0x7f80_0000), (150, 0xff80_0000), (149, 0x7f80_0000)],
        ),
    ];
    for (rows, columns, bad) in cases {
        let mut source: Vec<u32> = (0..rows * columns).map(|i| 0x3f80_0000 + i).collect();
        for &(position, word) in &bad {
            source[position] = word;
        }
        let minimum = bad.iter().map(|&(p, _)| p).min().unwrap() as u32;
        let name = format!("transpose fault {rows}x{columns}");
        let case = transpose_case(&name, rows, columns, source);
        assert_eq!(case.fault, minimum, "oracle: {name}");
        // The expectation keeps the sentinel at every nonfinite source's destination.
        case.verify(TARGET, &ORDERS);
    }
}

// ---------------------------------------------------------------------------------------------
// Tile matmul
// ---------------------------------------------------------------------------------------------

#[test]
fn matmul_is_bit_exact_against_the_naive_ascending_k_separate_fmul_fadd() {
    // k = 1, 5, 9, 13, 24, 7 are mostly not multiples of the 8-wide k block.
    let shapes = [
        (1, 1, 1),
        (9, 5, 7),
        (16, 24, 8),
        (5, 13, 3),
        (17, 9, 10),
        (3, 7, 9),
        (8, 8, 8),
    ];
    for (i, &shape) in shapes.iter().enumerate() {
        let (m, k, n) = (shape.0 as usize, shape.1 as usize, shape.2 as usize);
        for relu in [false, true] {
            let a = random_matrix(0x1000 + i as u64, m * k);
            let b = random_matrix(0x2000 + i as u64, k * n);
            let name = format!("matmul{} {m}x{k}x{n}", if relu { "-relu" } else { "" });
            let outcome = matmul_case(&name, relu, shape, a, b).verify(TARGET, &ORDERS);
            // Two barriers per 8-wide k block, in every workgroup.
            let groups = u64::from(shape.2.div_ceil(8) * shape.0.div_ceil(8));
            let blocks = u64::from(shape.1.div_ceil(8));
            assert_eq!(
                outcome.passes[0].barriers_released,
                2 * blocks * groups,
                "{name}"
            );
        }
    }
}

#[test]
fn matmul_relu_clamps_negative_and_keeps_positive_results() {
    // 1x1x1 with a negative and a positive product pins both select arms.
    for (a, b) in [(-1.5f32, 2.0f32), (1.5, 2.0), (0.0, -3.0), (-0.0, 3.0)] {
        let case = matmul_case("relu sign", true, (1, 1, 1), vec![a], vec![b]);
        let outcome = case.verify(TARGET, &ORDERS);
        let expected = if a * b > 0.0 { a * b } else { 0.0 };
        assert_eq!(outcome.resources[2].words(), vec![expected.to_bits()]);
    }
}

#[test]
fn matmul_nonfinite_inputs_and_overflow_fault_the_documented_output_key() {
    // Nonfinite A element (row 2) faults row 2's first output: 2 * 7.
    let mut a = random_matrix(1, 9 * 5);
    let b = random_matrix(2, 5 * 7);
    a[2 * 5 + 3] = f32::INFINITY;
    let case = matmul_case("matmul A inf", false, (9, 5, 7), a.clone(), b.clone());
    assert_eq!(case.fault, 14);
    case.verify(TARGET, &ORDERS);
    // Nonfinite B element in column 4 faults output 4, and the minimum with A's key wins.
    let mut b2 = b.clone();
    b2[2 * 7 + 4] = f32::NAN;
    let case = matmul_case("matmul B nan", false, (9, 5, 7), a, b2);
    assert_eq!(case.fault, 4);
    case.verify(TARGET, &ORDERS);
    // Finite inputs whose product overflows: the output element itself faults.
    let case = matmul_case(
        "matmul 1x1x1 overflow",
        false,
        (1, 1, 1),
        vec![3.0e38],
        vec![3.0e38],
    );
    assert_eq!(case.fault, 0);
    case.verify(TARGET, &ORDERS);
    // A running sum overflows: 2e38 + 2e38 in row 1, so row 1's first output faults.
    let mut a = vec![1.0f32; 3 * 2];
    let b = vec![1.0f32; 2 * 4];
    a[2] = 2.0e38;
    a[3] = 2.0e38;
    let case = matmul_case("matmul sum overflow", false, (3, 2, 4), a, b);
    assert_eq!(case.fault, 4, "row 1 overflows from its first output");
    case.verify(TARGET, &ORDERS);
}

// ---------------------------------------------------------------------------------------------
// Elementwise kernels from `amdgpu::emit`
// ---------------------------------------------------------------------------------------------

fn elementwise(source: &str) -> amdgpu::AmdArtifact {
    let checked = gpu::compile(source, &Default::default(), &Default::default()).unwrap();
    amdgpu::emit(
        &checked,
        &AmdOptions {
            architecture: TARGET,
        },
    )
    .unwrap()
}
fn run_elementwise(
    artifact: &amdgpu::AmdArtifact,
    bindings: Vec<Binding>,
    scalars: Vec<u32>,
    length: u32,
    order: LaneOrder,
) -> Result<refmodel::Outcome, ModelError> {
    let workgroup = artifact.workgroup_size();
    let mut launch = Launch::new(
        artifact.llvm_ir(),
        [length.div_ceil(workgroup), 1, 1],
        workgroup,
        bindings,
    );
    launch.scalars = scalars;
    launch.logical_length = length;
    launch.order = order;
    refmodel::run(launch)
}
/// Run under every order and require identical bindings and fault word.
fn elementwise_all_orders(
    artifact: &amdgpu::AmdArtifact,
    bindings: &[Binding],
    scalars: &[u32],
    length: u32,
) -> refmodel::Outcome {
    let mut first: Option<refmodel::Outcome> = None;
    for order in ORDERS {
        let outcome = run_elementwise(artifact, bindings.to_vec(), scalars.to_vec(), length, order)
            .unwrap_or_else(|e| panic!("{order:?}: {e}"));
        match &first {
            None => first = Some(outcome),
            Some(reference) => {
                assert_eq!(reference.fault, outcome.fault, "{order:?}");
                assert_eq!(
                    bits(&reference.bindings),
                    bits(&outcome.bindings),
                    "{order:?}"
                );
            }
        }
    }
    first.unwrap()
}

#[test]
fn saxpy_and_vector_add_apply_exactly_the_masked_lanes() {
    let saxpy = elementwise(SAXPY);
    let saxpy_relu = elementwise(SAXPY_RELU);
    let add_f32 = elementwise(VECTOR_ADD_F32);
    let add_u32 = elementwise(VECTOR_ADD_U32);
    let a = 1.75f32;
    for length in [0u32, 1, 2, 63, 64, 65, 127, 128, 129, 200] {
        // Physically larger than the logical length: the tail must stay untouched.
        for padding in [0usize, 5] {
            let n = length as usize + padding;
            let x = random_matrix(11 + u64::from(length), n);
            let y = random_matrix(22 + u64::from(length), n);
            let outcome = elementwise_all_orders(
                &saxpy,
                &[Binding::F32(x.clone()), Binding::F32(y.clone())],
                &[a.to_bits()],
                length,
            );
            assert_eq!(outcome.fault, NO_FAULT);
            let expected: Vec<u32> = (0..n)
                .map(|i| {
                    if i < length as usize {
                        (a * x[i] + y[i]).to_bits()
                    } else {
                        y[i].to_bits()
                    }
                })
                .collect();
            assert_eq!(
                outcome.bindings[1].words(),
                expected,
                "saxpy {length}+{padding}"
            );
            assert_eq!(outcome.bindings[0].words(), Binding::F32(x.clone()).words());

            let outcome = elementwise_all_orders(
                &saxpy_relu,
                &[Binding::F32(x.clone()), Binding::F32(y.clone())],
                &[a.to_bits()],
                length,
            );
            let expected: Vec<u32> = (0..n)
                .map(|i| {
                    if i < length as usize {
                        let t = a * x[i] + y[i];
                        (if t > 0.0 { t } else { 0.0 }).to_bits()
                    } else {
                        y[i].to_bits()
                    }
                })
                .collect();
            assert_eq!(
                outcome.bindings[1].words(),
                expected,
                "saxpy-relu {length}+{padding}"
            );

            let c0 = vec![f32::from_bits(SENTINEL); n];
            let outcome = elementwise_all_orders(
                &add_f32,
                &[
                    Binding::F32(x.clone()),
                    Binding::F32(y.clone()),
                    Binding::F32(c0),
                ],
                &[],
                length,
            );
            let expected: Vec<u32> = (0..n)
                .map(|i| {
                    if i < length as usize {
                        (x[i] + y[i]).to_bits()
                    } else {
                        SENTINEL
                    }
                })
                .collect();
            assert_eq!(
                outcome.bindings[2].words(),
                expected,
                "add f32 {length}+{padding}"
            );

            let xs: Vec<u32> = x.iter().map(|v| v.to_bits()).collect();
            let ys: Vec<u32> = y.iter().map(|v| v.to_bits()).collect();
            let outcome = elementwise_all_orders(
                &add_u32,
                &[
                    Binding::U32(xs.clone()),
                    Binding::U32(ys.clone()),
                    Binding::U32(vec![SENTINEL; n]),
                ],
                &[],
                length,
            );
            let expected: Vec<u32> = (0..n)
                .map(|i| {
                    if i < length as usize {
                        xs[i].wrapping_add(ys[i])
                    } else {
                        SENTINEL
                    }
                })
                .collect();
            assert_eq!(
                outcome.bindings[2].words(),
                expected,
                "add u32 {length}+{padding}"
            );
        }
    }
}

#[test]
fn elementwise_kernels_fault_the_minimum_lane_of_a_short_binding() {
    let saxpy = elementwise(SAXPY);
    let length = 100u32;
    let x = random_matrix(5, 100);
    let y = random_matrix(6, 100);
    // x is short at lane 70, y at lane 30: the minimum failing lane wins; lanes below it work.
    for (x_len, y_len, fault) in [
        (70usize, 100usize, 70u32),
        (100, 30, 30),
        (70, 30, 30),
        (100, 100, NO_FAULT),
    ] {
        let outcome = elementwise_all_orders(
            &saxpy,
            &[
                Binding::F32(x[..x_len].to_vec()),
                Binding::F32(y[..y_len].to_vec()),
            ],
            &[2.5f32.to_bits()],
            length,
        );
        assert_eq!(outcome.fault, fault, "x {x_len} y {y_len}");
        let healthy = x_len.min(y_len).min(length as usize);
        for i in 0..y_len {
            let expected = if i < healthy { 2.5 * x[i] + y[i] } else { y[i] };
            assert_eq!(
                outcome.bindings[1].words()[i],
                expected.to_bits(),
                "lane {i}"
            );
        }
    }
}

#[test]
fn atomic_scatter_add_resolves_collisions_and_faults_out_of_range_indices() {
    let scatter = elementwise(SCATTER_ADD_U32);
    let mut rng = Rng(0x5CA7_7E12);
    let bins = 13u32;
    let length = 333u32;
    let values: Vec<u32> = (0..length).map(|_| rng.next()).collect();
    let initial: Vec<u32> = (0..bins).map(|_| rng.next()).collect();
    let expected_for = |indices: &[u32]| {
        let mut out = initial.clone();
        let mut fault = NO_FAULT;
        for (lane, &index) in indices.iter().enumerate() {
            match out.get_mut(index as usize) {
                Some(slot) => *slot = slot.wrapping_add(values[lane]),
                None => fault = fault.min(lane as u32),
            }
        }
        (out, fault)
    };
    let mut cases: Vec<(&str, Vec<u32>)> = vec![
        ("all collide on bin 0", vec![0; length as usize]),
        (
            "all collide on the last bin",
            vec![bins - 1; length as usize],
        ),
        ("random", (0..length).map(|_| rng.next() % bins).collect()),
        (
            "two hot bins",
            (0..length)
                .map(|i| if i % 5 == 0 { 3 } else { 4 })
                .collect(),
        ),
    ];
    let mut faulty: Vec<u32> = (0..length).map(|_| rng.next() % bins).collect();
    for lane in [300usize, 70, 71, 200] {
        faulty[lane] = bins + lane as u32;
    }
    cases.push(("out-of-range minimum is lane 70", faulty));
    for (name, indices) in cases {
        let (expected, fault) = expected_for(&indices);
        let outcome = elementwise_all_orders(
            &scatter,
            &[
                Binding::U32(indices.clone()),
                Binding::U32(values.clone()),
                Binding::U32(initial.clone()),
            ],
            &[],
            length,
        );
        assert_eq!(outcome.bindings[2].words(), expected, "{name}");
        assert_eq!(outcome.fault, fault, "{name}");
        assert_eq!(outcome.barriers_released, 0, "{name}");
    }
}

// ---------------------------------------------------------------------------------------------
// Targets and barrier accounting
// ---------------------------------------------------------------------------------------------

/// The seven corpus programs, each with deterministic inputs and oracle expectations.
fn corpus_cases() -> Vec<Case> {
    let mut rng = Rng(0xFEED_5EED);
    let indices: Vec<u32> = (0..1000).map(|_| rng.next() % 17).collect();
    vec![
        histogram_case("histogram-1000x17", indices, 17),
        reduce_case("reduce-1", data(Pattern::Random, 1)),
        reduce_case("reduce-5000", data(Pattern::Random, 5000)),
        scan_case("scan-5000", data(Pattern::Ramp, 5000)),
        transpose_case("transpose-13x29", 13, 29, transpose_source(13, 29)),
        matmul_case(
            "matmul-16x24x8",
            false,
            (16, 24, 8),
            random_matrix(31, 16 * 24),
            random_matrix(32, 24 * 8),
        ),
        matmul_case(
            "matmul-relu-9x5x7",
            true,
            (9, 5, 7),
            random_matrix(33, 9 * 5),
            random_matrix(34, 5 * 7),
        ),
    ]
}

#[test]
fn every_corpus_kernel_passes_the_model_on_all_six_reviewed_targets() {
    let reference = corpus_cases();
    for case in &reference {
        let base = corpus::port(&case.nv, AmdArchitecture::ALL[0]).unwrap();
        let expected = case.verify(AmdArchitecture::ALL[0], &[LaneOrder::Forward]);
        for architecture in AmdArchitecture::ALL.into_iter().skip(1) {
            let program = corpus::port(&case.nv, architecture).unwrap();
            // The IR text is target independent except for the attribute group.
            for (kernel, base_kernel) in program.kernels().iter().zip(base.kernels()) {
                let strip = |ir: &str| -> Vec<String> {
                    ir.lines()
                        .filter(|l| !l.starts_with("attributes #0"))
                        .map(str::to_string)
                        .collect()
                };
                assert_eq!(
                    strip(kernel.artifact.llvm_ir()),
                    strip(base_kernel.artifact.llvm_ir()),
                    "{} {architecture:?}",
                    case.name
                );
            }
            let outcome = case.verify(architecture, &[LaneOrder::Forward, LaneOrder::Shuffled(77)]);
            assert_eq!(
                bits(&outcome.resources),
                bits(&expected.resources),
                "{} {architecture:?}",
                case.name
            );
        }
    }
}

#[test]
fn barriers_released_equal_the_sealed_barrier_count_times_participating_workgroups() {
    for case in corpus_cases() {
        let program = corpus::port(&case.nv, TARGET).unwrap();
        let outcome = case.verify(TARGET, &[LaneOrder::Forward, LaneOrder::Reverse]);
        assert_eq!(
            outcome.passes.len(),
            program.passes().len(),
            "{}",
            case.name
        );
        let mut total = 0;
        for (stats, pass) in outcome.passes.iter().zip(program.passes()) {
            let kernel = &program.kernels()[pass.kernel];
            let groups: u64 = pass.grid.iter().map(|&d| u64::from(d)).product();
            // Matmul's barriers sit in the k loop: they repeat once per 8-wide k block.
            let repeats = if case.name.starts_with("matmul") {
                u64::from(match pass.scalars[1] {
                    gpu::Scalar::U32(k) => k.div_ceil(8),
                    other => panic!("matmul k scalar {other:?}"),
                })
            } else {
                1
            };
            assert_eq!(
                stats.barriers_released,
                kernel.barriers as u64 * groups * repeats,
                "{} kernel {}",
                case.name,
                pass.kernel
            );
            // One epoch per workgroup plus one per release.
            assert_eq!(
                stats.epochs,
                stats.barriers_released + groups,
                "{}",
                case.name
            );
            total += stats.barriers_released;
        }
        if case.name.starts_with("histogram") {
            assert_eq!(total, 0);
        } else {
            assert!(total > 0, "{} has barriers", case.name);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Negative tests: hand-written IR the model must reject
// ---------------------------------------------------------------------------------------------

const HEADER: &str = "target triple = \"amdgcn-amd-amdhsa\"\n\
declare i32 @llvm.amdgcn.workitem.id.x()\n\
declare i32 @llvm.amdgcn.workgroup.id.x()\n\
declare void @llvm.amdgcn.s.barrier()\n";
const ABI: &str = "ptr addrspace(1) %b0, i64 %len0, i32 %length, ptr addrspace(1) %fault";

fn kernel_text(globals: &str, body: &str) -> String {
    format!(
        "{HEADER}{globals}define amdgpu_kernel void @probe({ABI}) #0 !reqd_work_group_size !0 {{\n{body}}}\nattributes #0 = {{ convergent \"amdgpu-flat-work-group-size\"=\"64,64\" }}\n!0 = !{{i32 64, i32 1, i32 1}}\n"
    )
}
fn run_text(
    text: &str,
    grid: [u32; 3],
    length: u32,
    words: usize,
    order: LaneOrder,
) -> Result<refmodel::Outcome, ModelError> {
    let mut launch = Launch::new(text, grid, 64, vec![Binding::U32(vec![0; words])]);
    launch.logical_length = length;
    launch.order = order;
    refmodel::run(launch)
}
/// The error must be the same under every order: the detectors do not depend on scheduling.
fn all_orders_error(text: &str, grid: [u32; 3], length: u32, words: usize) -> ModelError {
    let mut first: Option<ModelError> = None;
    for order in ORDERS {
        let error = run_text(text, grid, length, words, order).expect_err("must be rejected");
        match &first {
            None => first = Some(error),
            Some(reference) => assert_eq!(
                std::mem::discriminant(reference),
                std::mem::discriminant(&error),
                "{order:?}: {reference} vs {error}"
            ),
        }
    }
    first.unwrap()
}

#[test]
fn tail_lanes_that_return_before_a_barrier_are_barrier_divergence() {
    // The pre-fix NVVM tail guard shape: lanes >= length `ret` before the workgroup barrier.
    let text = kernel_text(
        "",
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %inside = icmp ult i32 %tid, %length\n  br i1 %inside, label %sync, label %exit\nsync:\n  call void @llvm.amdgcn.s.barrier()\n  br label %exit\nexit:\n  ret void\n",
    );
    let error = all_orders_error(&text, [1, 1, 1], 40, 4);
    let ModelError::BarrierDivergence { kernel, detail, .. } = &error else {
        panic!("{error}")
    };
    assert_eq!(kernel, "probe");
    assert!(detail.contains("exited while"), "{detail}");
    // Full participation of the same kernel is accepted and releases exactly one barrier.
    let outcome = run_text(&text, [1, 1, 1], 64, 4, LaneOrder::Forward).unwrap();
    assert_eq!(outcome.barriers_released, 1);
    assert_eq!(outcome.epochs, 2);
}

#[test]
fn lanes_waiting_at_different_barrier_call_sites_are_barrier_divergence() {
    let text = kernel_text(
        "",
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %low = icmp ult i32 %tid, 32\n  br i1 %low, label %first, label %second\nfirst:\n  call void @llvm.amdgcn.s.barrier()\n  br label %exit\nsecond:\n  call void @llvm.amdgcn.s.barrier()\n  br label %exit\nexit:\n  ret void\n",
    );
    let error = all_orders_error(&text, [1, 1, 1], 64, 4);
    let ModelError::BarrierDivergence { detail, .. } = &error else {
        panic!("{error}")
    };
    assert!(
        detail.contains("block first") && detail.contains("block second"),
        "{detail}"
    );
}

const ROTATE_GLOBALS: &str = "@tile = internal addrspace(3) global [64 x i32] undef, align 4\n";
fn rotate_body(barrier: bool) -> String {
    let sync = if barrier {
        "  fence syncscope(\"workgroup\") release\n  call void @llvm.amdgcn.s.barrier()\n  fence syncscope(\"workgroup\") acquire\n"
    } else {
        ""
    };
    format!(
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %mine = getelementptr [64 x i32], ptr addrspace(3) @tile, i32 0, i32 %tid\n  %square = mul i32 %tid, %tid\n  store i32 %square, ptr addrspace(3) %mine, align 4\n{sync}  %next = add i32 %tid, 1\n  %wrapped = and i32 %next, 63\n  %theirs = getelementptr [64 x i32], ptr addrspace(3) @tile, i32 0, i32 %wrapped\n  %value = load i32, ptr addrspace(3) %theirs, align 4\n  %slot = getelementptr i32, ptr addrspace(1) %b0, i32 %tid\n  store i32 %value, ptr addrspace(1) %slot, align 4\n  ret void\n"
    )
}

#[test]
fn a_neighbour_lds_read_without_a_barrier_is_a_race_and_with_one_is_clean() {
    let racy = kernel_text(ROTATE_GLOBALS, &rotate_body(false));
    let error = all_orders_error(&racy, [1, 1, 1], 64, 64);
    let ModelError::Race {
        space,
        first,
        second,
        ..
    } = &error
    else {
        panic!("{error}")
    };
    assert_eq!(space, "lds @tile");
    assert_ne!(first.lane, second.lane);
    assert!([first.access, second.access].contains(&"store"));
    // With the release/barrier/acquire triple the same kernel is race free, schedule
    // independent, and every lane sees its neighbour's value.
    let clean = kernel_text(ROTATE_GLOBALS, &rotate_body(true));
    let expected: Vec<u32> = (0..64u32).map(|t| ((t + 1) & 63).pow(2)).collect();
    for order in ORDERS {
        let outcome = run_text(&clean, [1, 1, 1], 64, 64, order).unwrap();
        assert_eq!(outcome.bindings[0].words(), expected, "{order:?}");
    }
}

#[test]
fn two_plain_stores_to_one_word_are_a_race_within_and_across_workgroups() {
    let body = "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %slot = getelementptr i32, ptr addrspace(1) %b0, i32 0\n  store i32 %tid, ptr addrspace(1) %slot, align 4\n  ret void\n";
    let text = kernel_text("", body);
    // Two lanes of one workgroup.
    let error = all_orders_error(&text, [1, 1, 1], 64, 4);
    assert!(
        matches!(&error, ModelError::Race { first, second, .. }
        if first.group == second.group && first.access == "store" && second.access == "store"),
        "{error}"
    );
    // One lane per workgroup is not enough: workgroups are unordered with each other.
    let one_lane = kernel_text(
        "",
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %block = call i32 @llvm.amdgcn.workgroup.id.x()\n  %first = icmp eq i32 %tid, 0\n  br i1 %first, label %write, label %exit\nwrite:\n  %slot = getelementptr i32, ptr addrspace(1) %b0, i32 0\n  store i32 %block, ptr addrspace(1) %slot, align 4\n  br label %exit\nexit:\n  ret void\n",
    );
    let error = all_orders_error(&one_lane, [2, 1, 1], 64, 4);
    assert!(
        matches!(&error, ModelError::Race { first, second, .. } if first.group != second.group),
        "{error}"
    );
    // A single workgroup with that one writer is fine.
    run_text(&one_lane, [1, 1, 1], 64, 4, LaneOrder::Forward).unwrap();
}

#[test]
fn plain_access_to_an_atomically_updated_word_is_a_race_but_atomics_alone_are_not() {
    let atomic = "  %slot = getelementptr i32, ptr addrspace(1) %b0, i32 0\n  %old = atomicrmw add ptr addrspace(1) %slot, i32 1 monotonic, align 4\n";
    let atomics_only = kernel_text("", &format!("entry:\n{atomic}  ret void\n"));
    for order in ORDERS {
        let outcome = run_text(&atomics_only, [3, 1, 1], 64, 4, order).unwrap();
        assert_eq!(outcome.bindings[0].words()[0], 192, "{order:?}");
    }
    let mixed = kernel_text(
        "",
        &format!(
            "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %first = icmp eq i32 %tid, 0\n  br i1 %first, label %peek, label %bump\npeek:\n  %p = getelementptr i32, ptr addrspace(1) %b0, i32 0\n  %seen = load i32, ptr addrspace(1) %p, align 4\n  ret void\nbump:\n{atomic}  ret void\n"
        ),
    );
    let error = all_orders_error(&mixed, [1, 1, 1], 64, 4);
    assert!(matches!(error, ModelError::Race { .. }), "{error}");
}

#[test]
fn out_of_bounds_global_and_lds_accesses_are_reported() {
    // Lane 63 loads word 63 of a 4-word binding.
    let global = kernel_text(
        "",
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %slot = getelementptr i32, ptr addrspace(1) %b0, i32 %tid\n  %v = load i32, ptr addrspace(1) %slot, align 4\n  ret void\n",
    );
    let error = all_orders_error(&global, [1, 1, 1], 64, 4);
    assert!(
        matches!(&error, ModelError::OutOfBounds { space, .. } if space == "global binding 0"),
        "{error}"
    );
    // Reading one word past a 64-word LDS array.
    let lds = kernel_text(
        ROTATE_GLOBALS,
        "entry:\n  %p = getelementptr [64 x i32], ptr addrspace(3) @tile, i32 0, i32 64\n  store i32 1, ptr addrspace(3) %p, align 4\n  ret void\n",
    );
    let error = run_text(&lds, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
    assert!(
        matches!(&error, ModelError::OutOfBounds { space, byte_offset: 256, .. } if space == "lds @tile"),
        "{error}"
    );
    // A negative index is also out of bounds, not a wrapped valid address.
    let negative = kernel_text(
        "",
        "entry:\n  %p = getelementptr i32, ptr addrspace(1) %b0, i64 -1\n  store i32 1, ptr addrspace(1) %p, align 4\n  ret void\n",
    );
    let error = run_text(&negative, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
    assert!(
        matches!(
            error,
            ModelError::OutOfBounds {
                byte_offset: -4,
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn reading_an_lds_word_nobody_wrote_is_reported() {
    let text = kernel_text(
        ROTATE_GLOBALS,
        "entry:\n  %p = getelementptr [64 x i32], ptr addrspace(3) @tile, i32 0, i32 3\n  %v = load i32, ptr addrspace(3) %p, align 4\n  ret void\n",
    );
    let error = run_text(&text, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
    assert!(
        matches!(&error, ModelError::UninitializedLds { word: 3, .. }),
        "{error}"
    );
}

#[test]
fn text_outside_the_subset_fails_closed_with_the_exact_line() {
    for line in [
        "%x = fdiv float 1.0, 2.0",
        "%x = call i32 @llvm.amdgcn.mbcnt.lo(i32 -1, i32 0)",
        "%x = load i64, ptr addrspace(1) %b0, align 8",
        "%x = sdiv i32 4, 2",
        "fence syncscope(\"agent\") release",
        "%x = atomicrmw xchg ptr addrspace(1) %b0, i32 1 monotonic, align 4",
    ] {
        let text = kernel_text("", &format!("entry:\n  {line}\n  ret void\n"));
        let error = run_text(&text, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
        assert_eq!(error, ModelError::Unsupported(line.to_string()));
    }
    // Unknown top-level text and a missing terminator are also refused.
    let top = format!("{HEADER}@weird = global i32 0\n");
    let error = run_text(&top, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
    assert_eq!(
        error,
        ModelError::Unsupported("@weird = global i32 0".into())
    );
    let open = kernel_text(
        "",
        "entry:\n  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n",
    );
    let error = run_text(&open, [1, 1, 1], 1, 4, LaneOrder::Forward).unwrap_err();
    assert_eq!(
        error,
        ModelError::Unsupported("block entry has no terminator".into())
    );
}

#[test]
fn a_lane_that_never_stops_exhausts_the_step_budget() {
    let text = kernel_text("", "entry:\n  br label %spin\nspin:\n  br label %spin\n");
    let mut launch = Launch::new(&text, [1, 1, 1], 64, vec![Binding::U32(vec![0; 4])]);
    launch.step_budget = 10_000;
    let error = refmodel::run(launch).unwrap_err();
    assert!(
        matches!(
            &error,
            ModelError::StepBudget {
                budget: 10_000,
                lane: 0,
                ..
            }
        ),
        "{error}"
    );
}

#[test]
fn launches_that_do_not_match_the_kernel_abi_are_rejected() {
    let text = kernel_text("", "entry:\n  ret void\n");
    // Wrong binding count.
    let error = refmodel::run(Launch::new(&text, [1, 1, 1], 64, vec![])).unwrap_err();
    assert!(matches!(error, ModelError::Launch(_)), "{error}");
    // Workgroup size differing from the kernel's `reqd_work_group_size`.
    let error = refmodel::run(Launch::new(
        &text,
        [1, 1, 1],
        32,
        vec![Binding::U32(vec![0])],
    ))
    .unwrap_err();
    assert!(matches!(error, ModelError::Launch(_)), "{error}");
}
