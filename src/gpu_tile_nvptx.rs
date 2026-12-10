//! NVPTX lowering of the checked tile IR to one real native cubin per matmul program.
//!
//! The kernel is lowered from the verified instruction list, not from a template: one 64-lane
//! workgroup per 8x8 output tile, shared tiles from the shared-memory plan, masked guarded loads
//! with explicit +0.0 fill, a uniform-trip-count K loop with a `llvm.experimental.convergence.loop`
//! token bound to both barriers, eight ordered separate `fmul`/`fadd` steps per K block (no FMA),
//! and a ReLU epilogue applied only to the complete sum. NaN/infinity in an operand, product or
//! sum atomically minimizes the private fault word with the first consuming output index, and
//! every lane keeps reaching every barrier. Planner/audit proofs, not per-access checks, bound
//! loads and stores; the runtime additionally requires exact buffer extents.
use crate::gpu::{self, Access, GpuType, NvidiaArchitecture, NvptxBinding, NvptxOptions, Scalar};
use crate::gpu_native_collective::{
    Family, FaultClass, NativeProgram, Pass, ProgramParts, Resource, ResourceRole,
};
use crate::gpu_tile::{Axis, CheckedSource, CheckedTile, Coord, Instr, Role};
use crate::source::Diagnostic;
use std::fmt::Write;

const DECLARATIONS: &str = "declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()\ndeclare token @llvm.experimental.convergence.entry()\ndeclare token @llvm.experimental.convergence.loop()\ndeclare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)\n";

fn extent32(axis: Axis) -> &'static str {
    match axis {
        Axis::M => "%p0",
        Axis::K => "%p1",
        Axis::N => "%p2",
    }
}
fn extent64(axis: Axis) -> &'static str {
    match axis {
        Axis::M => "%m64",
        Axis::K => "%k64",
        Axis::N => "%n64",
    }
}
fn origin(coord: Coord) -> &'static str {
    match coord {
        Coord::BlockRow => "%by8",
        Coord::BlockCol => "%bx8",
        Coord::KBlock => "%kbase",
    }
}

enum Lowered {
    Mask {
        predicate: String,
        row: String,
        col: String,
    },
    Tile {
        global: String,
        transposed: bool,
    },
}

struct Body {
    text: String,
    /// Label of the block currently being emitted (for phi predecessors).
    block: String,
}
impl Body {
    fn line(&mut self, text: &str) {
        self.text.push_str("  ");
        self.text.push_str(text);
        self.text.push('\n');
    }
    fn label(&mut self, label: &str) {
        let _ = writeln!(self.text, "{label}:");
        self.block = label.into();
    }
    fn barrier(&mut self, token: &str) {
        let line = format!(
            "call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token {token}) ]"
        );
        self.line(&line);
    }
}

fn emit_mask(
    body: &mut Body,
    id: usize,
    tile: &CheckedTile,
    tensor: usize,
    origin_: [Coord; 2],
) -> Lowered {
    let axes = tile.program().tensors[tensor].axes;
    let (row, col) = (format!("%r{id}"), format!("%c{id}"));
    body.line(&format!("{row} = add i32 {}, %ly", origin(origin_[0])));
    body.line(&format!("{col} = add i32 {}, %lx", origin(origin_[1])));
    body.line(&format!(
        "%rv{id} = icmp ult i32 {row}, {}",
        extent32(axes[0])
    ));
    body.line(&format!(
        "%cv{id} = icmp ult i32 {col}, {}",
        extent32(axes[1])
    ));
    body.line(&format!("%mk{id} = and i1 %rv{id}, %cv{id}"));
    Lowered::Mask {
        predicate: format!("%mk{id}"),
        row,
        col,
    }
}

/// Guarded load into the load's shared tile; a NaN/infinity source element faults the first
/// output that consumes it and is replaced by zero so the tile stays initialized.
fn emit_load(
    body: &mut Body,
    id: usize,
    tile: &CheckedTile,
    tensor: usize,
    mask: &Lowered,
) -> Lowered {
    let Lowered::Mask {
        predicate,
        row,
        col,
    } = mask
    else {
        unreachable!("verified mask operand")
    };
    let axes = tile.program().tensors[tensor].axes;
    let before = body.block.clone();
    body.line(&format!("br i1 {predicate}, label %ld{id}, label %ldj{id}"));
    body.label(&format!("ld{id}"));
    body.line(&format!("%lr{id} = zext i32 {row} to i64"));
    body.line(&format!("%lc{id} = zext i32 {col} to i64"));
    body.line(&format!("%le0{id} = mul i64 %bz64, {}", extent64(axes[0])));
    body.line(&format!("%le1{id} = add i64 %le0{id}, %lr{id}"));
    body.line(&format!(
        "%le2{id} = mul i64 %le1{id}, {}",
        extent64(axes[1])
    ));
    body.line(&format!("%li{id} = add i64 %le2{id}, %lc{id}"));
    body.line(&format!(
        "%lp{id} = getelementptr i32, ptr addrspace(1) %b{tensor}, i64 %li{id}"
    ));
    body.line(&format!(
        "%lbits{id} = load i32, ptr addrspace(1) %lp{id}, align 4"
    ));
    body.line(&format!("%lex{id} = and i32 %lbits{id}, 2139095040"));
    body.line(&format!("%lnf{id} = icmp eq i32 %lex{id}, 2139095040"));
    body.line(&format!(
        "%lsafe{id} = select i1 %lnf{id}, i32 0, i32 %lbits{id}"
    ));
    body.line(&format!("br label %ldj{id}"));
    body.label(&format!("ldj{id}"));
    body.line(&format!(
        "%vb{id} = phi i32 [ 0, %{before} ], [ %lsafe{id}, %ld{id} ]"
    ));
    body.line(&format!(
        "%nfp{id} = phi i1 [ false, %{before} ], [ %lnf{id}, %ld{id} ]"
    ));
    body.line(&format!("br i1 %nfp{id}, label %lf{id}, label %ls{id}"));
    body.label(&format!("lf{id}"));
    // First consuming output: the row's first column for an (M,*) tensor, the column's first
    // row for an (N,*) or (K,N) tensor.
    body.line(&format!("%fr{id} = zext i32 {row} to i64"));
    body.line(&format!("%fc{id} = zext i32 {col} to i64"));
    match axes {
        [Axis::M, _] => {
            body.line(&format!("%fm{id} = mul i64 %bz64, %m64"));
            body.line(&format!("%fa{id} = add i64 %fm{id}, %fr{id}"));
            body.line(&format!("%fk{id} = mul i64 %fa{id}, %n64"));
        }
        [Axis::N, _] | [_, Axis::N] => {
            let coordinate = if axes[0] == Axis::N { "fr" } else { "fc" };
            body.line(&format!("%fm{id} = mul i64 %bz64, %m64"));
            body.line(&format!("%fa{id} = mul i64 %fm{id}, %n64"));
            body.line(&format!("%fk{id} = add i64 %fa{id}, %{coordinate}{id}"));
        }
        _ => unreachable!("verified input axes"),
    }
    body.line(&format!("%fk32{id} = trunc i64 %fk{id} to i32"));
    body.line(&format!(
        "%fo{id} = atomicrmw umin ptr addrspace(1) %fault, i32 %fk32{id} monotonic, align 4"
    ));
    body.line(&format!("br label %ls{id}"));
    body.label(&format!("ls{id}"));
    body.line(&format!("%vf{id} = bitcast i32 %vb{id} to float"));
    body.line(&format!(
        "%sp{id} = getelementptr [64 x float], ptr addrspace(3) @tile{id}, i32 0, i32 %tid"
    ));
    body.line(&format!(
        "store float %vf{id}, ptr addrspace(3) %sp{id}, align 4"
    ));
    Lowered::Tile {
        global: format!("@tile{id}"),
        transposed: false,
    }
}

fn shared_read(
    body: &mut Body,
    name: &str,
    tile: &Lowered,
    logical_row: &str,
    logical_col: &str,
) -> String {
    let Lowered::Tile { global, transposed } = tile else {
        unreachable!("verified tile operand")
    };
    // A transposed view reads the same shared words with swapped coordinates.
    let (r, c) = if *transposed {
        (logical_col, logical_row)
    } else {
        (logical_row, logical_col)
    };
    body.line(&format!("%{name}i0 = mul i32 {r}, 8"));
    body.line(&format!("%{name}i = add i32 %{name}i0, {c}"));
    body.line(&format!(
        "%{name}p = getelementptr [64 x float], ptr addrspace(3) {global}, i32 0, i32 %{name}i"
    ));
    body.line(&format!(
        "%{name} = load float, ptr addrspace(3) %{name}p, align 4"
    ));
    format!("%{name}")
}

fn emit_mma(body: &mut Body, lowered: &[Lowered], a: usize, b: usize) {
    body.barrier("%tok");
    body.line("%orow = add i32 %by8, %ly");
    body.line("%ocol = add i32 %bx8, %lx");
    body.line("%orow64 = zext i32 %orow to i64");
    body.line("%ocol64 = zext i32 %ocol to i64");
    body.line("%ok0 = mul i64 %bz64, %m64");
    body.line("%ok1 = add i64 %ok0, %orow64");
    body.line("%ok2 = mul i64 %ok1, %n64");
    body.line("%ok3 = add i64 %ok2, %ocol64");
    body.line("%okey = trunc i64 %ok3 to i32");
    let mut acc = String::from("%acc");
    let mut bad = String::from("false");
    for kk in 0..8 {
        let constant = kk.to_string();
        let left = shared_read(body, &format!("ma{kk}"), &lowered[a], "%ly", &constant);
        let right = shared_read(body, &format!("mb{kk}"), &lowered[b], &constant, "%lx");
        // Separate multiply and add in ascending k: no fused multiply-add.
        let sum = if kk == 7 {
            "%accnext".to_string()
        } else {
            format!("%ms{kk}")
        };
        body.line(&format!("%mp{kk} = fmul float {left}, {right}"));
        body.line(&format!("{sum} = fadd float {acc}, %mp{kk}"));
        for (name, value) in [("p", format!("%mp{kk}")), ("s", sum.clone())] {
            body.line(&format!("%mx{name}{kk} = bitcast float {value} to i32"));
            body.line(&format!(
                "%me{name}{kk} = and i32 %mx{name}{kk}, 2139095040"
            ));
            body.line(&format!(
                "%mn{name}{kk} = icmp eq i32 %me{name}{kk}, 2139095040"
            ));
            body.line(&format!("%mo{name}{kk} = or i1 {bad}, %mn{name}{kk}"));
            bad = format!("%mo{name}{kk}");
        }
        acc = sum;
    }
    body.line(&format!("br i1 {bad}, label %mf, label %mj"));
    body.label("mf");
    body.line("%mfo = atomicrmw umin ptr addrspace(1) %fault, i32 %okey monotonic, align 4");
    body.line("br label %mj");
    body.label("mj");
    body.barrier("%tok");
}

fn kernel_body(tile: &CheckedTile) -> String {
    let program = tile.program();
    let mut body = Body {
        text: String::new(),
        block: "entry".into(),
    };
    body.line("%conv = call token @llvm.experimental.convergence.entry()");
    body.line("%tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()");
    body.line("%bx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()");
    body.line("%by = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()");
    body.line("%bz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()");
    body.line("%lx = and i32 %tid, 7");
    body.line("%ly = lshr i32 %tid, 3");
    body.line("%bx8 = mul i32 %bx, 8");
    body.line("%by8 = mul i32 %by, 8");
    body.line("%bz64 = zext i32 %bz to i64");
    body.line("%m64 = zext i32 %p0 to i64");
    body.line("%k64 = zext i32 %p1 to i64");
    body.line("%n64 = zext i32 %p2 to i64");
    body.line("%kplus = add i32 %p1, 7");
    body.line("%kblocks = lshr i32 %kplus, 3");
    // K = 0 skips the loop uniformly and writes zero.
    body.line("%hasloop = icmp ne i32 %kblocks, 0");
    body.line("br i1 %hasloop, label %loop, label %after");
    body.label("loop");
    body.line("%kb = phi i32 [ 0, %entry ], [ %kbnext, %LASTBLOCK ]");
    body.line("%acc = phi float [ 0.0, %entry ], [ %accnext, %LASTBLOCK ]");
    body.line("%tok = call token @llvm.experimental.convergence.loop() [ \"convergencectrl\"(token %conv) ]");
    body.line("%kbase = mul i32 %kb, 8");
    let mut lowered: Vec<Lowered> = Vec::new();
    for instruction in &program.k_loop {
        let id = lowered.len();
        match *instruction {
            Instr::Mask { tensor, origin } => {
                let mask = emit_mask(&mut body, id, tile, tensor, origin);
                lowered.push(mask);
            }
            Instr::Load { tensor, mask, .. } => {
                let loaded = emit_load(&mut body, id, tile, tensor, &lowered[mask]);
                lowered.push(loaded);
            }
            Instr::Transpose { tile: source } => {
                let Lowered::Tile { global, transposed } = &lowered[source] else {
                    unreachable!("verified tile operand")
                };
                let view = Lowered::Tile {
                    global: global.clone(),
                    transposed: !transposed,
                };
                lowered.push(view);
            }
            Instr::Mma { a, b } => emit_mma(&mut body, &lowered, a, b),
            Instr::Relu | Instr::Store { .. } => unreachable!("verified K loop holds no epilogue"),
        }
    }
    body.line("%kbnext = add i32 %kb, 1");
    body.line("%again = icmp ult i32 %kbnext, %kblocks");
    body.line("br i1 %again, label %loop, label %after");
    let last = body.block.clone();
    body.label("after");
    body.line("%accfinal = phi float [ 0.0, %entry ], [ %accnext, %LASTBLOCK ]");
    body.text = body.text.replace("%LASTBLOCK", &format!("%{last}"));
    let mut accumulator = String::from("%accfinal");
    for instruction in &program.epilogue {
        let id = lowered.len();
        match *instruction {
            Instr::Relu => {
                // Applied to the complete sum; zero signs collapse to +0.0 like the reference.
                body.line(&format!("%reluc = fcmp ogt float {accumulator}, 0.0"));
                body.line(&format!(
                    "%reluv = select i1 %reluc, float {accumulator}, float 0.0"
                ));
                accumulator = "%reluv".into();
            }
            Instr::Mask { tensor, origin } => {
                let mask = emit_mask(&mut body, id, tile, tensor, origin);
                lowered.push(mask);
            }
            Instr::Store { tensor, mask, .. } => {
                let Lowered::Mask {
                    predicate,
                    row,
                    col,
                } = &lowered[mask]
                else {
                    unreachable!("verified mask operand")
                };
                let axes = program.tensors[tensor].axes;
                body.line(&format!("br i1 {predicate}, label %store, label %exit"));
                body.label("store");
                body.line(&format!("%sr = zext i32 {row} to i64"));
                body.line(&format!("%sc = zext i32 {col} to i64"));
                body.line(&format!("%se0 = mul i64 %bz64, {}", extent64(axes[0])));
                body.line("%se1 = add i64 %se0, %sr");
                body.line(&format!("%se2 = mul i64 %se1, {}", extent64(axes[1])));
                body.line("%si = add i64 %se2, %sc");
                body.line(&format!(
                    "%sp = getelementptr float, ptr addrspace(1) %b{tensor}, i64 %si"
                ));
                body.line(&format!(
                    "store float {accumulator}, ptr addrspace(1) %sp, align 4"
                ));
                body.line("br label %exit");
                body.label("exit");
                body.line("ret void");
            }
            _ => unreachable!("verified epilogue"),
        }
    }
    body.text
}

/// Lower a verified IR program; the artifact is bound to its shape-independent structure.
pub fn lower_ir(
    tile: &CheckedTile,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    lower(tile, tile.structure_identity(), architecture, None)
}

/// `identity` is the source or structure digest the native artifact is bound to; it never
/// includes the shape, so one kernel image serves every shape.
fn lower(
    tile: &CheckedTile,
    identity: &str,
    architecture: NvidiaArchitecture,
    origin: Option<gpu::NativeKhanOrigin>,
) -> Result<NativeProgram, Diagnostic> {
    let program = tile.program();
    let [a_elements, b_elements, c_elements] = program.shape.elements()?;
    let resource = |role, elements: u64| Resource {
        role,
        element: GpuType::F32,
        elements: elements as u32,
    };
    let resources = vec![
        resource(ResourceRole::Input, a_elements),
        resource(ResourceRole::Input, b_elements),
        resource(ResourceRole::Output, c_elements),
    ];
    let Some(plan) = tile.plan() else {
        // Empty output: no dispatch, nothing to allocate or launch.
        return Ok(NativeProgram::from_parts(ProgramParts {
            family: Family::Matmul,
            architecture,
            inputs: 2,
            resources,
            passes: vec![],
            kernels: vec![],
            fault: None,
            source_sha256: identity.into(),
            origin,
        }));
    };
    let mut declarations = String::from(DECLARATIONS);
    for shared in &tile.shared_plan().tiles {
        let _ = writeln!(
            declarations,
            "@tile{} = internal addrspace(3) global [{} x float] undef, align 4",
            shared.load,
            shared.bytes / 4
        );
    }
    let bindings = program
        .tensors
        .iter()
        .map(|t| NvptxBinding {
            name: t.name.clone(),
            element: GpuType::F32,
            access: if t.role == Role::Input {
                Access::Read
            } else {
                Access::InOut
            },
            atomic: false,
        })
        .collect();
    let kernel = gpu::assemble_native_pass(
        gpu::NativePassSpec {
            family: "tile-matmul",
            entry: format!(
                "khan_native_tile_matmul_{}",
                &tile.structure_identity()[..16]
            ),
            declarations: &declarations,
            body: kernel_body(tile),
            bindings,
            scalars: vec![GpuType::U32; 3],
            workgroup_size: crate::gpu_tile_plan::LANES,
            convergent: true,
            identity: identity.as_bytes().to_vec(),
            variant: None,
        },
        &NvptxOptions { architecture },
    )?;
    let shape = program.shape;
    Ok(NativeProgram::from_parts(ProgramParts {
        family: Family::Matmul,
        architecture,
        inputs: 2,
        resources,
        passes: vec![Pass {
            kernel: 0,
            grid: plan.grid(),
            logical_length: c_elements as u32,
            bindings: vec![0, 1, 2],
            scalars: vec![
                Scalar::U32(shape.m),
                Scalar::U32(shape.k),
                Scalar::U32(shape.n),
            ],
        }],
        kernels: vec![kernel],
        fault: Some((FaultClass::NonFinite, c_elements as u32)),
        source_sha256: identity.into(),
        origin,
    }))
}

/// Lower a checked source: the artifact is bound to the exact source bytes.
pub fn lower_source(
    source: &CheckedSource,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    lower(
        source.tile(),
        source.source_sha256(),
        architecture,
        Some(source_origin(source)?),
    )
}

/// Khan source witness of a checked tile source: exact bytes and the matmul word's span.
pub(crate) fn source_origin(source: &CheckedSource) -> Result<gpu::NativeKhanOrigin, Diagnostic> {
    gpu::NativeKhanOrigin::new(
        source.source(),
        source.source_sha256(),
        source.operation_span(),
    )
}
