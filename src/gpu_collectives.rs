//! Bounded structured GPU semantics and transactional CPU reference algorithms.
//!
//! This module admits host descriptions, not Khan source, authenticated resources,
//! target schedules, device IR, or device execution certificates. Elementwise
//! vector/SAXPY programs continue to use `gpu::verify` and `gpu::evaluate`.
//! Tensor writers have exactly checked injective strided layouts. Floating
//! operations use separate finite f32 steps, never implicit fused multiply-add.
use crate::gpu::{Access, GpuType, Scalar, StorageData};
use crate::source::{Diagnostic, Span};

mod collective;
mod tensor;

pub type TensorId = usize;

/// Runtime extents; zero extents are meaningful. Rank is always one through three.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    extents: [u64; 3],
    rank: u8,
    elements: u64,
}
impl Shape {
    pub fn new(extents: &[u64]) -> Result<Self, Diagnostic> {
        if !(1..=3).contains(&extents.len()) || extents.iter().any(|&x| x > u32::MAX as u64) {
            return Err(error(
                "shape rank/extents outside portable profile",
                Span::default(),
            ));
        }
        let mut count = 1u64;
        for &extent in extents {
            count = count
                .checked_mul(extent)
                .ok_or_else(|| error("shape product overflow", Span::default()))?;
        }
        if count > u32::MAX as u64 {
            return Err(error(
                "shape element count exceeds portable u32 indices",
                Span::default(),
            ));
        }
        let mut storage = [0; 3];
        storage[..extents.len()].copy_from_slice(extents);
        Ok(Self {
            extents: storage,
            rank: extents.len() as u8,
            elements: count,
        })
    }
    pub fn extents(&self) -> &[u64] {
        &self.extents[..self.rank as usize]
    }
    pub fn rank(&self) -> usize {
        self.rank as usize
    }
    pub fn elements(&self) -> u64 {
        self.elements
    }
}

/// Static positive tile dimensions, distinct from possibly empty runtime shapes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileShape(Shape);
impl TileShape {
    pub fn new(extents: &[u64]) -> Result<Self, Diagnostic> {
        let shape = Shape::new(extents)?;
        if shape.extents().contains(&0) {
            return Err(error("tile dimensions must be positive", Span::default()));
        }
        Ok(Self(shape))
    }
    pub fn extents(&self) -> &[u64] {
        self.0.extents()
    }
    pub fn lanes(&self) -> u64 {
        self.0.elements()
    }
}

/// Raw identity is only a caller assertion for conservative alias rejection.
/// It grants no raw-pointer, device-resource, provenance, or Send/Sync authority.
#[derive(Clone, Debug)]
pub struct TensorDesc {
    pub identity: u64,
    pub element: GpuType,
    pub access: Access,
    pub shape: Shape,
    pub strides: Vec<u64>,
    pub offset: u64,
    pub storage_elements: u64,
    pub initialized: bool,
}
impl TensorDesc {
    pub fn contiguous(
        identity: u64,
        element: GpuType,
        access: Access,
        shape: Shape,
        initialized: bool,
    ) -> Self {
        let mut strides = vec![1; shape.rank()];
        for axis in (0..shape.rank().saturating_sub(1)).rev() {
            strides[axis] = strides[axis + 1] * shape.extents()[axis + 1];
        }
        let storage_elements = shape.elements();
        Self {
            identity,
            element,
            access,
            shape,
            strides,
            offset: 0,
            storage_elements,
            initialized,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    Sum,
    Max,
    ModuloAdd,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    Sum,
    ModuloAdd,
}

/// Uniform execution is unconditional fixed-loop execution, not a claimed
/// uniform value. Bounds predicates neutralize data, never barrier participation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guard {
    Uniform,
    Bounds,
    Varying,
}

#[derive(Clone, Debug)]
pub enum Operation {
    Reduce {
        input: TensorId,
        output: TensorId,
        axis: usize,
        kind: Reduction,
    },
    ExclusiveScan {
        input: TensorId,
        output: TensorId,
        axis: usize,
        kind: Scan,
    },
    Transpose {
        input: TensorId,
        output: TensorId,
        permutation: Vec<usize>,
    },
    Histogram {
        input: TensorId,
        output: TensorId,
    },
    ScatterModuloAdd {
        input: TensorId,
        indices: TensorId,
        mask: TensorId,
        output: TensorId,
    },
    Matmul {
        left: TensorId,
        right: TensorId,
        output: TensorId,
    },
    MatmulRelu {
        left: TensorId,
        right: TensorId,
        output: TensorId,
    },
    MaskedSoftmax {
        input: TensorId,
        mask: TensorId,
        output: TensorId,
        axis: usize,
    },
    Relu {
        input: TensorId,
        output: TensorId,
    },
    LayerNorm {
        input: TensorId,
        gamma: TensorId,
        beta: TensorId,
        output: TensorId,
        axis: usize,
        epsilon: f32,
    },
    Attention {
        query: TensorId,
        key: TensorId,
        value: TensorId,
        mask: TensorId,
        output: TensorId,
        scale: f32,
    },
    FiniteDivide {
        left: TensorId,
        right: TensorId,
        output: TensorId,
    },
    FiniteSqrt {
        input: TensorId,
        output: TensorId,
    },
    WorkgroupReduce {
        input: TensorId,
        valid: TensorId,
        output: TensorId,
        output_valid: TensorId,
        width: u32,
        kind: Reduction,
    },
    WorkgroupScan {
        input: TensorId,
        valid: TensorId,
        output: TensorId,
        output_valid: TensorId,
        width: u32,
        kind: Scan,
    },
    SubgroupBallot {
        predicates: TensorId,
        valid: TensorId,
        output: TensorId,
        width: u32,
    },
    SubgroupShuffle {
        input: TensorId,
        indices: TensorId,
        valid: TensorId,
        output: TensorId,
        output_valid: TensorId,
        width: u32,
        fill: Scalar,
    },
}

#[derive(Clone, Debug)]
pub struct Step {
    pub operation: Operation,
    pub tile: TileShape,
    pub guard: Guard,
    pub span: Span,
}
#[derive(Clone, Debug)]
pub struct Program {
    pub tensors: Vec<TensorDesc>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub max_tensors: usize,
    pub max_steps: usize,
    pub max_elements: u64,
    pub max_tile_lanes: u64,
    pub max_work: u64,
    pub max_scratch_bytes: u64,
    pub max_staging_bytes: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tensors: 64,
            max_steps: 256,
            max_elements: 1_048_576,
            max_tile_lanes: 1024,
            max_work: 100_000_000,
            max_scratch_bytes: 32 * 1024 * 1024,
            max_staging_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Bounded logical traversal envelope, not a target schedule. Collective loops
/// enumerate exact caller groups. Tensor subloops follow checked operand shapes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopPlan {
    pub iterations: u64,
    pub tile_lanes: u64,
    pub bounds_neutralized: bool,
    pub collective: bool,
}
#[derive(Debug)]
pub struct CheckedProgram {
    program: Program,
    limits: Limits,
    loops: Vec<LoopPlan>,
    outputs: std::sync::Arc<[TensorId]>,
    work: u64,
    scratch_bytes: u64,
}
impl CheckedProgram {
    pub fn tensors(&self) -> &[TensorDesc] {
        &self.program.tensors
    }
    pub fn steps(&self) -> &[Step] {
        &self.program.steps
    }
    pub fn loops(&self) -> &[LoopPlan] {
        &self.loops
    }
    pub fn charged_work(&self) -> u64 {
        self.work
    }
    pub fn scratch_bytes(&self) -> u64 {
        self.scratch_bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    NonFinite,
    DivideByZero,
    NegativeSqrt,
    EmptyMaximum,
    NonCanonicalMask,
    IndexOutOfBounds,
    AllocationFailure,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub operation: usize,
    pub logical_index: u64,
    pub phase: &'static str,
    pub kind: FaultKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceError {
    pub diagnostic: Diagnostic,
    pub fault: Option<Fault>,
    pub invalidated_outputs: std::sync::Arc<[TensorId]>,
}
impl std::fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.diagnostic.fmt(f)
    }
}
impl std::error::Error for ReferenceError {}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Execution {
    pub initialized_outputs: std::sync::Arc<[TensorId]>,
    pub charged_work: u64,
}

fn error(message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new("E0510", message, span)
}
fn arithmetic() -> Diagnostic {
    error(
        "structured semantic budget arithmetic overflow",
        Span::default(),
    )
}
fn add(a: u64, b: u64) -> Result<u64, Diagnostic> {
    a.checked_add(b).ok_or_else(arithmetic)
}
fn mul(a: u64, b: u64) -> Result<u64, Diagnostic> {
    a.checked_mul(b).ok_or_else(arithmetic)
}

pub(super) struct Context<'a> {
    tensors: &'a [TensorDesc],
    original: &'a [StorageData],
    staged: &'a mut [Option<StorageData>],
    operation: usize,
}
impl Context<'_> {
    fn shape(&self, id: TensorId) -> &[u64] {
        self.tensors[id].shape.extents()
    }
    fn len(&self, id: TensorId) -> u64 {
        self.tensors[id].shape.elements()
    }
    fn address(&self, id: TensorId, logical: u64) -> usize {
        descriptor_address(&self.tensors[id], logical) as usize
    }
    fn get(&self, id: TensorId, logical: u64) -> Scalar {
        let address = self.address(id, logical);
        self.staged[id]
            .as_ref()
            .unwrap_or(&self.original[id])
            .get(address)
    }
    fn set(&mut self, id: TensorId, logical: u64, value: Scalar) {
        let address = self.address(id, logical);
        self.staged[id]
            .as_mut()
            .expect("checked output staging")
            .set(address, value);
    }
    fn f32(&self, id: TensorId, logical: u64, phase: &'static str) -> Result<f32, Fault> {
        let Scalar::F32(value) = self.get(id, logical) else {
            unreachable!("checked f32 input")
        };
        self.finite(value, logical, phase)
    }
    fn u32(&self, id: TensorId, logical: u64) -> u32 {
        let Scalar::U32(value) = self.get(id, logical) else {
            unreachable!("checked u32 input")
        };
        value
    }
    fn mask(&self, id: TensorId, logical: u64) -> Result<bool, Fault> {
        match self.u32(id, logical) {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(self.fault(logical, "mask", FaultKind::NonCanonicalMask)),
        }
    }
    fn finite(&self, value: f32, logical: u64, phase: &'static str) -> Result<f32, Fault> {
        if value.is_finite() {
            Ok(value)
        } else {
            Err(self.fault(logical, phase, FaultKind::NonFinite))
        }
    }
    fn fault(&self, logical_index: u64, phase: &'static str, kind: FaultKind) -> Fault {
        Fault {
            operation: self.operation,
            logical_index,
            phase,
            kind,
        }
    }
}

struct Io {
    reads: [TensorId; 5],
    read_count: usize,
    writes: [TensorId; 2],
    write_count: usize,
}
fn io(op: &Operation) -> Io {
    use Operation::*;
    let (reads, read_count, writes, write_count) = match op {
        Reduce { input, output, .. }
        | ExclusiveScan { input, output, .. }
        | Transpose { input, output, .. }
        | Relu { input, output }
        | FiniteSqrt { input, output }
        | Histogram { input, output } => ([*input, 0, 0, 0, 0], 1, [*output, 0], 1),
        MaskedSoftmax {
            input,
            mask,
            output,
            ..
        } => ([*input, *mask, 0, 0, 0], 2, [*output, 0], 1),
        ScatterModuloAdd {
            input,
            indices,
            mask,
            output,
        } => ([*input, *indices, *mask, 0, 0], 3, [*output, 0], 1),
        Matmul {
            left,
            right,
            output,
        }
        | MatmulRelu {
            left,
            right,
            output,
        }
        | FiniteDivide {
            left,
            right,
            output,
        } => ([*left, *right, 0, 0, 0], 2, [*output, 0], 1),
        LayerNorm {
            input,
            gamma,
            beta,
            output,
            ..
        } => ([*input, *gamma, *beta, 0, 0], 3, [*output, 0], 1),
        Attention {
            query,
            key,
            value,
            mask,
            output,
            ..
        } => ([*query, *key, *value, *mask, 0], 4, [*output, 0], 1),
        WorkgroupReduce {
            input,
            valid,
            output,
            output_valid,
            ..
        }
        | WorkgroupScan {
            input,
            valid,
            output,
            output_valid,
            ..
        } => ([*input, *valid, 0, 0, 0], 2, [*output, *output_valid], 2),
        SubgroupBallot {
            predicates,
            valid,
            output,
            ..
        } => ([*predicates, *valid, 0, 0, 0], 2, [*output, 0], 1),
        SubgroupShuffle {
            input,
            indices,
            valid,
            output,
            output_valid,
            ..
        } => (
            [*input, *indices, *valid, 0, 0],
            3,
            [*output, *output_valid],
            2,
        ),
    };
    Io {
        reads,
        read_count,
        writes,
        write_count,
    }
}

fn scoped(op: &Operation) -> bool {
    matches!(
        op,
        Operation::WorkgroupReduce { .. }
            | Operation::WorkgroupScan { .. }
            | Operation::SubgroupBallot { .. }
            | Operation::SubgroupShuffle { .. }
    )
}
fn descriptor_address(d: &TensorDesc, mut logical: u64) -> u64 {
    let mut address = d.offset;
    for axis in (0..d.shape.rank()).rev() {
        let extent = d.shape.extents()[axis];
        address += (logical % extent) * d.strides[axis];
        logical /= extent;
    }
    address
}

fn exact_injective(d: &TensorDesc) -> Result<bool, Diagnostic> {
    let n = d.shape.elements() as usize;
    if n < 2 {
        return Ok(true);
    }
    let mut addresses = Vec::new();
    let mut scratch = Vec::new();
    addresses
        .try_reserve_exact(n)
        .map_err(|_| error("cannot reserve injectivity addresses", Span::default()))?;
    scratch
        .try_reserve_exact(n)
        .map_err(|_| error("cannot reserve injectivity radix scratch", Span::default()))?;
    for logical in 0..n {
        addresses.push(descriptor_address(d, logical as u64) as u32);
    }
    scratch.resize(n, 0u32);
    // Four fixed radix passes. Work has no comparison-sort implementation
    // factor, and both arrays are reserved before the first address traversal.
    for shift in [0, 8, 16, 24] {
        let mut offsets = [0usize; 256];
        for &address in &addresses {
            offsets[((address >> shift) & 255) as usize] += 1;
        }
        let mut total = 0;
        for count in &mut offsets {
            let next = total + *count;
            *count = total;
            total = next;
        }
        for &address in &addresses {
            let bucket = ((address >> shift) & 255) as usize;
            scratch[offsets[bucket]] = address;
            offsets[bucket] += 1;
        }
        std::mem::swap(&mut addresses, &mut scratch);
    }
    Ok(!addresses.windows(2).any(|pair| pair[0] == pair[1]))
}

fn require(condition: bool, message: &'static str, span: Span) -> Result<(), Diagnostic> {
    if condition {
        Ok(())
    } else {
        Err(error(message, span))
    }
}

fn validate_operation(
    op: &Operation,
    tensors: &[TensorDesc],
    span: Span,
) -> Result<(), Diagnostic> {
    use Operation::*;
    let shape = |id: TensorId| tensors[id].shape.extents();
    let ty = |id: TensorId| tensors[id].element;
    let same = |a, b| require(shape(a) == shape(b), "operation shape mismatch", span);
    let typed = |id, expected| require(ty(id) == expected, "operation element type mismatch", span);
    let axis_valid = |id: TensorId, axis: usize| {
        require(
            axis < tensors[id].shape.rank(),
            "axis outside tensor rank",
            span,
        )
    };
    let reduction_type = |input, output, kind| {
        require(
            if kind == Reduction::ModuloAdd {
                matches!(ty(input), GpuType::I32 | GpuType::U32)
            } else {
                ty(input) == GpuType::F32
            },
            "reduction scalar domain mismatch",
            span,
        )?;
        typed(output, ty(input))
    };
    let scan_type = |input, output, kind| {
        require(
            if kind == Scan::ModuloAdd {
                matches!(ty(input), GpuType::I32 | GpuType::U32)
            } else {
                ty(input) == GpuType::F32
            },
            "scan scalar domain mismatch",
            span,
        )?;
        typed(output, ty(input))
    };
    match op {
        Reduce {
            input,
            output,
            axis,
            kind,
        } => {
            axis_valid(*input, *axis)?;
            reduction_type(*input, *output, *kind)?;
            let src = shape(*input);
            let dst = shape(*output);
            if src.len() == 1 {
                require(dst == [1], "rank-one reduction output must be [1]", span)?;
            } else {
                require(
                    dst.len() + 1 == src.len(),
                    "reduction must remove its axis",
                    span,
                )?;
                let mut destination_axis = 0;
                for (source_axis, &extent) in src.iter().enumerate() {
                    if source_axis != *axis {
                        require(
                            dst[destination_axis] == extent,
                            "reduction output extent mismatch",
                            span,
                        )?;
                        destination_axis += 1;
                    }
                }
            }
        }
        ExclusiveScan {
            input,
            output,
            axis,
            kind,
        } => {
            axis_valid(*input, *axis)?;
            same(*input, *output)?;
            scan_type(*input, *output, *kind)?;
        }
        Transpose {
            input,
            output,
            permutation,
        } => {
            require(
                permutation.len() == shape(*input).len()
                    && shape(*output).len() == permutation.len(),
                "transpose rank mismatch",
                span,
            )?;
            require(
                shape(*input).len() == 2 && permutation.as_slice() == [1, 0],
                "transpose requires rank-two axis swap",
                span,
            )?;
            let mut seen = [false; 3];
            for (axis, &source) in permutation.iter().enumerate() {
                require(
                    source < permutation.len(),
                    "transpose permutation out of range",
                    span,
                )?;
                require(!seen[source], "transpose permutation repeats an axis", span)?;
                seen[source] = true;
                require(
                    shape(*output)[axis] == shape(*input)[source],
                    "transpose output extent mismatch",
                    span,
                )?;
            }
            typed(*output, ty(*input))?;
        }
        Histogram { input, output } => {
            typed(*input, GpuType::U32)?;
            typed(*output, GpuType::U32)?;
            require(
                shape(*input).len() == 1 && shape(*output).len() == 1,
                "histogram tensors must have rank one",
                span,
            )?;
        }
        ScatterModuloAdd {
            input,
            indices,
            mask,
            output,
        } => {
            for id in [*input, *indices, *mask, *output] {
                typed(id, GpuType::U32)?;
            }
            same(*input, *indices)?;
            same(*input, *mask)?;
            require(
                shape(*input).len() == 1 && shape(*output).len() == 1,
                "scatter tensors must have rank one",
                span,
            )?;
        }
        Matmul {
            left,
            right,
            output,
        }
        | MatmulRelu {
            left,
            right,
            output,
        } => {
            let rank = shape(*left).len();
            require(
                rank == 2 || rank == 3,
                "matmul tensors must have rank two or three",
                span,
            )?;
            for id in [*left, *right, *output] {
                typed(id, GpuType::F32)?;
                require(shape(id).len() == rank, "matmul rank mismatch", span)?;
            }
            let a = shape(*left);
            let b = shape(*right);
            let c = shape(*output);
            require(
                a[rank - 1] == b[rank - 2]
                    && c[rank - 2] == a[rank - 2]
                    && c[rank - 1] == b[rank - 1],
                "matmul dimension mismatch",
                span,
            )?;
            if rank == 3 {
                require(
                    a[0] == b[0] && b[0] == c[0],
                    "matmul requires identical batches without broadcast",
                    span,
                )?;
            }
        }
        MaskedSoftmax {
            input,
            mask,
            output,
            axis,
        } => {
            axis_valid(*input, *axis)?;
            same(*input, *mask)?;
            same(*input, *output)?;
            typed(*input, GpuType::F32)?;
            typed(*output, GpuType::F32)?;
            typed(*mask, GpuType::U32)?;
        }
        Relu { input, output } | FiniteSqrt { input, output } => {
            same(*input, *output)?;
            typed(*input, GpuType::F32)?;
            typed(*output, GpuType::F32)?;
        }
        FiniteDivide {
            left,
            right,
            output,
        } => {
            same(*left, *right)?;
            same(*left, *output)?;
            for id in [*left, *right, *output] {
                typed(id, GpuType::F32)?;
            }
        }
        LayerNorm {
            input,
            gamma,
            beta,
            output,
            axis,
            epsilon,
        } => {
            axis_valid(*input, *axis)?;
            same(*input, *output)?;
            require(
                (shape(*input).len() == 2 || shape(*input).len() == 3)
                    && *axis + 1 == shape(*input).len(),
                "layernorm requires rank-two/three last axis",
                span,
            )?;
            for id in [*input, *gamma, *beta, *output] {
                typed(id, GpuType::F32)?;
            }
            require(
                shape(*gamma) == [shape(*input)[*axis]] && shape(*beta) == shape(*gamma),
                "layernorm affine shape mismatch",
                span,
            )?;
            require(
                epsilon.is_finite() && *epsilon > 0.0,
                "layernorm epsilon must be positive finite f32",
                span,
            )?;
        }
        Attention {
            query,
            key,
            value,
            mask,
            output,
            scale,
        } => {
            for id in [*query, *key, *value, *output] {
                typed(id, GpuType::F32)?;
                require(
                    shape(id).len() == 3,
                    "attention tensors must have rank three",
                    span,
                )?;
            }
            typed(*mask, GpuType::U32)?;
            let q = shape(*query);
            let k = shape(*key);
            let v = shape(*value);
            require(
                q[0] == k[0]
                    && k[0] == v[0]
                    && q[2] == k[2]
                    && k[1] == v[1]
                    && shape(*mask) == [q[0], q[1], k[1]]
                    && shape(*output) == [q[0], q[1], v[2]],
                "attention dimension mismatch",
                span,
            )?;
            require(
                scale.is_finite(),
                "attention scale must be finite f32",
                span,
            )?;
        }
        WorkgroupReduce {
            input,
            valid,
            output,
            output_valid,
            width,
            kind,
        } => {
            reduction_type(*input, *output, *kind)?;
            typed(*valid, GpuType::U32)?;
            typed(*output_valid, GpuType::U32)?;
            same(*input, *valid)?;
            same(*output, *output_valid)?;
            require(
                shape(*input).len() == 1 && shape(*output).len() == 1,
                "workgroup tensors must have rank one",
                span,
            )?;
            require(
                *width > 0 && *width <= 1024,
                "workgroup width must be in 1..=1024",
                span,
            )?;
            same(*input, *output)?;
        }
        WorkgroupScan {
            input,
            valid,
            output,
            output_valid,
            width,
            kind,
        } => {
            scan_type(*input, *output, *kind)?;
            typed(*valid, GpuType::U32)?;
            typed(*output_valid, GpuType::U32)?;
            same(*input, *valid)?;
            same(*input, *output)?;
            same(*input, *output_valid)?;
            require(
                shape(*input).len() == 1,
                "workgroup tensors must have rank one",
                span,
            )?;
            require(
                *width > 0 && *width <= 1024,
                "workgroup width must be in 1..=1024",
                span,
            )?;
        }
        SubgroupBallot {
            predicates,
            valid,
            output,
            width,
        } => {
            typed(*predicates, GpuType::U32)?;
            typed(*valid, GpuType::U32)?;
            typed(*output, GpuType::U32)?;
            same(*predicates, *valid)?;
            require(
                shape(*predicates).len() == 1,
                "subgroup callers must have rank one",
                span,
            )?;
            require(
                *width > 0 && *width <= 1024,
                "subgroup width must be in 1..=1024",
                span,
            )?;
            require(
                shape(*output)
                    == [
                        tensors[*predicates].shape.elements(),
                        u64::from(width.div_ceil(32)),
                    ],
                "ballot output must have one complete multiword mask per caller",
                span,
            )?;
            require(
                tensors[*predicates]
                    .shape
                    .elements()
                    .is_multiple_of(u64::from(*width)),
                "subgroup requires full launched mask",
                span,
            )?;
        }
        SubgroupShuffle {
            input,
            indices,
            valid,
            output,
            output_valid,
            width,
            fill,
        } => {
            typed(*indices, GpuType::U32)?;
            typed(*valid, GpuType::U32)?;
            typed(*output_valid, GpuType::U32)?;
            typed(*output, ty(*input))?;
            require(
                fill.ty() == ty(*input) && fill.finite(),
                "shuffle fill must match scalar type and finite domain",
                span,
            )?;
            for id in [*indices, *valid, *output, *output_valid] {
                same(*input, id)?;
            }
            require(
                shape(*input).len() == 1,
                "subgroup tensors must have rank one",
                span,
            )?;
            require(
                *width > 0 && *width <= 1024,
                "subgroup width must be in 1..=1024",
                span,
            )?;
            require(
                tensors[*input]
                    .shape
                    .elements()
                    .is_multiple_of(u64::from(*width)),
                "subgroup requires full launched mask",
                span,
            )?;
        }
    }
    Ok(())
}

fn padded_rows(shape: &[u64], axis: usize) -> Result<u64, Diagnostic> {
    let mut rows = 1;
    for (index, &extent) in shape.iter().enumerate() {
        if index != axis {
            rows = mul(rows, extent)?;
        }
    }
    mul(mul(rows, shape[axis].div_ceil(64))?, 64)
}

fn row_scratch(length: u64) -> Result<u64, Diagnostic> {
    // Includes iterative level metadata, row values, ping-pong partials,
    // scan levels, and fixed W64 scalar/validity arrays.
    add(mul(length, 32)?, 4096)
}
fn operation_cost(op: &Operation, tensors: &[TensorDesc]) -> Result<(u64, u64, u64), Diagnostic> {
    let n = |id: TensorId| tensors[id].shape.elements();
    let shape = |id: TensorId| tensors[id].shape.extents();
    let ids = io(op);
    let mut linear = 1;
    let mut domain = 0;
    for &id in ids.reads[..ids.read_count]
        .iter()
        .chain(&ids.writes[..ids.write_count])
    {
        linear = add(linear, n(id))?;
        domain = domain.max(n(id));
    }
    let (extra, scratch) = match op {
        Operation::Matmul { left, output, .. } | Operation::MatmulRelu { left, output, .. } => (
            mul(
                n(*output),
                *shape(*left).last().expect("checked matrix rank"),
            )?,
            0,
        ),
        Operation::Attention {
            query, key, value, ..
        } => {
            let scores = mul(mul(shape(*query)[0], shape(*query)[1])?, shape(*key)[1])?;
            let dots = mul(scores, add(shape(*query)[2], shape(*value)[2])?)?;
            let tree = mul(
                mul(shape(*query)[0], shape(*query)[1])?,
                mul(shape(*key)[1].div_ceil(64), 64)?,
            )?;
            (
                add(add(dots, mul(scores, 10)?)?, mul(tree, 8)?)?,
                add(mul(scores, 4)?, row_scratch(shape(*key)[1])?)?,
            )
        }
        Operation::Reduce { input, axis, .. }
        | Operation::ExclusiveScan { input, axis, .. }
        | Operation::MaskedSoftmax { input, axis, .. }
        | Operation::LayerNorm { input, axis, .. } => (
            mul(padded_rows(shape(*input), *axis)?, 16)?,
            row_scratch(shape(*input)[*axis])?,
        ),
        Operation::WorkgroupReduce { input, width, .. }
        | Operation::WorkgroupScan { input, width, .. } => {
            let p = u64::from(width.next_power_of_two());
            let padded = mul(n(*input).div_ceil(u64::from(*width)), p)?;
            (add(padded, p)?, mul(p, 32)?)
        }
        Operation::SubgroupShuffle { width, .. } => (linear, mul(u64::from(*width), 32)?),
        Operation::SubgroupBallot { .. } => (linear, 32 * std::mem::size_of::<u32>() as u64),
        Operation::ScatterModuloAdd { input, output, .. } => (mul(n(*input), n(*output))?, 0),
        _ => (0, 0),
    };
    // Includes descriptor address conversion, all scans/fills, all finite tests,
    // arithmetic, scratch initialization, and fixed bounded control overhead.
    Ok((mul(add(linear, extra)?, 128)?, scratch, domain))
}

/// Check bounded host semantics. This never calls the source parser or a target emitter.
pub fn verify(program: Program, limits: &Limits) -> Result<CheckedProgram, Diagnostic> {
    require(
        program.tensors.len() <= limits.max_tensors && program.steps.len() <= limits.max_steps,
        "structured program descriptor/step budget exhausted",
        Span::default(),
    )?;
    let tensor_count = program.tensors.len() as u64;
    let step_count = program.steps.len() as u64;
    let mut work = add(
        mul(add(tensor_count, step_count)?, 128)?,
        mul(mul(tensor_count, tensor_count)?, 8)?,
    )?;
    let state_bytes = add(
        mul(tensor_count, 2)?,
        mul(
            step_count,
            (std::mem::size_of::<LoopPlan>() + 2 * std::mem::size_of::<TensorId>()) as u64,
        )?,
    )?;
    let mut scratch_bytes = state_bytes;
    let mut staging_bytes = add(
        mul(
            tensor_count,
            std::mem::size_of::<Option<StorageData>>() as u64,
        )?,
        mul(step_count, 4 * std::mem::size_of::<TensorId>() as u64)?,
    )?;
    require(
        work <= limits.max_work
            && scratch_bytes <= limits.max_scratch_bytes
            && staging_bytes <= limits.max_staging_bytes,
        "structured metadata work/scratch/staging budget exhausted",
        Span::default(),
    )?;
    for step in &program.steps {
        require(
            step.span.start <= step.span.end,
            "malformed semantic step span",
            Span::default(),
        )?;
        require(
            step.guard != Guard::Varying,
            "varying structured control is not admitted",
            step.span,
        )?;
        require(
            step.tile.lanes() <= limits.max_tile_lanes,
            "tile lane budget exhausted",
            step.span,
        )?;
    }
    // Precharge exact writable-address sorting before allocation or traversal.
    for d in &program.tensors {
        require(
            d.initialized,
            "all bound tensor storage, including outputs, must be initialized",
            Span::default(),
        )?;
        require(
            matches!(d.element, GpuType::F32 | GpuType::I32 | GpuType::U32),
            "unsupported structured storage type",
            Span::default(),
        )?;
        require(
            d.strides.len() == d.shape.rank(),
            "descriptor stride rank mismatch",
            Span::default(),
        )?;
        require(
            d.shape.elements() <= limits.max_elements
                && d.storage_elements <= u32::MAX as u64
                && d.storage_elements <= usize::MAX as u64,
            "descriptor element budget exhausted",
            Span::default(),
        )?;
        require(
            d.offset <= d.storage_elements,
            "descriptor offset exceeds storage",
            Span::default(),
        )?;
        let mut highest = d.offset;
        for (&extent, &stride) in d.shape.extents().iter().zip(&d.strides) {
            require(
                stride <= u32::MAX as u64,
                "descriptor stride exceeds portable indices",
                Span::default(),
            )?;
            if d.shape.elements() > 0 {
                highest = add(highest, mul(extent - 1, stride)?)?;
            }
        }
        if d.shape.elements() > 0 {
            require(
                highest < d.storage_elements && highest <= u32::MAX as u64,
                "descriptor address exceeds storage",
                Span::default(),
            )?;
        }
        if d.access == Access::InOut {
            staging_bytes = add(staging_bytes, mul(d.storage_elements, 4)?)?;
        }
        work = add(work, mul(d.storage_elements, 4)?)?;
        if d.access == Access::InOut {
            let n = d.shape.elements();
            // Rank <=3 address conversion, four count/scatter radix passes,
            // scratch initialization, duplicate scan, and 256-counter prefixes.
            work = add(work, add(mul(n, 128)?, if n > 1 { 8192 } else { 0 })?)?;
            scratch_bytes = scratch_bytes.max(add(
                state_bytes,
                add(
                    mul(n, 8)?,
                    if n > 1 {
                        256 * std::mem::size_of::<usize>() as u64
                    } else {
                        0
                    },
                )?,
            )?);
        }
    }
    require(
        staging_bytes <= limits.max_staging_bytes,
        "structured staging byte budget exhausted",
        Span::default(),
    )?;
    require(
        work <= limits.max_work && scratch_bytes <= limits.max_scratch_bytes,
        "structured validation work/scratch budget exhausted",
        Span::default(),
    )?;
    for (index, d) in program.tensors.iter().enumerate() {
        for other in &program.tensors[..index] {
            require(
                d.identity != other.identity
                    || (d.access == Access::Read && other.access == Access::Read),
                "writable tensor identities alias",
                Span::default(),
            )?;
        }
    }
    // SSA-like tensor definitions: every output has one writer; reads require
    // a real initialized host buffer or a previous total writer.
    let mut initialized = Vec::new();
    let mut written = Vec::new();
    let mut loops = Vec::new();
    let mut output_ids = Vec::new();
    output_ids
        .try_reserve_exact(program.steps.len().checked_mul(2).ok_or_else(arithmetic)?)
        .map_err(|_| error("cannot reserve output identities", Span::default()))?;
    initialized
        .try_reserve_exact(program.tensors.len())
        .map_err(|_| error("cannot reserve initialization state", Span::default()))?;
    written
        .try_reserve_exact(program.tensors.len())
        .map_err(|_| error("cannot reserve writer state", Span::default()))?;
    loops
        .try_reserve_exact(program.steps.len())
        .map_err(|_| error("cannot reserve loop plans", Span::default()))?;
    initialized.extend(program.tensors.iter().map(|d| d.initialized));
    written.resize(program.tensors.len(), false);
    for step in &program.steps {
        let ids = io(&step.operation);
        for &id in ids.reads[..ids.read_count]
            .iter()
            .chain(&ids.writes[..ids.write_count])
        {
            require(
                id < program.tensors.len(),
                "tensor operand outside descriptor table",
                step.span,
            )?;
        }
        for &id in &ids.reads[..ids.read_count] {
            require(
                initialized[id],
                "read before tensor initialization",
                step.span,
            )?;
        }
        for (position, &id) in ids.writes[..ids.write_count].iter().enumerate() {
            require(
                program.tensors[id].access == Access::InOut,
                "write through read-only tensor",
                step.span,
            )?;
            require(
                !written[id]
                    && !ids.reads[..ids.read_count].contains(&id)
                    && !ids.writes[..position].contains(&id),
                "tensor writer violates single-assignment/no-in-place rule",
                step.span,
            )?;
        }
        validate_operation(&step.operation, &program.tensors, step.span)?;
        let (step_work, step_scratch, domain) = operation_cost(&step.operation, &program.tensors)?;
        work = add(work, step_work)?;
        scratch_bytes = scratch_bytes.max(add(step_scratch, state_bytes)?);
        require(
            work <= limits.max_work && scratch_bytes <= limits.max_scratch_bytes,
            "structured reference work/scratch budget exhausted",
            step.span,
        )?;
        let width = match step.operation {
            Operation::WorkgroupReduce { width, .. }
            | Operation::WorkgroupScan { width, .. }
            | Operation::SubgroupBallot { width, .. }
            | Operation::SubgroupShuffle { width, .. } => Some(width),
            _ => None,
        };
        if let Some(width) = width {
            require(
                step.tile.lanes() == u64::from(width),
                "collective tile must match caller width",
                step.span,
            )?;
        }
        let domain = match step.operation {
            Operation::WorkgroupReduce { input, .. } => program.tensors[input].shape.elements(),
            Operation::SubgroupBallot { predicates, .. } => {
                program.tensors[predicates].shape.elements()
            }
            _ => domain,
        };
        require(
            step.guard == Guard::Bounds || domain % step.tile.lanes() == 0,
            "uniform loop needs bounds guard for tail callers",
            step.span,
        )?;
        loops.push(LoopPlan {
            iterations: domain.div_ceil(step.tile.lanes()),
            tile_lanes: step.tile.lanes(),
            bounds_neutralized: step.guard == Guard::Bounds,
            collective: scoped(&step.operation),
        });
        for &id in &ids.writes[..ids.write_count] {
            initialized[id] = true;
            written[id] = true;
            output_ids.push(id);
        }
    }
    // Admit every operation, loop and total budget before any element-scale
    // injectivity allocation or traversal.
    for d in &program.tensors {
        if d.access == Access::InOut {
            require(
                exact_injective(d)?,
                "writer descriptor is not injective",
                Span::default(),
            )?;
        }
    }
    Ok(CheckedProgram {
        program,
        limits: limits.clone(),
        loops,
        outputs: output_ids.into(),
        work,
        scratch_bytes,
    })
}

fn reserve_copy<T: Copy>(values: &[T]) -> Result<Vec<T>, Diagnostic> {
    let mut result = Vec::new();
    result.try_reserve_exact(values.len()).map_err(|_| {
        error(
            "cannot reserve transactional reference staging",
            Span::default(),
        )
    })?;
    result.extend_from_slice(values);
    Ok(result)
}

/// Execute a CPU oracle, committing every total output only on success.
/// Any failure leaves every caller buffer unchanged; all program outputs are
/// explicitly invalidated. Masks/index validation remains live for empty outputs.
pub fn evaluate(
    program: &CheckedProgram,
    buffers: &mut [StorageData],
) -> Result<Execution, ReferenceError> {
    let invalidated_outputs = program.outputs.clone();
    let admission = |diagnostic| ReferenceError {
        diagnostic,
        fault: None,
        invalidated_outputs: invalidated_outputs.clone(),
    };
    if buffers.len() != program.program.tensors.len() {
        return Err(admission(error(
            "reference binding count mismatch",
            Span::default(),
        )));
    }
    // Sealed precharge includes the complete storage copies/scans, not merely
    // logical shape elements. Exact physical lengths prevent hidden copy work.
    for (buffer, descriptor) in buffers.iter().zip(&program.program.tensors) {
        if buffer.ty() != descriptor.element || buffer.len() as u64 != descriptor.storage_elements {
            return Err(admission(error(
                "reference binding storage type/length mismatch",
                Span::default(),
            )));
        }
    }
    if program.work > program.limits.max_work
        || program.scratch_bytes > program.limits.max_scratch_bytes
    {
        return Err(admission(error(
            "sealed reference budget exceeded",
            Span::default(),
        )));
    }
    let mut staged = Vec::new();
    staged
        .try_reserve_exact(buffers.len())
        .map_err(|_| admission(error("cannot reserve staging table", Span::default())))?;
    staged.resize_with(buffers.len(), || None);
    for &id in invalidated_outputs.iter() {
        staged[id] = Some(match &buffers[id] {
            StorageData::F32(values) => StorageData::F32(reserve_copy(values).map_err(&admission)?),
            StorageData::I32(values) => StorageData::I32(reserve_copy(values).map_err(&admission)?),
            StorageData::U32(values) => StorageData::U32(reserve_copy(values).map_err(&admission)?),
        });
    }
    for (operation, step) in program.program.steps.iter().enumerate() {
        let mut context = Context {
            tensors: &program.program.tensors,
            original: buffers,
            staged: &mut staged,
            operation,
        };
        let result = if scoped(&step.operation) {
            collective::execute(&mut context, &step.operation)
        } else {
            tensor::execute(&mut context, &step.operation)
        };
        if let Err(fault) = result {
            return Err(ReferenceError {
                diagnostic: Diagnostic::new(
                    "E0511",
                    format!(
                        "structured reference {:?} at operation {} index {} phase {}",
                        fault.kind, fault.operation, fault.logical_index, fault.phase
                    ),
                    step.span,
                ),
                fault: Some(fault),
                invalidated_outputs,
            });
        }
    }
    for &id in invalidated_outputs.iter() {
        buffers[id] = staged[id].take().expect("checked total output");
    }
    Ok(Execution {
        initialized_outputs: invalidated_outputs,
        charged_work: program.work,
    })
}
