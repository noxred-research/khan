//! NVPTX lowering of a checked tile program under an optimized [`Schedule`] (P006-T02/T03).
//!
//! Two kernel families, both lowered from a verified [`CheckedTile`] (canonical `A[M,K]`,
//! `B[K,N]` or `B[N,K]`, optional ReLU) and both keeping the baseline's masking, fault and
//! convergence contracts:
//!
//! * **Exact tiled** ([`TiledSchedule`]): a `bm x bn` tile, `tm x tn` outputs per thread in a
//!   strided layout, cooperative loads whose consecutive lanes touch consecutive global
//!   addresses, padded shared rows (bank-conflict free, see `tiled_bank_model`) and either a
//!   synchronous copy (two barriers per K block) or a double-buffered `cp.async` pipeline (one
//!   barrier per K block, next block in flight during the multiply). Every output keeps the
//!   baseline's ordered separate f32 multiply/add in ascending K, so the result is
//!   **bit-identical** to the baseline. Because a finite input can only turn non-finite through
//!   an overflowing product or sum, and a non-finite accumulator never becomes finite again,
//!   checking the final accumulator is equivalent to the baseline's per-step checks.
//! * **Tensor core** ([`MmaSchedule`]): f32 inputs are rounded to f16 or bf16
//!   (round-to-nearest-even) while being staged, multiplied with
//!   `mma.sync.aligned.m16n8k16` and accumulated in f32 in hardware order. This is an explicit
//!   opt-in numeric mode, **not** bit-identical; see `gpu_tile_sched::mma_tolerance`.
//!
//! Faults keep the baseline key: a NaN/infinity input element (or, for the mma modes, one that
//! overflows the 16-bit type) minimizes the private fault word with the first output that
//! consumes it, and a non-finite final accumulator with its own output. Each thread folds its
//! keys with `umin` in registers and issues one atomic only when it has a fault, so the
//! fault-free path has no atomics.
use crate::gpu::{self, Access, GpuType, NvidiaArchitecture, NvptxBinding, NvptxOptions, Scalar};
use crate::gpu_native_collective::{
    Family, FaultClass, NativeProgram, Pass, ProgramParts, Resource, ResourceRole,
};
use crate::gpu_tile::{Axis, CheckedTile, Role};
use crate::gpu_tile_nvptx;
use crate::gpu_tile_sched::{
    CopyKind, MmaInput, MmaSchedule, Schedule, TargetCaps, TiledSchedule, mma_panel_stride,
};
use crate::source::{Diagnostic, Span};
use std::fmt::Write;

fn refuse(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0517", message, Span::default())
}

const COMMON_DECLARATIONS: &str = "declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()\ndeclare token @llvm.experimental.convergence.entry()\ndeclare token @llvm.experimental.convergence.loop()\ndeclare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)\n";
const CP_ASYNC_DECLARATIONS: &str = "declare void @llvm.nvvm.cp.async.ca.shared.global.4.s(ptr addrspace(3), ptr addrspace(1), i32)\ndeclare void @llvm.nvvm.cp.async.commit.group()\ndeclare void @llvm.nvvm.cp.async.wait.group(i32)\n";
const MMA_F16_DECLARATION: &str = "declare { float, float, float, float } @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(<2 x half>, <2 x half>, <2 x half>, <2 x half>, <2 x half>, <2 x half>, float, float, float, float)\n";
const MMA_BF16_DECLARATION: &str = "declare { float, float, float, float } @llvm.nvvm.mma.m16n8k16.row.col.bf16(i32, i32, i32, i32, i32, i32, float, float, float, float)\n";

fn log2(value: u32) -> u32 {
    debug_assert!(value.is_power_of_two());
    value.trailing_zeros()
}

struct Ir {
    text: String,
    block: String,
    counter: u32,
}
impl Ir {
    fn new() -> Self {
        Self {
            text: String::new(),
            block: "entry".into(),
            counter: 0,
        }
    }
    fn line(&mut self, text: &str) {
        self.text.push_str("  ");
        self.text.push_str(text);
        self.text.push('\n');
    }
    fn label(&mut self, label: &str) {
        let _ = writeln!(self.text, "{label}:");
        self.block = label.into();
    }
    fn name(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}_{}", self.counter)
    }
    fn value(&mut self, prefix: &str, rhs: &str) -> String {
        let name = format!("%{}", self.name(prefix));
        self.line(&format!("{name} = {rhs}"));
        name
    }
    fn barrier(&mut self, token: &str) {
        self.line(&format!(
            "call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token {token}) ]"
        ));
    }
    fn add(&mut self, a: &str, b: &str) -> String {
        self.value("a", &format!("add i32 {a}, {b}"))
    }
    fn mul(&mut self, a: &str, b: &str) -> String {
        self.value("m", &format!("mul i32 {a}, {b}"))
    }
    fn shl(&mut self, a: &str, bits: u32) -> String {
        self.value("s", &format!("shl i32 {a}, {bits}"))
    }
    fn lshr(&mut self, a: &str, bits: u32) -> String {
        self.value("r", &format!("lshr i32 {a}, {bits}"))
    }
    fn and(&mut self, a: &str, b: &str) -> String {
        self.value("n", &format!("and i32 {a}, {b}"))
    }
    fn ult(&mut self, a: &str, b: &str) -> String {
        self.value("c", &format!("icmp ult i32 {a}, {b}"))
    }
    fn zext(&mut self, a: &str) -> String {
        self.value("z", &format!("zext i32 {a} to i64"))
    }
}

/// Fixed prologue values shared by both kernels.
struct Common {
    tid: String,
    rowbase: String,
    colbase: String,
    bz64: String,
    n64: String,
    /// `batch * M` and `batch * M * N` as i64 (fault-key bases).
    bzm: String,
    bzmn: String,
}
fn prologue(ir: &mut Ir, bm: u32, bn: u32) -> Common {
    ir.line("%conv = call token @llvm.experimental.convergence.entry()");
    ir.line("%tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()");
    ir.line("%bx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()");
    ir.line("%by = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()");
    ir.line("%bz = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.z()");
    ir.line(&format!("%rowbase = mul i32 %by, {bm}"));
    ir.line(&format!("%colbase = mul i32 %bx, {bn}"));
    ir.line("%bz64 = zext i32 %bz to i64");
    ir.line("%m64 = zext i32 %p0 to i64");
    ir.line("%k64 = zext i32 %p1 to i64");
    ir.line("%n64 = zext i32 %p2 to i64");
    ir.line("%bzm = mul i64 %bz64, %m64");
    ir.line("%mn = mul i64 %m64, %n64");
    ir.line("%bzmn = mul i64 %bz64, %mn");
    Common {
        tid: "%tid".into(),
        rowbase: "%rowbase".into(),
        colbase: "%colbase".into(),
        bz64: "%bz64".into(),
        n64: "%n64".into(),
        bzm: "%bzm".into(),
        bzmn: "%bzmn".into(),
    }
}

/// `fk = bad ? umin(fk, key) : fk`
fn fold_key(ir: &mut Ir, fk: &str, bad: &str, key: &str) -> String {
    let lt = ir.value("fl", &format!("icmp ult i32 {key}, {fk}"));
    let min = ir.value("fm", &format!("select i1 {lt}, i32 {key}, i32 {fk}"));
    ir.value("fk", &format!("select i1 {bad}, i32 {min}, i32 {fk}"))
}
fn non_finite_f32(ir: &mut Ir, bits: &str) -> String {
    let exponent = ir.value("fe", &format!("and i32 {bits}, 2139095040"));
    ir.value("fx", &format!("icmp eq i32 {exponent}, 2139095040"))
}
/// Atomic fault only for a thread that holds a fault: no atomics on the fault-free path.
fn fault_tail(ir: &mut Ir, fk: &str) {
    let need = ir.value("need", &format!("icmp ne i32 {fk}, -1"));
    ir.line(&format!("br i1 {need}, label %flt, label %done"));
    ir.label("flt");
    ir.line(&format!(
        "%fo = atomicrmw umin ptr addrspace(1) %fault, i32 {fk} monotonic, align 4"
    ));
    ir.line("br label %done");
    ir.label("done");
    ir.line("ret void");
}

/// Which operand a cooperative load element belongs to and where it lands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operand {
    A,
    B,
}
/// Global row/column (32-bit), extents and fault-key kind of element `e` of one operand tile.
struct ElementCoord {
    row: String,
    col: String,
    in_range: String,
    row_extent: &'static str,
    col_extent: &'static str,
    /// Local coordinates inside the tile: (row-or-n, k).
    local_major: String,
    local_k: String,
    /// The global n (B) or row (A) coordinate that identifies the first consuming output.
    key_coordinate: String,
}
#[allow(clippy::too_many_arguments)]
fn element_coord(
    ir: &mut Ir,
    common: &Common,
    operand: Operand,
    right_transposed: bool,
    bm: u32,
    bn: u32,
    bk: u32,
    e: &str,
    kbase: &str,
) -> ElementCoord {
    match operand {
        Operand::A => {
            let r = ir.lshr(e, log2(bk));
            let c = ir.and(e, &(bk - 1).to_string());
            let row = ir.add(&common.rowbase, &r);
            let col = ir.add(kbase, &c);
            let rv = ir.ult(&row, "%p0");
            let cv = ir.ult(&col, "%p1");
            let ok = ir.value("v", &format!("and i1 {rv}, {cv}"));
            let _ = bm;
            ElementCoord {
                row: row.clone(),
                col,
                in_range: ok,
                row_extent: "%m64",
                col_extent: "%k64",
                local_major: r,
                local_k: c,
                key_coordinate: row,
            }
        }
        Operand::B if !right_transposed => {
            // Global [k][n]: consecutive lanes run along n.
            let k = ir.lshr(e, log2(bn));
            let n = ir.and(e, &(bn - 1).to_string());
            let row = ir.add(kbase, &k);
            let col = ir.add(&common.colbase, &n);
            let rv = ir.ult(&row, "%p1");
            let cv = ir.ult(&col, "%p2");
            let ok = ir.value("v", &format!("and i1 {rv}, {cv}"));
            ElementCoord {
                row,
                col: col.clone(),
                in_range: ok,
                row_extent: "%k64",
                col_extent: "%n64",
                local_major: n,
                local_k: k,
                key_coordinate: col,
            }
        }
        Operand::B => {
            // Global [n][k]: consecutive lanes run along k.
            let n = ir.lshr(e, log2(bk));
            let k = ir.and(e, &(bk - 1).to_string());
            let row = ir.add(&common.colbase, &n);
            let col = ir.add(kbase, &k);
            let rv = ir.ult(&row, "%p2");
            let cv = ir.ult(&col, "%p1");
            let ok = ir.value("v", &format!("and i1 {rv}, {cv}"));
            ElementCoord {
                row: row.clone(),
                col,
                in_range: ok,
                row_extent: "%n64",
                col_extent: "%k64",
                local_major: n,
                local_k: k,
                key_coordinate: row,
            }
        }
    }
}
/// i64 element index of `(row, col)` in the operand's `[batch][R][C]` storage.
fn global_index(ir: &mut Ir, common: &Common, coord: &ElementCoord) -> String {
    let r = ir.zext(&coord.row);
    let c = ir.zext(&coord.col);
    let e0 = ir.value(
        "g",
        &format!("mul i64 {}, {}", common.bz64, coord.row_extent),
    );
    let e1 = ir.value("g", &format!("add i64 {e0}, {r}"));
    let e2 = ir.value("g", &format!("mul i64 {e1}, {}", coord.col_extent));
    ir.value("g", &format!("add i64 {e2}, {c}"))
}
/// 32-bit first-consuming-output key of the element (baseline fault contract).
fn element_key(ir: &mut Ir, common: &Common, operand: Operand, coord: &ElementCoord) -> String {
    let id = ir.zext(&coord.key_coordinate);
    let key = match operand {
        Operand::A => {
            let base = ir.value("k", &format!("add i64 {}, {id}", common.bzm));
            ir.value("k", &format!("mul i64 {base}, {}", common.n64))
        }
        Operand::B => ir.value("k", &format!("add i64 {}, {id}", common.bzmn)),
    };
    ir.value("k", &format!("trunc i64 {key} to i32"))
}
/// Guarded `ld.global` of one element as raw bits; a masked-off element is never read and
/// contributes +0.0.
fn guarded_bits(ir: &mut Ir, common: &Common, tensor: usize, coord: &ElementCoord) -> String {
    let before = ir.block.clone();
    let (load, join) = (ir.name("ld"), ir.name("ldj"));
    ir.line(&format!(
        "br i1 {}, label %{load}, label %{join}",
        coord.in_range
    ));
    ir.label(&load);
    let index = global_index(ir, common, coord);
    let pointer = ir.value(
        "gp",
        &format!("getelementptr i32, ptr addrspace(1) %b{tensor}, i64 {index}"),
    );
    let bits = ir.value(
        "lb",
        &format!("load i32, ptr addrspace(1) {pointer}, align 4"),
    );
    ir.line(&format!("br label %{join}"));
    ir.label(&join);
    ir.value(
        "vb",
        &format!("phi i32 [ 0, %{before} ], [ {bits}, %{load} ]"),
    )
}

// ------------------------------------------------------------------ exact tiled kernel

struct TiledKernel<'a> {
    t: &'a TiledSchedule,
    /// Row paddings, computed once ([`TiledSchedule::pads`] runs the bank model).
    pads: (u32, u32),
    right_transposed: bool,
    relu: bool,
}
impl TiledKernel<'_> {
    fn threads(&self) -> u32 {
        (self.t.bm / self.t.tm) * (self.t.bn / self.t.tn)
    }
    fn declarations(&self) -> String {
        let t = self.t;
        let mut text = String::from(COMMON_DECLARATIONS);
        if t.copy == CopyKind::CpAsyncDoubleBuffer {
            text.push_str(CP_ASYNC_DECLARATIONS);
        }
        let _ = writeln!(
            text,
            "@sa = internal addrspace(3) global [{} x i32] undef, align 16",
            t.stages() * t.a_stage_words()
        );
        let _ = writeln!(
            text,
            "@sb = internal addrspace(3) global [{} x i32] undef, align 16",
            t.stages() * t.b_stage_words()
        );
        text
    }
    /// Shared word index of an element of the stage starting at `stage_words` words.
    fn shared_index(
        &self,
        ir: &mut Ir,
        operand: Operand,
        coord: &ElementCoord,
        stage: &str,
    ) -> String {
        let t = self.t;
        let (row_stride, words) = match operand {
            Operand::A => (t.bk + self.pads.0, t.a_stage_words()),
            Operand::B => (t.bn + self.pads.1, t.b_stage_words()),
        };
        let local = match operand {
            Operand::A => {
                let r = ir.mul(&coord.local_major, &row_stride.to_string());
                ir.add(&r, &coord.local_k)
            }
            Operand::B => {
                let r = ir.mul(&coord.local_k, &row_stride.to_string());
                ir.add(&r, &coord.local_major)
            }
        };
        let offset = ir.mul(stage, &words.to_string());
        ir.add(&local, &offset)
    }
    fn shared_pointer(&self, ir: &mut Ir, operand: Operand, index: &str) -> String {
        let array = if operand == Operand::A { "@sa" } else { "@sb" };
        ir.value(
            "sp",
            &format!("getelementptr i32, ptr addrspace(3) {array}, i32 {index}"),
        )
    }
    /// Synchronous staging of the K block at `kbase` into the single stage; returns the new fault key.
    fn stage_sync(&self, ir: &mut Ir, common: &Common, kbase: &str, mut fk: String) -> String {
        let t = self.t;
        let threads = self.threads();
        for operand in [Operand::A, Operand::B] {
            let elements = match operand {
                Operand::A => t.bm * t.bk,
                Operand::B => t.bk * t.bn,
            };
            for it in 0..elements / threads {
                let e = ir.add(&common.tid, &(it * threads).to_string());
                let coord = element_coord(
                    ir,
                    common,
                    operand,
                    self.right_transposed,
                    t.bm,
                    t.bn,
                    t.bk,
                    &e,
                    kbase,
                );
                let tensor = if operand == Operand::A { 0 } else { 1 };
                let bits = guarded_bits(ir, common, tensor, &coord);
                let bad = non_finite_f32(ir, &bits);
                let key = element_key(ir, common, operand, &coord);
                fk = fold_key(ir, &fk, &bad, &key);
                let safe = ir.value("sv", &format!("select i1 {bad}, i32 0, i32 {bits}"));
                let index = self.shared_index(ir, operand, &coord, "0");
                let pointer = self.shared_pointer(ir, operand, &index);
                ir.line(&format!(
                    "store i32 {safe}, ptr addrspace(3) {pointer}, align 4"
                ));
            }
        }
        fk
    }
    /// Issue the `cp.async` copies of the K block at `kbase` into `stage` (an i32 value 0/1).
    fn copy_async(&self, ir: &mut Ir, common: &Common, kbase: &str, stage: &str) {
        let t = self.t;
        let threads = self.threads();
        for operand in [Operand::A, Operand::B] {
            let elements = match operand {
                Operand::A => t.bm * t.bk,
                Operand::B => t.bk * t.bn,
            };
            for it in 0..elements / threads {
                let e = ir.add(&common.tid, &(it * threads).to_string());
                let coord = element_coord(
                    ir,
                    common,
                    operand,
                    self.right_transposed,
                    t.bm,
                    t.bn,
                    t.bk,
                    &e,
                    kbase,
                );
                let tensor = if operand == Operand::A { 0 } else { 1 };
                let index = global_index(ir, common, &coord);
                let wanted = ir.value(
                    "cg",
                    &format!("getelementptr i32, ptr addrspace(1) %b{tensor}, i64 {index}"),
                );
                // A masked-off element is zero-filled by the copy engine (src-size 0) and
                // never read; its pointer is the tensor base, not the out-of-range address.
                let source = ir.value(
                    "cs",
                    &format!(
                        "select i1 {}, ptr addrspace(1) {wanted}, ptr addrspace(1) %b{tensor}",
                        coord.in_range
                    ),
                );
                let size = ir.value("cz", &format!("select i1 {}, i32 4, i32 0", coord.in_range));
                let index = self.shared_index(ir, operand, &coord, stage);
                let pointer = self.shared_pointer(ir, operand, &index);
                ir.line(&format!(
                    "call void @llvm.nvvm.cp.async.ca.shared.global.4.s(ptr addrspace(3) {pointer}, ptr addrspace(1) {source}, i32 {size})"
                ));
            }
        }
    }
    /// After `cp.async.wait_group`, each thread checks the words it copied itself: a NaN or
    /// infinity faults the first consuming output and is replaced by +0.0.
    fn sanitize_async(
        &self,
        ir: &mut Ir,
        common: &Common,
        kbase: &str,
        stage: &str,
        mut fk: String,
    ) -> String {
        let t = self.t;
        let threads = self.threads();
        for operand in [Operand::A, Operand::B] {
            let elements = match operand {
                Operand::A => t.bm * t.bk,
                Operand::B => t.bk * t.bn,
            };
            for it in 0..elements / threads {
                let e = ir.add(&common.tid, &(it * threads).to_string());
                let coord = element_coord(
                    ir,
                    common,
                    operand,
                    self.right_transposed,
                    t.bm,
                    t.bn,
                    t.bk,
                    &e,
                    kbase,
                );
                let index = self.shared_index(ir, operand, &coord, stage);
                let pointer = self.shared_pointer(ir, operand, &index);
                let bits = ir.value(
                    "wb",
                    &format!("load i32, ptr addrspace(3) {pointer}, align 4"),
                );
                let bad = non_finite_f32(ir, &bits);
                let key = element_key(ir, common, operand, &coord);
                fk = fold_key(ir, &fk, &bad, &key);
                let safe = ir.value("sv", &format!("select i1 {bad}, i32 0, i32 {bits}"));
                ir.line(&format!(
                    "store i32 {safe}, ptr addrspace(3) {pointer}, align 4"
                ));
            }
        }
        fk
    }
    fn body(&self) -> String {
        let t = self.t;
        let tx_count = t.bn / t.tn;
        let ty_count = t.bm / t.tm;
        let (sa, sb) = (t.bk + self.pads.0, t.bn + self.pads.1);
        let pipelined = t.copy == CopyKind::CpAsyncDoubleBuffer;
        let mut ir = Ir::new();
        let common = prologue(&mut ir, t.bm, t.bn);
        ir.line(&format!("%tx = and i32 %tid, {}", tx_count - 1));
        ir.line(&format!("%ty = lshr i32 %tid, {}", log2(tx_count)));
        ir.line(&format!("%kplus = add i32 %p1, {}", t.bk - 1));
        ir.line(&format!("%kblocks = lshr i32 %kplus, {}", log2(t.bk)));
        ir.line("%hasloop = icmp ne i32 %kblocks, 0");
        let mut loop_pred = "entry".to_string();
        if pipelined {
            ir.line("br i1 %hasloop, label %pro, label %after");
            ir.label("pro");
            self.copy_async(&mut ir, &common, "0", "0");
            ir.line("call void @llvm.nvvm.cp.async.commit.group()");
            ir.line("br label %loop");
            loop_pred = "pro".into();
        } else {
            ir.line("br i1 %hasloop, label %loop, label %after");
        }
        ir.label("loop");
        ir.line("%kb = phi i32 [ 0, %PRED ], [ %kbnext, %LAST ]");
        ir.line("%fkp = phi i32 [ -1, %PRED ], [ %FKNEXT, %LAST ]");
        for i in 0..t.tm {
            for j in 0..t.tn {
                ir.line(&format!(
                    "%acc{i}_{j} = phi float [ 0.0, %PRED ], [ %ACCNEXT{i}_{j}, %LAST ]"
                ));
            }
        }
        ir.line("%tok = call token @llvm.experimental.convergence.loop() [ \"convergencectrl\"(token %conv) ]");
        ir.line(&format!("%kbase = mul i32 %kb, {}", t.bk));
        let mut fk = "%fkp".to_string();
        let stage = if pipelined {
            ir.line("%stage = and i32 %kb, 1");
            "%stage"
        } else {
            "0"
        };
        if pipelined {
            ir.line("call void @llvm.nvvm.cp.async.wait.group(i32 0)");
            fk = self.sanitize_async(&mut ir, &common, "%kbase", stage, fk);
            ir.barrier("%tok");
            // Prefetch the next K block into the other stage while this one is multiplied.
            ir.line("%kbnext = add i32 %kb, 1");
            ir.line("%more = icmp ult i32 %kbnext, %kblocks");
            ir.line("br i1 %more, label %pf, label %pfj");
            ir.label("pf");
            ir.line(&format!("%nextbase = mul i32 %kbnext, {}", t.bk));
            ir.line("%nstage = xor i32 %stage, 1");
            self.copy_async(&mut ir, &common, "%nextbase", "%nstage");
            ir.line("call void @llvm.nvvm.cp.async.commit.group()");
            ir.line("br label %pfj");
            ir.label("pfj");
        } else {
            fk = self.stage_sync(&mut ir, &common, "%kbase", fk);
            ir.barrier("%tok");
            ir.line("%kbnext = add i32 %kb, 1");
            ir.line("%more = icmp ult i32 %kbnext, %kblocks");
        }
        // Multiply: ordered separate f32 multiply/add in ascending k, no fused operation.
        let stage_a = ir.mul(stage, &t.a_stage_words().to_string());
        let stage_b = ir.mul(stage, &t.b_stage_words().to_string());
        let mut acc: Vec<String> = (0..t.tm * t.tn)
            .map(|n| format!("%acc{}_{}", n / t.tn, n % t.tn))
            .collect();
        for kk in 0..t.bk {
            let mut a = Vec::new();
            for i in 0..t.tm {
                let row = ir.add("%ty", &(i * ty_count).to_string());
                let base = ir.mul(&row, &sa.to_string());
                let local = ir.add(&base, &(kk).to_string());
                let index = ir.add(&local, &stage_a);
                let pointer = ir.value(
                    "ap",
                    &format!("getelementptr i32, ptr addrspace(3) @sa, i32 {index}"),
                );
                let bits = ir.value(
                    "ab",
                    &format!("load i32, ptr addrspace(3) {pointer}, align 4"),
                );
                a.push(ir.value("af", &format!("bitcast i32 {bits} to float")));
            }
            let mut b = Vec::new();
            for j in 0..t.tn {
                let col = ir.add("%tx", &(j * tx_count).to_string());
                let local = ir.add(&col, &(kk * sb).to_string());
                let index = ir.add(&local, &stage_b);
                let pointer = ir.value(
                    "bp",
                    &format!("getelementptr i32, ptr addrspace(3) @sb, i32 {index}"),
                );
                let bits = ir.value(
                    "bb",
                    &format!("load i32, ptr addrspace(3) {pointer}, align 4"),
                );
                b.push(ir.value("bf", &format!("bitcast i32 {bits} to float")));
            }
            for i in 0..t.tm {
                for j in 0..t.tn {
                    let slot = (i * t.tn + j) as usize;
                    let product = ir.value(
                        "mp",
                        &format!("fmul float {}, {}", a[i as usize], b[j as usize]),
                    );
                    acc[slot] = ir.value("ac", &format!("fadd float {}, {product}", acc[slot]));
                }
            }
        }
        if !pipelined {
            ir.barrier("%tok");
        }
        ir.line("br i1 %more, label %loop, label %after");
        let last = ir.block.clone();
        ir.label("after");
        ir.line(&format!(
            "%fkfinal = phi i32 [ -1, %entry ], [ {fk}, %{last} ]"
        ));
        let mut finals = Vec::new();
        for i in 0..t.tm {
            for j in 0..t.tn {
                let slot = (i * t.tn + j) as usize;
                finals.push(ir.value(
                    "af",
                    &format!("phi float [ 0.0, %entry ], [ {}, %{last} ]", acc[slot]),
                ));
            }
        }
        // Resolve the loop header placeholders now that the back-edge values are known.
        ir.text = ir.text.replace("%PRED", &format!("%{loop_pred}"));
        ir.text = ir.text.replace("%LAST", &format!("%{last}"));
        ir.text = ir.text.replace("%FKNEXT", &fk);
        for i in 0..t.tm {
            for j in 0..t.tn {
                let slot = (i * t.tn + j) as usize;
                ir.text = ir.text.replace(&format!("%ACCNEXT{i}_{j}"), &acc[slot]);
            }
        }
        let mut fk = "%fkfinal".to_string();
        for i in 0..t.tm {
            for j in 0..t.tn {
                let value = finals[(i * t.tn + j) as usize].clone();
                let row_local = ir.add("%ty", &(i * ty_count).to_string());
                let col_local = ir.add("%tx", &(j * tx_count).to_string());
                let row = ir.add(&common.rowbase, &row_local);
                let col = ir.add(&common.colbase, &col_local);
                let rv = ir.ult(&row, "%p0");
                let cv = ir.ult(&col, "%p2");
                let valid = ir.value("v", &format!("and i1 {rv}, {cv}"));
                // Finite check on the complete pre-activation sum.
                let bits = ir.value("ob", &format!("bitcast float {value} to i32"));
                let nonfinite = non_finite_f32(&mut ir, &bits);
                let bad = ir.value("bd", &format!("and i1 {nonfinite}, {valid}"));
                let row64 = ir.zext(&row);
                let col64 = ir.zext(&col);
                let k0 = ir.value("k", &format!("add i64 {}, {row64}", common.bzm));
                let k1 = ir.value("k", &format!("mul i64 {k0}, {}", common.n64));
                let k2 = ir.value("k", &format!("add i64 {k1}, {col64}"));
                let key = ir.value("k", &format!("trunc i64 {k2} to i32"));
                fk = fold_key(&mut ir, &fk, &bad, &key);
                let result = if self.relu {
                    let positive = ir.value("rc", &format!("fcmp ogt float {value}, 0.0"));
                    ir.value(
                        "rv",
                        &format!("select i1 {positive}, float {value}, float 0.0"),
                    )
                } else {
                    value
                };
                let (store, skip) = (ir.name("st"), ir.name("sj"));
                ir.line(&format!("br i1 {valid}, label %{store}, label %{skip}"));
                ir.label(&store);
                let o0 = ir.value("o", &format!("add i64 {}, {row64}", common.bzm));
                let o1 = ir.value("o", &format!("mul i64 {o0}, {}", common.n64));
                let o2 = ir.value("o", &format!("add i64 {o1}, {col64}"));
                let pointer = ir.value(
                    "op",
                    &format!("getelementptr float, ptr addrspace(1) %b2, i64 {o2}"),
                );
                ir.line(&format!(
                    "store float {result}, ptr addrspace(1) {pointer}, align 4"
                ));
                ir.line(&format!("br label %{skip}"));
                ir.label(&skip);
            }
        }
        fault_tail(&mut ir, &fk);
        ir.text
    }
}

// ------------------------------------------------------------------ tensor-core kernel

struct MmaKernel<'a> {
    m: &'a MmaSchedule,
    right_transposed: bool,
    relu: bool,
}
impl MmaKernel<'_> {
    fn threads(&self) -> u32 {
        32 * self.m.warps_m * self.m.warps_n
    }
    fn declarations(&self) -> String {
        let mut text = String::from(COMMON_DECLARATIONS);
        text.push_str(match self.m.input {
            MmaInput::F16 => MMA_F16_DECLARATION,
            MmaInput::Bf16 => MMA_BF16_DECLARATION,
        });
        let words = 2 * (self.m.a_stage_words() + self.m.b_stage_words());
        let _ = writeln!(
            text,
            "@sh = internal addrspace(3) global [{words} x i32] undef, align 16"
        );
        text
    }
    /// The panel/swizzle word offset of `(row, k)` inside an operand of `rows` rows, as an
    /// i32 half-word (16-bit) index relative to the operand base.
    fn half_index(&self, ir: &mut Ir, rows: u32, row: &str, k: &str) -> String {
        let panel = ir.lshr(k, 4);
        let panel_base = ir.mul(&panel, &mma_panel_stride(rows).to_string());
        let kk = ir.and(k, "15");
        let pair = ir.lshr(&kk, 1);
        let odd = ir.and(&kk, "1");
        let j = {
            let r = ir.lshr(row, 2);
            ir.and(&r, "7")
        };
        let lo = ir.and(&j, "1");
        let lo4 = ir.shl(&lo, 2);
        let hi = ir.lshr(&j, 1);
        let swizzle = ir.value("sw", &format!("or i32 {lo4}, {hi}"));
        let swizzled = ir.value("sx", &format!("xor i32 {pair}, {swizzle}"));
        let row8 = ir.mul(row, "8");
        let word0 = ir.add(&panel_base, &row8);
        let word = ir.add(&word0, &swizzled);
        let doubled = ir.shl(&word, 1);
        ir.add(&doubled, &odd)
    }
    /// Load the next K block's elements of this thread as raw f32 bits (masked off = 0).
    fn load_regs(
        &self,
        ir: &mut Ir,
        common: &Common,
        kbase: &str,
    ) -> Vec<(Operand, ElementCoord, String)> {
        let m = self.m;
        let threads = self.threads();
        let mut regs = Vec::new();
        for operand in [Operand::A, Operand::B] {
            let elements = match operand {
                Operand::A => m.bm * m.bk,
                Operand::B => m.bk * m.bn,
            };
            for it in 0..elements / threads {
                let e = ir.add(&common.tid, &(it * threads).to_string());
                let coord = element_coord(
                    ir,
                    common,
                    operand,
                    self.right_transposed,
                    m.bm,
                    m.bn,
                    m.bk,
                    &e,
                    kbase,
                );
                let tensor = if operand == Operand::A { 0 } else { 1 };
                let bits = guarded_bits(ir, common, tensor, &coord);
                regs.push((operand, coord, bits));
            }
        }
        regs
    }
    /// Round to the 16-bit type, check range, and store into the stage (`stage` is 0/1 i32 value).
    fn store_regs(
        &self,
        ir: &mut Ir,
        common: &Common,
        regs: &[(Operand, ElementCoord, String)],
        stage: &str,
        mut fk: String,
    ) -> String {
        let m = self.m;
        for (operand, coord, bits) in regs {
            let value = ir.value("xf", &format!("bitcast i32 {bits} to float"));
            let half = match m.input {
                MmaInput::F16 => {
                    let h = ir.value("xh", &format!("fptrunc float {value} to half"));
                    ir.value("xi", &format!("bitcast half {h} to i16"))
                }
                MmaInput::Bf16 => {
                    let h = ir.value("xh", &format!("fptrunc float {value} to bfloat"));
                    ir.value("xi", &format!("bitcast bfloat {h} to i16"))
                }
            };
            let mask = match m.input {
                MmaInput::F16 => 31744,
                MmaInput::Bf16 => 32640,
            };
            let exponent = ir.value("xe", &format!("and i16 {half}, {mask}"));
            let bad = ir.value("xb", &format!("icmp eq i16 {exponent}, {mask}"));
            let key = element_key(ir, common, *operand, coord);
            fk = fold_key(ir, &fk, &bad, &key);
            let safe = ir.value("xs", &format!("select i1 {bad}, i16 0, i16 {half}"));
            let (rows, stage_words, base_words) = match operand {
                Operand::A => (m.bm, m.a_stage_words(), 0),
                Operand::B => (m.bn, m.b_stage_words(), 2 * m.a_stage_words()),
            };
            let index = self.half_index(ir, rows, &coord.local_major, &coord.local_k);
            let stage_offset = ir.mul(stage, &(stage_words * 2).to_string());
            let at = ir.add(&index, &stage_offset);
            let at = ir.add(&at, &(base_words * 2).to_string());
            let pointer = ir.value(
                "xp",
                &format!("getelementptr i16, ptr addrspace(3) @sh, i32 {at}"),
            );
            ir.line(&format!(
                "store i16 {safe}, ptr addrspace(3) {pointer}, align 2"
            ));
        }
        fk
    }
    fn word_pointer(&self, ir: &mut Ir, word: &str) -> String {
        ir.value(
            "wp",
            &format!("getelementptr i32, ptr addrspace(3) @sh, i32 {word}"),
        )
    }
    /// One panel's word of `(row, kpair)` (a 32-bit pair of consecutive K values).
    fn fragment_word(
        &self,
        ir: &mut Ir,
        rows: u32,
        row: &str,
        kpair: &str,
        panel: u32,
        base: &str,
    ) -> String {
        let j = {
            let r = ir.lshr(row, 2);
            ir.and(&r, "7")
        };
        let lo = ir.and(&j, "1");
        let lo4 = ir.shl(&lo, 2);
        let hi = ir.lshr(&j, 1);
        let swizzle = ir.value("sw", &format!("or i32 {lo4}, {hi}"));
        let swizzled = ir.value("sx", &format!("xor i32 {kpair}, {swizzle}"));
        let row8 = ir.mul(row, "8");
        let word0 = ir.add(&row8, &swizzled);
        let word1 = ir.add(&word0, &(panel * mma_panel_stride(rows)).to_string());
        let word = ir.add(&word1, base);
        let pointer = self.word_pointer(ir, &word);
        ir.value(
            "fw",
            &format!("load i32, ptr addrspace(3) {pointer}, align 4"),
        )
    }
    fn body(&self) -> String {
        let m = self.m;
        let (wtm, wtn) = m.warp_tile();
        let (mt, nt) = m.mma_tiles();
        let mut ir = Ir::new();
        let common = prologue(&mut ir, m.bm, m.bn);
        ir.line("%lane = and i32 %tid, 31");
        ir.line("%warp = lshr i32 %tid, 5");
        ir.line(&format!("%wy = lshr i32 %warp, {}", log2(m.warps_n)));
        ir.line(&format!("%wx = and i32 %warp, {}", m.warps_n - 1));
        ir.line("%g = lshr i32 %lane, 2");
        ir.line("%t = and i32 %lane, 3");
        ir.line(&format!("%wyoff = mul i32 %wy, {wtm}"));
        ir.line(&format!("%wxoff = mul i32 %wx, {wtn}"));
        ir.line("%t4 = add i32 %t, 4");
        ir.line(&format!("%kplus = add i32 %p1, {}", m.bk - 1));
        ir.line(&format!("%kblocks = lshr i32 %kplus, {}", log2(m.bk)));
        ir.line("%hasloop = icmp ne i32 %kblocks, 0");
        ir.line("br i1 %hasloop, label %pro, label %after");
        ir.label("pro");
        let regs0 = self.load_regs(&mut ir, &common, "0");
        let fk_pro = self.store_regs(&mut ir, &common, &regs0, "0", "-1".to_string());
        ir.line("br label %loop");
        let pro_block = ir.block.clone();
        ir.label("loop");
        ir.line(&format!(
            "%kb = phi i32 [ 0, %{pro_block} ], [ %kbnext, %LAST ]"
        ));
        ir.line(&format!(
            "%fkp = phi i32 [ {fk_pro}, %{pro_block} ], [ %FKNEXT, %LAST ]"
        ));
        for a in 0..mt {
            for b in 0..nt {
                for r in 0..4 {
                    ir.line(&format!(
                        "%acc{a}_{b}_{r} = phi float [ 0.0, %{pro_block} ], [ %ACCNEXT{a}_{b}_{r}, %LAST ]"
                    ));
                }
            }
        }
        ir.line("%tok = call token @llvm.experimental.convergence.loop() [ \"convergencectrl\"(token %conv) ]");
        // The previous iteration's stores become visible; the block read two iterations ago is free.
        ir.barrier("%tok");
        ir.line("%stage = and i32 %kb, 1");
        ir.line("%nstage = xor i32 %stage, 1");
        ir.line("%kbnext = add i32 %kb, 1");
        ir.line(&format!("%nextbase = mul i32 %kbnext, {}", m.bk));
        ir.line("%more = icmp ult i32 %kbnext, %kblocks");
        // Next block's global loads are in flight in registers during the multiply; beyond the
        // last block every element is masked off and contributes zero.
        let regs = self.load_regs(&mut ir, &common, "%nextbase");
        let a_stage_base = ir.mul("%stage", &m.a_stage_words().to_string());
        let b_stage_base = {
            let s = ir.mul("%stage", &m.b_stage_words().to_string());
            ir.add(&s, &(2 * m.a_stage_words()).to_string())
        };
        let mut acc: Vec<String> = Vec::new();
        for a in 0..mt {
            for b in 0..nt {
                for r in 0..4 {
                    acc.push(format!("%acc{a}_{b}_{r}"));
                }
            }
        }
        for panel in 0..m.bk / 16 {
            let mut a_frag: Vec<[String; 4]> = Vec::new();
            for tile in 0..mt {
                let row0 = {
                    let r = ir.add("%wyoff", &(tile * 16).to_string());
                    ir.add(&r, "%g")
                };
                let row1 = ir.add(&row0, "8");
                a_frag.push([
                    self.fragment_word(&mut ir, m.bm, &row0, "%t", panel, &a_stage_base),
                    self.fragment_word(&mut ir, m.bm, &row1, "%t", panel, &a_stage_base),
                    self.fragment_word(&mut ir, m.bm, &row0, "%t4", panel, &a_stage_base),
                    self.fragment_word(&mut ir, m.bm, &row1, "%t4", panel, &a_stage_base),
                ]);
            }
            let mut b_frag: Vec<[String; 2]> = Vec::new();
            for tile in 0..nt {
                let row = {
                    let r = ir.add("%wxoff", &(tile * 8).to_string());
                    ir.add(&r, "%g")
                };
                b_frag.push([
                    self.fragment_word(&mut ir, m.bn, &row, "%t", panel, &b_stage_base),
                    self.fragment_word(&mut ir, m.bn, &row, "%t4", panel, &b_stage_base),
                ]);
            }
            for a in 0..mt {
                for b in 0..nt {
                    let slot = ((a * nt + b) * 4) as usize;
                    let c: Vec<String> = acc[slot..slot + 4].to_vec();
                    let call = match m.input {
                        MmaInput::F16 => {
                            let half = |v: &String, ir: &mut Ir| {
                                ir.value("hv", &format!("bitcast i32 {v} to <2 x half>"))
                            };
                            let af = a_frag[a as usize]
                                .iter()
                                .map(|v| half(v, &mut ir))
                                .collect::<Vec<_>>();
                            let bf = b_frag[b as usize]
                                .iter()
                                .map(|v| half(v, &mut ir))
                                .collect::<Vec<_>>();
                            format!(
                                "call {{ float, float, float, float }} @llvm.nvvm.mma.m16n8k16.row.col.f32.f32(<2 x half> {}, <2 x half> {}, <2 x half> {}, <2 x half> {}, <2 x half> {}, <2 x half> {}, float {}, float {}, float {}, float {}) [ \"convergencectrl\"(token %tok) ]",
                                af[0], af[1], af[2], af[3], bf[0], bf[1], c[0], c[1], c[2], c[3]
                            )
                        }
                        MmaInput::Bf16 => {
                            let af = &a_frag[a as usize];
                            let bf = &b_frag[b as usize];
                            format!(
                                "call {{ float, float, float, float }} @llvm.nvvm.mma.m16n8k16.row.col.bf16(i32 {}, i32 {}, i32 {}, i32 {}, i32 {}, i32 {}, float {}, float {}, float {}, float {}) [ \"convergencectrl\"(token %tok) ]",
                                af[0], af[1], af[2], af[3], bf[0], bf[1], c[0], c[1], c[2], c[3]
                            )
                        }
                    };
                    let result = ir.value("mr", &call);
                    for r in 0..4 {
                        acc[slot + r] = ir.value(
                            "ma",
                            &format!("extractvalue {{ float, float, float, float }} {result}, {r}"),
                        );
                    }
                }
            }
        }
        // Stage the next K block (convert, range check, swizzled panel store) into the other
        // buffer; the barrier at the top of the next iteration publishes it.
        let fk_loop = self.store_regs(&mut ir, &common, &regs, "%nstage", "%fkp".to_string());
        ir.line("br i1 %more, label %loop, label %after");
        let last = ir.block.clone();
        ir.label("after");
        ir.line(&format!(
            "%fkfinal = phi i32 [ -1, %entry ], [ {fk_loop}, %{last} ]"
        ));
        let mut finals = Vec::new();
        for (index, value) in acc.iter().enumerate() {
            let _ = index;
            finals.push(ir.value(
                "af",
                &format!("phi float [ 0.0, %entry ], [ {value}, %{last} ]"),
            ));
        }
        ir.text = ir.text.replace("%LAST", &format!("%{last}"));
        ir.text = ir.text.replace("%FKNEXT", &fk_loop);
        for (index, value) in acc.iter().enumerate() {
            let (a, b, r) = (
                index as u32 / (nt * 4),
                (index as u32 / 4) % nt,
                index as u32 % 4,
            );
            ir.text = ir.text.replace(&format!("%ACCNEXT{a}_{b}_{r}"), value);
        }
        let mut fk = "%fkfinal".to_string();
        for a in 0..mt {
            for b in 0..nt {
                for r in 0..4u32 {
                    let value = finals[((a * nt + b) * 4 + r) as usize].clone();
                    let (half, element) = (r / 2, r % 2);
                    let row_local = {
                        let x = ir.add("%wyoff", &(a * 16 + half * 8).to_string());
                        ir.add(&x, "%g")
                    };
                    let col_local = {
                        let x = ir.add("%wxoff", &(b * 8 + element).to_string());
                        let t2 = ir.shl("%t", 1);
                        ir.add(&x, &t2)
                    };
                    let row = ir.add(&common.rowbase, &row_local);
                    let col = ir.add(&common.colbase, &col_local);
                    let rv = ir.ult(&row, "%p0");
                    let cv = ir.ult(&col, "%p2");
                    let valid = ir.value("v", &format!("and i1 {rv}, {cv}"));
                    let bits = ir.value("ob", &format!("bitcast float {value} to i32"));
                    let nonfinite = non_finite_f32(&mut ir, &bits);
                    let bad = ir.value("bd", &format!("and i1 {nonfinite}, {valid}"));
                    let row64 = ir.zext(&row);
                    let col64 = ir.zext(&col);
                    let k0 = ir.value("k", &format!("add i64 {}, {row64}", common.bzm));
                    let k1 = ir.value("k", &format!("mul i64 {k0}, {}", common.n64));
                    let k2 = ir.value("k", &format!("add i64 {k1}, {col64}"));
                    let key = ir.value("k", &format!("trunc i64 {k2} to i32"));
                    fk = fold_key(&mut ir, &fk, &bad, &key);
                    let result = if self.relu {
                        let positive = ir.value("rc", &format!("fcmp ogt float {value}, 0.0"));
                        ir.value(
                            "rv",
                            &format!("select i1 {positive}, float {value}, float 0.0"),
                        )
                    } else {
                        value
                    };
                    let (store, skip) = (ir.name("st"), ir.name("sj"));
                    ir.line(&format!("br i1 {valid}, label %{store}, label %{skip}"));
                    ir.label(&store);
                    let pointer = ir.value(
                        "op",
                        &format!("getelementptr float, ptr addrspace(1) %b2, i64 {k2}"),
                    );
                    ir.line(&format!(
                        "store float {result}, ptr addrspace(1) {pointer}, align 4"
                    ));
                    ir.line(&format!("br label %{skip}"));
                    ir.label(&skip);
                }
            }
        }
        fault_tail(&mut ir, &fk);
        ir.text
    }
}

// ------------------------------------------------------------------ entry point

/// Lower a verified tile program under `schedule`. The baseline schedule is the unchanged
/// `gpu_tile_nvptx` kernel. Any other schedule is checked against the target first: a
/// capability or geometry failure is E0517 and nothing is substituted. A program that is not
/// canonical (`A[M,K]`, `B[K,N]` or `B[N,K]`, in that tensor order) is refused for optimized
/// schedules; the baseline still lowers it.
pub fn lower_scheduled(
    tile: &CheckedTile,
    schedule: &Schedule,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    if *schedule == Schedule::Baseline8x8 {
        return gpu_tile_nvptx::lower_ir(tile, architecture);
    }
    let caps = TargetCaps::for_architecture(architecture);
    schedule.check(&caps)?;
    let program = tile.program();
    let canonical_a = program.tensors[0].axes == [Axis::M, Axis::K];
    let right = program.tensors[1].axes;
    if !canonical_a || ![[Axis::K, Axis::N], [Axis::N, Axis::K]].contains(&right) {
        return Err(refuse(
            "optimized schedules need tensors A[M,K], B[K,N] or B[N,K] in that order",
        ));
    }
    let right_transposed = right == [Axis::N, Axis::K];
    let Some(plan) = tile.plan() else {
        // Empty output: nothing to launch under any schedule.
        return gpu_tile_nvptx::lower_ir(tile, architecture);
    };
    let _ = plan;
    let shape = program.shape;
    let [a_elements, b_elements, c_elements] = shape.elements()?;
    let (bm, bn) = schedule.tile();
    let (grid_x, grid_y) = (
        u64::from(shape.n).div_ceil(u64::from(bn)),
        u64::from(shape.m).div_ceil(u64::from(bm)),
    );
    let (Ok(grid_x), Ok(grid_y)) = (u32::try_from(grid_x), u32::try_from(grid_y)) else {
        return Err(refuse("scheduled grid exceeds 32-bit extents"));
    };
    let (declarations, body, threads, numeric) = match schedule {
        Schedule::Baseline8x8 => unreachable!("handled above"),
        Schedule::Tiled(t) => {
            let kernel = TiledKernel {
                t,
                pads: t.pads(),
                right_transposed,
                relu: tile.has_relu(),
            };
            (
                kernel.declarations(),
                kernel.body(),
                kernel.threads(),
                t_numeric(),
            )
        }
        Schedule::Mma(m) => {
            let kernel = MmaKernel {
                m,
                right_transposed,
                relu: tile.has_relu(),
            };
            (
                kernel.declarations(),
                kernel.body(),
                kernel.threads(),
                m.input.mode().as_str(),
            )
        }
    };
    let schedule_id = schedule.id();
    let identity = format!("{}|{schedule_id}", tile.structure_identity());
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
                "khan_native_tile_matmul_{}_{}",
                &tile.structure_identity()[..16],
                schedule_id.replace('-', "_")
            ),
            declarations: &declarations,
            body,
            bindings,
            scalars: vec![GpuType::U32; 3],
            workgroup_size: threads,
            convergent: true,
            identity: identity.as_bytes().to_vec(),
            variant: Some(gpu::NativeVariant {
                class: schedule.class(),
                schedule: &schedule_id,
                numeric,
            }),
        },
        &NvptxOptions { architecture },
    )?;
    let resource = |role, elements: u64| Resource {
        role,
        element: GpuType::F32,
        elements: elements as u32,
    };
    Ok(NativeProgram::from_parts(ProgramParts {
        family: Family::Matmul,
        architecture,
        inputs: 2,
        resources: vec![
            resource(ResourceRole::Input, a_elements),
            resource(ResourceRole::Input, b_elements),
            resource(ResourceRole::Output, c_elements),
        ],
        passes: vec![Pass {
            kernel: 0,
            grid: [grid_x, grid_y, shape.batch],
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
        source_sha256: identity,
        origin: None,
    }))
}

/// Lower a checked tile source under `schedule`. The kernels are those of
/// [`lower_scheduled`]; the program additionally carries the Khan source witness (exact
/// bytes and the matmul word's span) for the private native-program debug profile.
pub fn lower_scheduled_source(
    source: &crate::gpu_tile::CheckedSource,
    schedule: &Schedule,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    Ok(lower_scheduled(source.tile(), schedule, architecture)?
        .with_origin(gpu_tile_nvptx::source_origin(source)?))
}
fn t_numeric() -> &'static str {
    crate::gpu_tile_sched::NumericMode::ExactF32.as_str()
}
