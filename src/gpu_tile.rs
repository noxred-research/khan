//! Minimal checked tile IR for the Proposed tensor-profile matmul (P006-T01).
//!
//! The IR is exactly the lowered form of `gpu.tensor.matmul` / `gpu.tensor.matmul.relu` over
//! the tile vocabulary already in `docs/spec/gpu.md`: `gpu.tile.mask`, `gpu.tile.load` (explicit
//! fill), `gpu.tile.transpose` and `gpu.tile.store`, plus the compiler-internal ordered
//! multiply-accumulate and ReLU epilogue that the spec assigns to the matmul algorithm. No new
//! source words exist. A [`TileProgram`] is untrusted; [`verify`] checks layout propagation
//! (tile axis labels through transpose), masking (every load and store uses the mask of its own
//! tensor and origin, fills are +0.0) and the epilogue rule (ReLU only after the complete
//! accumulation, no observable pre-activation), then mints an immutable [`CheckedTile`] with
//! its shared-memory plan. [`evaluate`] is the CPU reference with the device's exact order.
use crate::gpu::{Access, GpuType, Parameter, ParameterKind};
use crate::gpu_collective_source::{Limits, clamp_limits};
use crate::gpu_collectives::{self as host, Operation};
use crate::gpu_tile_plan::{self as plan, LANES, MatmulPlan, MatmulShape, TILE, tile_mask};
use crate::lexer::TokenKind;
use crate::parser::valid_identifier;
use crate::source::{Diagnostic, Span};

pub const MAX_SHARED_BYTES: u32 = 48 * 1024;

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0516", message, Span::default())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    M,
    N,
    K,
}
impl Axis {
    /// The only legal tile-origin coordinate along this axis.
    pub fn coord(self) -> Coord {
        match self {
            Axis::M => Coord::BlockRow,
            Axis::N => Coord::BlockCol,
            Axis::K => Coord::KBlock,
        }
    }
    fn extent(self, shape: &MatmulShape) -> u32 {
        match self {
            Axis::M => shape.m,
            Axis::N => shape.n,
            Axis::K => shape.k,
        }
    }
}
/// A tile origin along one axis: the workgroup's row/column block or the current K block,
/// each times the tile size. Origins are never arbitrary runtime values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coord {
    BlockRow,
    BlockCol,
    KBlock,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Input,
    Output,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TensorDecl {
    pub name: String,
    /// Logical axis labels of storage dimensions 0 and 1 (batch, when present, is outermost).
    pub axes: [Axis; 2],
    pub role: Role,
}
pub type ValueId = usize;
#[derive(Clone, Debug, PartialEq)]
pub enum Instr {
    /// `gpu.tile.mask`: element `(i, j)` is true when `origin + (i, j)` lies in the tensor.
    Mask { tensor: usize, origin: [Coord; 2] },
    /// `gpu.tile.load`: 8x8 tile, per-element guard, explicit scalar fill for masked-off elements.
    Load {
        tensor: usize,
        origin: [Coord; 2],
        mask: ValueId,
        fill: f32,
    },
    /// `gpu.tile.transpose`: swaps axes together with shape, validity and element identities.
    Transpose { tile: ValueId },
    /// Compiler-internal ordered multiply-accumulate of one K block (separate multiply and
    /// add, no FMA, ascending `k`); the accumulator is implicit.
    Mma { a: ValueId, b: ValueId },
    /// ReLU epilogue on the complete accumulator.
    Relu,
    /// `gpu.tile.store` of the accumulator.
    Store {
        tensor: usize,
        origin: [Coord; 2],
        mask: ValueId,
    },
}
#[derive(Clone, Debug)]
pub struct TileProgram {
    pub shape: MatmulShape,
    pub tensors: Vec<TensorDecl>,
    /// Executed once per K block. Value ids number the results of `k_loop` then `epilogue`.
    pub k_loop: Vec<Instr>,
    pub epilogue: Vec<Instr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ValueKind {
    Mask {
        tensor: usize,
        origin: [Coord; 2],
    },
    Tile {
        axes: [Axis; 2],
        /// The load that owns the shared tile this view reads.
        load: ValueId,
        tensor: usize,
        transposed: bool,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedTile {
    pub load: ValueId,
    pub tensor: usize,
    pub offset_bytes: u32,
    pub bytes: u32,
}
/// Shared-memory plan: one initialized 64-word tile per load, written by every lane (masked-off
/// lanes write the fill) before the barrier that precedes the multiply-accumulate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedPlan {
    pub tiles: Vec<SharedTile>,
    pub total_bytes: u32,
    pub barriers_per_k_block: u32,
}

#[derive(Clone, Debug)]
pub struct CheckedTile {
    program: TileProgram,
    values: Vec<ValueKind>,
    plan: Option<MatmulPlan>,
    shared: SharedPlan,
    identity: String,
    structure: String,
}
impl CheckedTile {
    pub fn program(&self) -> &TileProgram {
        &self.program
    }
    pub fn values(&self) -> &[ValueKind] {
        &self.values
    }
    /// `None` is the empty output: no dispatch.
    pub fn plan(&self) -> Option<&MatmulPlan> {
        self.plan.as_ref()
    }
    pub fn shared_plan(&self) -> &SharedPlan {
        &self.shared
    }
    /// SHA-256 of the exact verified program, including its shape.
    pub fn identity(&self) -> &str {
        &self.identity
    }
    /// SHA-256 of the instruction structure alone (tensors, K loop, epilogue). The generated
    /// kernel takes its extents as launch scalars, so every shape of one structure shares it;
    /// native artifacts are bound to this digest, not to a shape.
    pub fn structure_identity(&self) -> &str {
        &self.structure
    }
    pub fn has_relu(&self) -> bool {
        self.program.epilogue.contains(&Instr::Relu)
    }
}

/// Verify an untrusted program. See the module docs for the rules; every failure is E0516.
pub fn verify(program: TileProgram) -> Result<CheckedTile, Diagnostic> {
    let planned = plan::plan_matmul(program.shape)?;
    if program.tensors.len() != 3 {
        return Err(error(
            "tile matmul needs exactly two inputs and one output tensor",
        ));
    }
    let mut names = std::collections::BTreeSet::new();
    for (index, tensor) in program.tensors.iter().enumerate() {
        if !valid_identifier(&tensor.name) || tensor.name.len() > 64 || !names.insert(&tensor.name)
        {
            return Err(error("invalid or duplicate tile tensor name"));
        }
        let ok = match tensor.role {
            Role::Input => matches!(
                tensor.axes,
                [Axis::M, Axis::K] | [Axis::K, Axis::N] | [Axis::N, Axis::K]
            ),
            Role::Output => tensor.axes == [Axis::M, Axis::N],
        };
        if !ok || (tensor.role == Role::Output) != (index == 2) {
            return Err(error(
                "tensors must be input, input, output (M,N) with matmul-compatible axes",
            ));
        }
    }
    let [a, b, _] = [
        &program.tensors[0],
        &program.tensors[1],
        &program.tensors[2],
    ];
    let operand_axes = [a.axes, b.axes];
    let lhs_ok = operand_axes.contains(&[Axis::M, Axis::K]);
    let rhs_ok =
        operand_axes.contains(&[Axis::K, Axis::N]) || operand_axes.contains(&[Axis::N, Axis::K]);
    if !lhs_ok || !rhs_ok {
        return Err(error(
            "inputs must be an (M,K) tensor and a (K,N) or (N,K) tensor",
        ));
    }

    let mut values: Vec<ValueKind> = Vec::new();
    let mut mma = 0;
    let mut relu = 0;
    let mut stores = 0;
    let mut loads: Vec<(ValueId, usize)> = Vec::new();
    let phases: [(&[Instr], bool); 2] = [(&program.k_loop, true), (&program.epilogue, false)];
    for (instructions, in_loop) in phases {
        for instruction in instructions {
            match *instruction {
                Instr::Mask { tensor, origin } => {
                    check_origin(&program, tensor, origin)?;
                    values.push(ValueKind::Mask { tensor, origin });
                }
                Instr::Load {
                    tensor,
                    origin,
                    mask,
                    fill,
                } => {
                    if !in_loop {
                        return Err(error("tile loads belong to the K loop"));
                    }
                    check_origin(&program, tensor, origin)?;
                    if program.tensors[tensor].role != Role::Input {
                        return Err(error("tile loads read input tensors only"));
                    }
                    check_mask(&values, mask, tensor, origin)?;
                    if fill.to_bits() != 0 {
                        return Err(error(
                            "a load feeding the ordered sum must use the explicit fill +0.0",
                        ));
                    }
                    let id = values.len();
                    loads.push((id, tensor));
                    values.push(ValueKind::Tile {
                        axes: program.tensors[tensor].axes,
                        load: id,
                        tensor,
                        transposed: false,
                    });
                }
                Instr::Transpose { tile } => {
                    if !in_loop {
                        return Err(error("tile transposes belong to the K loop"));
                    }
                    let ValueKind::Tile {
                        axes,
                        load,
                        tensor,
                        transposed,
                    } = value(&values, tile)?.clone()
                    else {
                        return Err(error("gpu.tile.transpose needs a tile operand"));
                    };
                    values.push(ValueKind::Tile {
                        axes: [axes[1], axes[0]],
                        load,
                        tensor,
                        transposed: !transposed,
                    });
                }
                Instr::Mma { a, b } => {
                    if !in_loop || mma != 0 {
                        return Err(error(
                            "exactly one multiply-accumulate belongs to the K loop",
                        ));
                    }
                    let (
                        ValueKind::Tile {
                            axes: left,
                            tensor: left_tensor,
                            ..
                        },
                        ValueKind::Tile {
                            axes: right,
                            tensor: right_tensor,
                            ..
                        },
                    ) = (value(&values, a)?, value(&values, b)?)
                    else {
                        return Err(error("multiply-accumulate operands must be tiles"));
                    };
                    if *left != [Axis::M, Axis::K] || *right != [Axis::K, Axis::N] {
                        return Err(error(format!(
                            "layout propagation: multiply-accumulate needs (M,K) x (K,N) tiles, got {left:?} x {right:?}"
                        )));
                    }
                    if left_tensor == right_tensor {
                        return Err(error(
                            "multiply-accumulate operands must be distinct tensors",
                        ));
                    }
                    mma += 1;
                }
                Instr::Relu => {
                    if in_loop || mma != 1 || relu != 0 || stores != 0 {
                        return Err(error(
                            "ReLU runs once, after the complete accumulation and before the only store",
                        ));
                    }
                    relu += 1;
                }
                Instr::Store {
                    tensor,
                    origin,
                    mask,
                } => {
                    if in_loop || stores != 0 {
                        return Err(error(
                            "exactly one store belongs to the epilogue; the K loop stores nothing",
                        ));
                    }
                    check_origin(&program, tensor, origin)?;
                    if program.tensors[tensor].role != Role::Output {
                        return Err(error("tile stores write the output tensor only"));
                    }
                    check_mask(&values, mask, tensor, origin)?;
                    stores += 1;
                }
            }
        }
    }
    if mma != 1 || stores != 1 {
        return Err(error(
            "a tile matmul needs one multiply-accumulate and one store",
        ));
    }
    // Every input tensor feeds the sum exactly once.
    let mut used = [false; 2];
    for (_, tensor) in &loads {
        if *tensor > 1 || std::mem::replace(&mut used[*tensor], true) {
            return Err(error(
                "each input tensor is loaded exactly once per K block",
            ));
        }
    }
    if used != [true, true] {
        return Err(error(
            "each input tensor is loaded exactly once per K block",
        ));
    }

    let mut tiles = Vec::new();
    let mut offset = 0u32;
    for &(load, tensor) in &loads {
        let bytes = LANES * 4;
        tiles.push(SharedTile {
            load,
            tensor,
            offset_bytes: offset,
            bytes,
        });
        offset = offset
            .checked_add(bytes)
            .ok_or_else(|| error("shared-memory plan overflow"))?;
    }
    if offset > MAX_SHARED_BYTES {
        return Err(error("shared-memory plan exceeds the static budget"));
    }
    let shared = SharedPlan {
        tiles,
        total_bytes: offset,
        // Loads visible before the multiply-accumulate; reads finished before tile reuse.
        barriers_per_k_block: 2,
    };
    let identity = crate::digest::sha256_hex(format!("{program:?}").as_bytes());
    let structure = crate::digest::sha256_hex(
        format!(
            "{:?}|{:?}|{:?}",
            program.tensors, program.k_loop, program.epilogue
        )
        .as_bytes(),
    );
    Ok(CheckedTile {
        program,
        values,
        plan: planned,
        shared,
        identity,
        structure,
    })
}

fn value(values: &[ValueKind], id: ValueId) -> Result<&ValueKind, Diagnostic> {
    values
        .get(id)
        .ok_or_else(|| error(format!("undefined tile value {id}")))
}
fn check_origin(
    program: &TileProgram,
    tensor: usize,
    origin: [Coord; 2],
) -> Result<(), Diagnostic> {
    let decl = program
        .tensors
        .get(tensor)
        .ok_or_else(|| error("tile operand names an unknown tensor"))?;
    for (dimension, axis) in decl.axes.iter().enumerate() {
        if origin[dimension] != axis.coord() {
            return Err(error(format!(
                "layout propagation: the origin along {axis:?} of `{}` must be {:?}, not {:?}",
                decl.name,
                axis.coord(),
                origin[dimension]
            )));
        }
    }
    Ok(())
}
/// A guarded access may use only the mask of its own tensor and origin: a mask for another
/// tile does not excuse an out-of-range true element.
fn check_mask(
    values: &[ValueKind],
    mask: ValueId,
    tensor: usize,
    origin: [Coord; 2],
) -> Result<(), Diagnostic> {
    match value(values, mask)? {
        ValueKind::Mask {
            tensor: t,
            origin: o,
        } if *t == tensor && *o == origin => Ok(()),
        _ => Err(error(
            "masking: an access needs the gpu.tile.mask of its own tensor and origin",
        )),
    }
}

// ------------------------------------------------------------------ builders

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightLayout {
    /// `B` is stored `[k][n]`.
    Stored,
    /// `B` is stored `[n][k]` (a read-only transposed view); the tile transpose restores `(K,N)`.
    Transposed,
}
/// The lowered program of `gpu.tensor.matmul` / `.relu` for the given shape.
pub fn matmul_program(
    shape: MatmulShape,
    relu: bool,
    right: RightLayout,
    names: [&str; 3],
) -> TileProgram {
    let right_axes = match right {
        RightLayout::Stored => [Axis::K, Axis::N],
        RightLayout::Transposed => [Axis::N, Axis::K],
    };
    let tensors = vec![
        TensorDecl {
            name: names[0].into(),
            axes: [Axis::M, Axis::K],
            role: Role::Input,
        },
        TensorDecl {
            name: names[1].into(),
            axes: right_axes,
            role: Role::Input,
        },
        TensorDecl {
            name: names[2].into(),
            axes: [Axis::M, Axis::N],
            role: Role::Output,
        },
    ];
    let left_origin = [Coord::BlockRow, Coord::KBlock];
    let right_origin = [right_axes[0].coord(), right_axes[1].coord()];
    let mut k_loop = vec![
        Instr::Mask {
            tensor: 0,
            origin: left_origin,
        },
        Instr::Load {
            tensor: 0,
            origin: left_origin,
            mask: 0,
            fill: 0.0,
        },
        Instr::Mask {
            tensor: 1,
            origin: right_origin,
        },
        Instr::Load {
            tensor: 1,
            origin: right_origin,
            mask: 2,
            fill: 0.0,
        },
    ];
    let right_tile = if right == RightLayout::Transposed {
        k_loop.push(Instr::Transpose { tile: 3 });
        4
    } else {
        3
    };
    k_loop.push(Instr::Mma {
        a: 1,
        b: right_tile,
    });
    let out_origin = [Coord::BlockRow, Coord::BlockCol];
    // Value ids number the K loop's results (everything but the accumulate) first.
    let loop_values = k_loop
        .iter()
        .filter(|i| !matches!(i, Instr::Mma { .. }))
        .count();
    let mut epilogue = Vec::new();
    if relu {
        epilogue.push(Instr::Relu);
    }
    epilogue.push(Instr::Mask {
        tensor: 2,
        origin: out_origin,
    });
    epilogue.push(Instr::Store {
        tensor: 2,
        origin: out_origin,
        mask: loop_values,
    });
    TileProgram {
        shape,
        tensors,
        k_loop,
        epilogue,
    }
}

// ------------------------------------------------------------------ reference evaluator

#[derive(Debug)]
pub enum TileRunError {
    Invalid(Diagnostic),
    /// A NaN/infinity was seen in an operand element, a product or a sum. The key is the
    /// minimum linear output index whose dot product consumed it.
    Fault {
        output_index: u32,
    },
}
fn finite(value: f32) -> bool {
    value.is_finite()
}

/// Reference execution with the device's exact order: per output tile, per ascending K block,
/// masked loads with fill, then eight ordered separate multiply/add steps per block, ReLU on
/// the complete sum, masked store. On a fault the output is left untouched.
pub fn evaluate(
    tile: &CheckedTile,
    inputs: [&[f32]; 2],
    output: &mut [f32],
) -> Result<(), TileRunError> {
    let program = &tile.program;
    let shape = program.shape;
    let Some(planned) = tile.plan.as_ref() else {
        return Ok(());
    };
    let dims = |t: &TensorDecl| {
        [
            u64::from(t.axes[0].extent(&shape)),
            u64::from(t.axes[1].extent(&shape)),
        ]
    };
    for (data, decl) in inputs.iter().zip(&program.tensors) {
        let [d0, d1] = dims(decl);
        if data.len() as u64 != u64::from(shape.batch) * d0 * d1 {
            return Err(TileRunError::Invalid(error("input extent mismatch")));
        }
    }
    let [o0, o1] = dims(&program.tensors[2]);
    if output.len() as u64 != u64::from(shape.batch) * o0 * o1 {
        return Err(TileRunError::Invalid(error("output extent mismatch")));
    }
    let (m, n) = (u64::from(shape.m), u64::from(shape.n));
    let tile_size = u64::from(TILE);
    let mut fault: Option<u64> = None;
    let mut note = |key: u64| fault = Some(fault.map_or(key, |f: u64| f.min(key)));
    let mut staged: Vec<(usize, f32)> = Vec::new();
    for bz in 0..u64::from(shape.batch) {
        for by in 0..u64::from(planned.grid()[1]) {
            for bx in 0..u64::from(planned.grid()[0]) {
                let mut acc = [[0.0f32; 8]; 8];
                for kb in 0..u64::from(planned.k_blocks()) {
                    let mut masks: Vec<Option<[[bool; 8]; 8]>> = Vec::new();
                    let mut tiles: Vec<Option<[[f32; 8]; 8]>> = Vec::new();
                    for instruction in &program.k_loop {
                        let block = |c: Coord| match c {
                            Coord::BlockRow => by * tile_size,
                            Coord::BlockCol => bx * tile_size,
                            Coord::KBlock => kb * tile_size,
                        };
                        match *instruction {
                            Instr::Mask { tensor, origin } => {
                                let decl = &program.tensors[tensor];
                                let [d0, d1] = dims(decl);
                                masks.push(Some(tile_mask(
                                    [block(origin[0]) as u32, block(origin[1]) as u32],
                                    [d0 as u32, d1 as u32],
                                )));
                                tiles.push(None);
                            }
                            Instr::Load {
                                tensor,
                                origin,
                                mask,
                                fill,
                            } => {
                                let decl = &program.tensors[tensor];
                                let [_, d1] = dims(decl);
                                let valid = masks[mask].expect("verified mask operand");
                                let mut data = [[fill; 8]; 8];
                                for (i, row) in data.iter_mut().enumerate() {
                                    for (j, cell) in row.iter_mut().enumerate() {
                                        if !valid[i][j] {
                                            continue;
                                        }
                                        let (r, c) = (
                                            block(origin[0]) + i as u64,
                                            block(origin[1]) + j as u64,
                                        );
                                        let element = inputs[tensor]
                                            [((bz * dims(decl)[0] + r) * d1 + c) as usize];
                                        if finite(element) {
                                            *cell = element;
                                        } else {
                                            // Consumed first by the earliest output of its row
                                            // (M axis) or column (N axis).
                                            let key = match decl.axes {
                                                [Axis::M, _] => (bz * m + r) * n,
                                                [Axis::N, _] => bz * m * n + r,
                                                _ => bz * m * n + c,
                                            };
                                            note(key);
                                            *cell = 0.0;
                                        }
                                    }
                                }
                                masks.push(None);
                                tiles.push(Some(data));
                            }
                            Instr::Transpose { tile } => {
                                let source = tiles[tile].expect("verified tile operand");
                                let mut data = [[0.0f32; 8]; 8];
                                for (i, row) in source.iter().enumerate() {
                                    for (j, &v) in row.iter().enumerate() {
                                        data[j][i] = v;
                                    }
                                }
                                masks.push(None);
                                tiles.push(Some(data));
                            }
                            Instr::Mma { a, b } => {
                                let left = tiles[a].expect("verified operand");
                                let right = tiles[b].expect("verified operand");
                                for (i, acc_row) in acc.iter_mut().enumerate() {
                                    for (j, cell) in acc_row.iter_mut().enumerate() {
                                        let key = (bz * m + by * tile_size + i as u64) * n
                                            + bx * tile_size
                                            + j as u64;
                                        let mut sum = *cell;
                                        for (kk, &lv) in left[i].iter().enumerate() {
                                            let product = lv * right[kk][j];
                                            let next = sum + product;
                                            if !finite(product) || !finite(next) {
                                                note(key);
                                            }
                                            sum = next;
                                        }
                                        *cell = sum;
                                    }
                                }
                            }
                            Instr::Relu | Instr::Store { .. } => {
                                unreachable!("verified K loop")
                            }
                        }
                    }
                }
                let mut masks: Vec<Option<[[bool; 8]; 8]>> = vec![None; tile.values.len()];
                let mut next_value = program
                    .k_loop
                    .iter()
                    .filter(|i| !matches!(i, Instr::Mma { .. }))
                    .count();
                for instruction in &program.epilogue {
                    match *instruction {
                        Instr::Relu => {
                            for row in &mut acc {
                                for cell in row {
                                    if *cell <= 0.0 {
                                        *cell = 0.0;
                                    }
                                }
                            }
                        }
                        Instr::Mask { tensor, origin } => {
                            let [d0, d1] = dims(&program.tensors[tensor]);
                            let block = |c: Coord| match c {
                                Coord::BlockRow => by * tile_size,
                                Coord::BlockCol => bx * tile_size,
                                Coord::KBlock => 0,
                            };
                            masks[next_value] = Some(tile_mask(
                                [block(origin[0]) as u32, block(origin[1]) as u32],
                                [d0 as u32, d1 as u32],
                            ));
                            next_value += 1;
                        }
                        Instr::Store { mask, .. } => {
                            let valid = masks[mask].expect("verified mask operand");
                            for (i, row) in acc.iter().enumerate() {
                                for (j, &v) in row.iter().enumerate() {
                                    if valid[i][j] {
                                        let index = (bz * m + by * tile_size + i as u64) * n
                                            + bx * tile_size
                                            + j as u64;
                                        staged.push((index as usize, v));
                                    }
                                }
                            }
                        }
                        _ => unreachable!("verified epilogue"),
                    }
                }
            }
        }
    }
    if let Some(key) = fault {
        return Err(TileRunError::Fault {
            output_index: key as u32,
        });
    }
    for (index, value) in staged {
        output[index] = value;
    }
    Ok(())
}

// ------------------------------------------------------------------ source front end

/// Only `compile` constructs this witness: exact source bytes, the verified tile IR and the
/// checked host semantics used as the CPU oracle.
#[derive(Debug)]
pub struct CheckedSource {
    source: Box<str>,
    source_sha256: String,
    kernel_name: String,
    operation_span: Span,
    parameters: [Parameter; 3],
    tile: CheckedTile,
    semantics: host::CheckedProgram,
}
impl CheckedSource {
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    /// The `gpu.tensor.matmul` word's half-open byte span in the checked source.
    pub fn operation_span(&self) -> Span {
        self.operation_span
    }
    pub fn kernel_name(&self) -> &str {
        &self.kernel_name
    }
    /// `a` (in), `b` (in), `c` (initialized inout), all `Buffer<f32>`.
    pub fn parameters(&self) -> &[Parameter; 3] {
        &self.parameters
    }
    pub fn tile(&self) -> &CheckedTile {
        &self.tile
    }
    pub fn shape(&self) -> MatmulShape {
        self.tile.program.shape
    }
    pub fn host_semantics(&self) -> &host::CheckedProgram {
        &self.semantics
    }
}
fn source_error(code: &'static str, message: &str, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// Compile exactly `a b c gpu.tensor.matmul` or `a b c gpu.tensor.matmul.relu` over three
/// `Buffer<f32>` bindings (in, in, inout), specialized by an explicit contiguous row-major
/// shape. Proposed choice: the spec's `Tensor<T,R>` binding syntax is not introduced; shapes
/// are supplied at compile time as the other whole-tensor sources do.
pub fn compile(
    source: &str,
    shape: MatmulShape,
    limits: &Limits,
) -> Result<CheckedSource, Diagnostic> {
    let gpu_limits = clamp_limits(limits);
    let mut parser = crate::gpu::Parser::new(source, &gpu_limits)?;
    let (kernel_name, parameters) = parser.header()?;
    if !valid_identifier(&kernel_name) || kernel_name.len() > 64 {
        return Err(source_error(
            "E0501",
            "invalid GPU kernel name",
            Span::default(),
        ));
    }
    if parameters.len() != 3 {
        return Err(source_error(
            "E0503",
            "tile matmul requires exactly three storage bindings",
            parser.span(),
        ));
    }
    for (index, parameter) in parameters.iter().enumerate() {
        if !valid_identifier(&parameter.name)
            || parameter.name.len() > 64
            || parameters[..index].iter().any(|p| p.name == parameter.name)
        {
            return Err(source_error(
                "E0501",
                "invalid/duplicate GPU parameter",
                parameter.span,
            ));
        }
        let expected = ParameterKind::Storage {
            element: GpuType::F32,
            access: if index == 2 {
                Access::InOut
            } else {
                Access::Read
            },
        };
        if parameter.kind != expected {
            return Err(source_error(
                "E0503",
                "tile matmul requires ordered in, in, inout Buffer<f32> bindings",
                parameter.span,
            ));
        }
    }
    for parameter in &parameters {
        let (word, span) = parser.atom()?;
        if word != parameter.name {
            return Err(source_error(
                "E0501",
                "tile operands must name the declared a, b then c bindings",
                span,
            ));
        }
    }
    let (word, operation_span) = parser.atom()?;
    let relu = match word.as_str() {
        "gpu.tensor.matmul" => false,
        "gpu.tensor.matmul.relu" => true,
        w if w.starts_with("gpu.tensor.") => {
            return Err(source_error(
                "E0503",
                "this gpu.tensor word has no tile lowering yet",
                operation_span,
            ));
        }
        _ => {
            return Err(source_error(
                "E0503",
                "unsupported tile source word",
                operation_span,
            ));
        }
    };
    parser.expect(TokenKind::RBrace)?;
    if !parser.finished() {
        return Err(source_error(
            "E0500",
            "tile matmul requires one complete kernel declaration",
            parser.span(),
        ));
    }
    let names = [
        parameters[0].name.as_str(),
        parameters[1].name.as_str(),
        parameters[2].name.as_str(),
    ];
    let tile = verify(matmul_program(shape, relu, RightLayout::Stored, names))?;
    let extents = |dims: [u32; 2]| -> Vec<u64> {
        if shape.rank == 3 {
            vec![
                u64::from(shape.batch),
                u64::from(dims[0]),
                u64::from(dims[1]),
            ]
        } else {
            vec![u64::from(dims[0]), u64::from(dims[1])]
        }
    };
    let descriptor = |id: u64, dims: [u32; 2], access| -> Result<host::TensorDesc, Diagnostic> {
        Ok(host::TensorDesc::contiguous(
            id,
            GpuType::F32,
            access,
            host::Shape::new(&extents(dims))?,
            true,
        ))
    };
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
    let semantics = host::verify(
        host::Program {
            tensors: vec![
                descriptor(1, [shape.m, shape.k], Access::Read)?,
                descriptor(2, [shape.k, shape.n], Access::Read)?,
                descriptor(3, [shape.m, shape.n], Access::InOut)?,
            ],
            steps: vec![host::Step {
                operation,
                tile: host::TileShape::new(&[u64::from(TILE), u64::from(TILE)])?,
                guard: host::Guard::Bounds,
                span: operation_span,
            }],
        },
        &limits.host,
    )?;
    Ok(CheckedSource {
        source: source.into(),
        source_sha256: crate::digest::sha256_hex(source.as_bytes()),
        kernel_name,
        parameters: parameters.try_into().expect("checked three bindings"),
        tile,
        operation_span,
        semantics,
    })
}
