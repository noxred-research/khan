//! Tile/mask planning and fusion legality for the fixed 8x8 tiled f32 matmul (P006-T01).
//!
//! The extents, masks, shared-memory plan and the ReLU epilogue rule implement the
//! Proposed tensor profile in `docs/spec/gpu.md`: 8x8 output tiles, 64 lanes, K blocks of
//! 8 in ascending order, guarded loads with an explicit fill, K=0 writes zero, empty
//! outputs dispatch nothing, and `gpu.tensor.matmul.relu` applies ReLU only after the
//! complete dot product with no observable pre-activation intermediate. Everything here is
//! pure checked arithmetic: shape and size errors are rejected before any allocation or
//! launch. This is a plan and legality model, not a device qualification.
use crate::gpu::GpuType;
use crate::gpu_collectives::{self as host, Operation};
use crate::source::{Diagnostic, Span};

pub const TILE: u32 = 8;
pub const LANES: u32 = TILE * TILE;
pub const K_BLOCK: u32 = TILE;
/// Two 8x8 f32 tiles (A and B), initialized by every lane before use.
pub const SHARED_BYTES: u32 = 2 * LANES * 4;
/// Matches the CUDA runtime's per-submission logical cap and the other native programs.
pub const MAX_ELEMENTS: u64 = 1_048_576;
pub const MAX_BATCH: u32 = 65_535;

fn plan_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0514", message, Span::default())
}
fn graph_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0515", message, Span::default())
}

/// `C[batch][m][n] = A[batch][m][k] x B[batch][k][n]`, contiguous row-major.
/// Rank two uses `batch == 1`; equal batching is mandatory, never implicit broadcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatmulShape {
    pub rank: u8,
    pub batch: u32,
    pub m: u32,
    pub k: u32,
    pub n: u32,
}
impl MatmulShape {
    pub fn rank2(m: u32, k: u32, n: u32) -> Self {
        Self {
            rank: 2,
            batch: 1,
            m,
            k,
            n,
        }
    }
    pub fn rank3(batch: u32, m: u32, k: u32, n: u32) -> Self {
        Self {
            rank: 3,
            batch,
            m,
            k,
            n,
        }
    }
    fn product(&self, factors: [u32; 3]) -> Result<u64, Diagnostic> {
        factors
            .iter()
            .try_fold(1u64, |acc, &f| acc.checked_mul(u64::from(f)))
            .ok_or_else(|| plan_error("tile plan element-count arithmetic overflow"))
    }
    /// Element counts of A, B and C (checked u64, before any cap or allocation).
    pub fn elements(&self) -> Result<[u64; 3], Diagnostic> {
        Ok([
            self.product([self.batch, self.m, self.k])?,
            self.product([self.batch, self.k, self.n])?,
            self.product([self.batch, self.m, self.n])?,
        ])
    }
}

/// Immutable schedule minted only by [`plan_matmul`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatmulPlan {
    shape: MatmulShape,
    grid: [u32; 3],
    k_blocks: u32,
    elements: [u64; 3],
}
impl MatmulPlan {
    pub fn shape(&self) -> MatmulShape {
        self.shape
    }
    /// `[ceil(N/8), ceil(M/8), batch]`; every workgroup has 64 lanes.
    pub fn grid(&self) -> [u32; 3] {
        self.grid
    }
    /// `ceil(K/8)`; zero for K=0, which still writes zero to every output.
    pub fn k_blocks(&self) -> u32 {
        self.k_blocks
    }
    /// Element counts of A, B and C.
    pub fn elements(&self) -> [u64; 3] {
        self.elements
    }
    pub fn workgroups(&self) -> u64 {
        self.grid.iter().map(|&g| u64::from(g)).product()
    }
    pub fn shared_bytes(&self) -> u32 {
        SHARED_BYTES
    }
    /// One barrier after the guarded loads and one before shared reuse, per K block.
    pub fn barriers_per_workgroup(&self) -> u64 {
        2 * u64::from(self.k_blocks)
    }
}

/// Validate every size with checked arithmetic and mint the schedule. `Ok(None)` is the
/// empty output (M, N or batch zero): no dispatch and no allocation. A K of zero with a
/// nonempty output is a real dispatch that writes zeros.
pub fn plan_matmul(shape: MatmulShape) -> Result<Option<MatmulPlan>, Diagnostic> {
    if shape.rank != 2 && shape.rank != 3 {
        return Err(plan_error("matmul rank must be two or three"));
    }
    if shape.rank == 2 && shape.batch != 1 {
        return Err(plan_error("rank-two matmul has exactly one batch"));
    }
    if shape.batch > MAX_BATCH {
        return Err(plan_error("matmul batch exceeds the grid-z limit"));
    }
    let elements = shape.elements()?;
    if elements.iter().any(|&e| e > MAX_ELEMENTS) {
        return Err(plan_error(
            "matmul tensor element count exceeds the target cap",
        ));
    }
    if shape.m == 0 || shape.n == 0 || shape.batch == 0 {
        return Ok(None);
    }
    let grid = [shape.n.div_ceil(TILE), shape.m.div_ceil(TILE), shape.batch];
    // Bounded by the element caps (n, m <= 2^20 when the output is nonempty) but kept explicit.
    if grid[0] > 1 << 20 || grid[1] > 1 << 20 {
        return Err(plan_error("matmul grid exceeds the target dimension cap"));
    }
    Ok(Some(MatmulPlan {
        shape,
        grid,
        k_blocks: shape.k.div_ceil(K_BLOCK),
        elements,
    }))
}

/// `gpu.tile.mask`: element `(i, j)` is true exactly when the checked coordinate
/// `origin + (i, j)` lies in `extent` (no wraparound).
pub fn tile_mask(origin: [u32; 2], extent: [u32; 2]) -> [[bool; 8]; 8] {
    let mut mask = [[false; 8]; 8];
    for (i, row) in mask.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = u64::from(origin[0]) + (i as u64) < u64::from(extent[0])
                && u64::from(origin[1]) + (j as u64) < u64::from(extent[1]);
        }
    }
    mask
}

/// What the exhaustive access walk observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessAudit {
    pub workgroups: u64,
    pub a_loads: u64,
    pub a_masked_off: u64,
    pub b_loads: u64,
    pub b_masked_off: u64,
    pub stores: u64,
    pub stores_masked_off: u64,
}

/// Walk every workgroup, K block and lane exactly as the kernel does and prove that a
/// true mask never addresses outside the tensor (K008-AC02's "masked accesses perform no
/// out-of-range load or store" as an IR-level assertion), that each A element is loaded
/// once per column tile, each B element once per row tile, and each C element stored
/// exactly once. `budget` bounds the lane steps examined; an over-budget walk fails
/// rather than sampling.
pub fn audit_masked_accesses(plan: &MatmulPlan, budget: u64) -> Result<AccessAudit, Diagnostic> {
    let MatmulShape { batch, m, k, n, .. } = plan.shape;
    let steps = plan
        .workgroups()
        .checked_mul(u64::from(plan.k_blocks.max(1)))
        .and_then(|s| s.checked_mul(u64::from(LANES)))
        .ok_or_else(|| plan_error("access audit work overflow"))?;
    if steps > budget {
        return Err(plan_error("access audit work budget exceeded"));
    }
    let [a_total, b_total, c_total] = plan.elements;
    let mut a_seen = vec![0u32; a_total as usize];
    let mut b_seen = vec![0u32; b_total as usize];
    let mut c_seen = vec![0u8; c_total as usize];
    let mut audit = AccessAudit {
        workgroups: plan.workgroups(),
        a_loads: 0,
        a_masked_off: 0,
        b_loads: 0,
        b_masked_off: 0,
        stores: 0,
        stores_masked_off: 0,
    };
    let (m, k, n, tile) = (u64::from(m), u64::from(k), u64::from(n), u64::from(TILE));
    for bz in 0..u64::from(batch) {
        for by in 0..u64::from(plan.grid[1]) {
            for bx in 0..u64::from(plan.grid[0]) {
                for kb in 0..u64::from(plan.k_blocks) {
                    for lane in 0..u64::from(LANES) {
                        let (ly, lx) = (lane / tile, lane % tile);
                        let (row, kcol) = (by * tile + ly, kb * tile + lx);
                        if row < m && kcol < k {
                            let index = ((bz * m + row) * k + kcol) as usize;
                            a_seen[index] += 1;
                            audit.a_loads += 1;
                        } else {
                            audit.a_masked_off += 1;
                        }
                        let (krow, col) = (kb * tile + ly, bx * tile + lx);
                        if krow < k && col < n {
                            let index = ((bz * k + krow) * n + col) as usize;
                            b_seen[index] += 1;
                            audit.b_loads += 1;
                        } else {
                            audit.b_masked_off += 1;
                        }
                    }
                }
                for lane in 0..u64::from(LANES) {
                    let (row, col) = (by * tile + lane / tile, bx * tile + lane % tile);
                    if row < m && col < n {
                        c_seen[((bz * m + row) * n + col) as usize] += 1;
                        audit.stores += 1;
                    } else {
                        audit.stores_masked_off += 1;
                    }
                }
            }
        }
    }
    if a_seen.iter().any(|&c| c != plan.grid[0])
        || b_seen.iter().any(|&c| c != plan.grid[1])
        || c_seen.iter().any(|&c| c != 1)
    {
        return Err(plan_error(
            "tile coverage lost or duplicated an element or addressed outside a tensor",
        ));
    }
    Ok(audit)
}

// ------------------------------------------------------------------ fusion legality

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TensorRole {
    /// Caller-supplied, read-only.
    Input,
    /// Caller-visible initialized `inout` result.
    Output,
    /// Compiler-private intermediate, never visible to the caller.
    Scratch,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphTensor {
    pub name: String,
    pub shape: Vec<u64>,
    pub element: GpuType,
    pub role: TensorRole,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphStep {
    Matmul {
        left: usize,
        right: usize,
        output: usize,
    },
    MatmulRelu {
        left: usize,
        right: usize,
        output: usize,
    },
    Relu {
        input: usize,
        output: usize,
    },
}
impl GraphStep {
    fn reads(&self) -> Vec<usize> {
        match *self {
            Self::Matmul { left, right, .. } | Self::MatmulRelu { left, right, .. } => {
                vec![left, right]
            }
            Self::Relu { input, .. } => vec![input],
        }
    }
    fn write(&self) -> usize {
        match *self {
            Self::Matmul { output, .. }
            | Self::MatmulRelu { output, .. }
            | Self::Relu { output, .. } => output,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileGraph {
    pub tensors: Vec<GraphTensor>,
    pub steps: Vec<GraphStep>,
}

/// Why a ReLU was left as its own step. Refusals are decisions, never errors: the
/// graph stays valid and the transformation is simply not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FusionRefusal {
    /// The ReLU input is not produced by an unfused matmul.
    NoMatmulProducer,
    /// The pre-activation tensor is an input or caller-visible output.
    PreActivationObservable,
    /// Another step also reads the pre-activation tensor.
    PreActivationConsumed,
    /// A step between the matmul and the ReLU touches the ReLU destination.
    DestinationHazard,
    /// The ReLU destination is one of the matmul operands (in-place).
    DestinationAliasesOperand,
}
impl FusionRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoMatmulProducer => "no-matmul-producer",
            Self::PreActivationObservable => "pre-activation-observable",
            Self::PreActivationConsumed => "pre-activation-consumed",
            Self::DestinationHazard => "destination-hazard",
            Self::DestinationAliasesOperand => "destination-aliases-operand",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FusionVerdict {
    Fused { matmul: usize, relu: usize },
    Kept { relu: usize, reason: FusionRefusal },
}
#[derive(Clone, Debug)]
pub struct FusionPlan {
    /// The transformed graph: each fused pair becomes one `MatmulRelu`.
    pub graph: TileGraph,
    /// One verdict per ReLU step of the input graph, in step order.
    pub verdicts: Vec<FusionVerdict>,
    /// Scratch tensors with no remaining reader or writer after fusion.
    pub eliminated: Vec<usize>,
}

/// Reject malformed graphs: bad ids, non-f32, rank/dimension mismatch, writes to inputs,
/// reads of unwritten scratch, tensors with more than one writer (the host reference's
/// single-assignment rule) and in-place steps.
pub fn check_graph(graph: &TileGraph) -> Result<(), Diagnostic> {
    let count = graph.tensors.len();
    let mut written = vec![false; count];
    let mut writers = vec![0usize; count];
    for (index, step) in graph.steps.iter().enumerate() {
        let (reads, write) = (step.reads(), step.write());
        if reads.iter().chain([&write]).any(|&t| t >= count) {
            return Err(graph_error(format!("step {index} names an unknown tensor")));
        }
        for &tensor in reads.iter().chain([&write]) {
            let t = &graph.tensors[tensor];
            if t.element != GpuType::F32 {
                return Err(graph_error(format!(
                    "step {index} requires f32 tensors; `{}` is not",
                    t.name
                )));
            }
        }
        match *step {
            GraphStep::Matmul {
                left,
                right,
                output,
            }
            | GraphStep::MatmulRelu {
                left,
                right,
                output,
            } => {
                let (a, b, c) = (
                    &graph.tensors[left].shape,
                    &graph.tensors[right].shape,
                    &graph.tensors[output].shape,
                );
                let rank = a.len();
                if (rank != 2 && rank != 3) || b.len() != rank || c.len() != rank {
                    return Err(graph_error(format!(
                        "step {index}: matmul tensors need equal rank two or three"
                    )));
                }
                if a[rank - 1] != b[rank - 2]
                    || c[rank - 2] != a[rank - 2]
                    || c[rank - 1] != b[rank - 1]
                    || (rank == 3 && (a[0] != b[0] || a[0] != c[0]))
                {
                    return Err(graph_error(format!(
                        "step {index}: matmul dimensions or batches mismatch (no broadcast)"
                    )));
                }
            }
            GraphStep::Relu { input, output } => {
                if graph.tensors[input].shape != graph.tensors[output].shape {
                    return Err(graph_error(format!("step {index}: relu shape mismatch")));
                }
            }
        }
        if reads.contains(&write) {
            return Err(graph_error(format!(
                "step {index} writes a tensor it reads (in-place is not admitted)"
            )));
        }
        for &tensor in &reads {
            if graph.tensors[tensor].role == TensorRole::Scratch && !written[tensor] {
                return Err(graph_error(format!(
                    "step {index} reads scratch `{}` before it is written",
                    graph.tensors[tensor].name
                )));
            }
        }
        if graph.tensors[write].role == TensorRole::Input {
            return Err(graph_error(format!(
                "step {index} writes the read-only input `{}`",
                graph.tensors[write].name
            )));
        }
        writers[write] += 1;
        // The host reference's single-assignment rule: every written tensor has one writer.
        if writers[write] > 1 {
            return Err(graph_error(format!(
                "tensor `{}` has more than one writer",
                graph.tensors[write].name
            )));
        }
        written[write] = true;
    }
    Ok(())
}

/// Fuse every legal matmul -> ReLU pair into one `MatmulRelu`.
///
/// A pair is legal only if the pre-activation tensor is compiler-private scratch with
/// the matmul as its sole writer and the ReLU as its sole reader (so no observable
/// pre-activation exists), the ReLU destination is neither a matmul operand nor touched
/// by any step between the pair (moving the destination write earlier must not change
/// any read or write), and shapes/elements already agree (checked by [`check_graph`]).
pub fn fuse(graph: &TileGraph) -> Result<FusionPlan, Diagnostic> {
    check_graph(graph)?;
    let mut steps: Vec<Option<GraphStep>> = graph.steps.iter().cloned().map(Some).collect();
    let mut verdicts = Vec::new();
    for (j, step) in graph.steps.iter().enumerate() {
        let GraphStep::Relu { input, output } = *step else {
            continue;
        };
        let producer = (0..j).rev().find(|&i| graph.steps[i].write() == input);
        let verdict = match producer.map(|i| (i, &graph.steps[i])) {
            Some((
                i,
                &GraphStep::Matmul {
                    left,
                    right,
                    output: pre,
                },
            )) => {
                let readers = graph
                    .steps
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.reads().contains(&pre))
                    .count();
                let refusal = if graph.tensors[pre].role != TensorRole::Scratch {
                    Some(FusionRefusal::PreActivationObservable)
                } else if readers != 1 {
                    Some(FusionRefusal::PreActivationConsumed)
                } else if output == left || output == right {
                    Some(FusionRefusal::DestinationAliasesOperand)
                } else if graph.steps[i + 1..j]
                    .iter()
                    .any(|s| s.reads().contains(&output) || s.write() == output)
                {
                    Some(FusionRefusal::DestinationHazard)
                } else {
                    None
                };
                match refusal {
                    Some(reason) => FusionVerdict::Kept { relu: j, reason },
                    None => {
                        steps[i] = Some(GraphStep::MatmulRelu {
                            left,
                            right,
                            output,
                        });
                        steps[j] = None;
                        FusionVerdict::Fused { matmul: i, relu: j }
                    }
                }
            }
            _ => FusionVerdict::Kept {
                relu: j,
                reason: FusionRefusal::NoMatmulProducer,
            },
        };
        verdicts.push(verdict);
    }
    let fused = TileGraph {
        tensors: graph.tensors.clone(),
        steps: steps.into_iter().flatten().collect(),
    };
    let eliminated = (0..fused.tensors.len())
        .filter(|&t| {
            graph.tensors[t].role == TensorRole::Scratch
                && !fused
                    .steps
                    .iter()
                    .any(|s| s.reads().contains(&t) || s.write() == t)
        })
        .collect();
    check_graph(&fused)?;
    Ok(FusionPlan {
        graph: fused,
        verdicts,
        eliminated,
    })
}

/// The checked host reference program for a graph, for differential execution. Scratch
/// and output tensors are initialized `inout` storage; identities are distinct.
pub fn host_program(graph: &TileGraph) -> Result<host::Program, Diagnostic> {
    let tensors = graph
        .tensors
        .iter()
        .enumerate()
        .map(|(index, t)| {
            Ok(host::TensorDesc::contiguous(
                index as u64 + 1,
                t.element,
                if t.role == TensorRole::Input {
                    crate::gpu::Access::Read
                } else {
                    crate::gpu::Access::InOut
                },
                host::Shape::new(&t.shape)?,
                true,
            ))
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    let steps = graph
        .steps
        .iter()
        .map(|step| {
            Ok(host::Step {
                operation: match *step {
                    GraphStep::Matmul {
                        left,
                        right,
                        output,
                    } => Operation::Matmul {
                        left,
                        right,
                        output,
                    },
                    GraphStep::MatmulRelu {
                        left,
                        right,
                        output,
                    } => Operation::MatmulRelu {
                        left,
                        right,
                        output,
                    },
                    GraphStep::Relu { input, output } => Operation::Relu { input, output },
                },
                tile: host::TileShape::new(&[1])?,
                guard: host::Guard::Uniform,
                span: Span::default(),
            })
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    Ok(host::Program { tensors, steps })
}
