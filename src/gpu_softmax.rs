//! Row softmax with the Proposed `exp-neg-approx-0` numeric contract (P004-T05, K006-AC03).
//!
//! `y[r][c] = exp(x[r][c] - max_c x[r][c]) / sum_c exp(...)` over a dense row-major f32 tensor of
//! `rows x cols` (a batched or higher-rank softmax over its last axis is the same program over
//! the flattened rows). Everything below is **Proposed, pending owner/ADR review**; the exact
//! rules are recorded in `docs/spec/gpu.md` ("P004-T05 softmax"). The contract is bit-exact, so
//! the CPU [`evaluate`] below is not a tolerance oracle but the definition the native kernel must
//! equal bit for bit:
//!
//! * one 256-lane workgroup per row; lane `l` visits columns `l, l+256, ...` in ascending order;
//! * the row maximum is exact (order independent); a non-finite input element is replaced by
//!   `+0.0` and faults (it never contributes its own value);
//! * `t = x - max` is a separate f32 subtraction; a non-finite `t` (|x| beyond half the f32
//!   range) faults and is replaced by `+0.0`;
//! * `exp-neg-approx-0(t)`: `+0.0` for `t < -80`, else `n = floor(t*log2e + 0.5)`,
//!   `r = (t - n*C1) - n*C2`, a degree-7 Horner polynomial of coefficients `1/j!` rounded to f32,
//!   times the exact `2^n`, all with separate multiply/add and no fused operation;
//! * each lane sums its terms from `+0.0` in ascending column order; the 256 partial sums are
//!   combined by the fixed tree `p[i] += p[i+s]` for `s = 128, 64, ..., 1`;
//! * the output is the IEEE f32 quotient `exp / sum`; the sum is at least 1 (the maximum
//!   contributes `exp(0) = 1`) and at most `cols`, so it is always finite and positive;
//! * the fault word is the minimum linear index of any faulting element; the run fails with
//!   `ErrorKind::Numeric` and the output is invalid. Empty `rows` or `cols` dispatch nothing.
//!
//! The kernel is lowered, like the other native programs, to one real llc/ptxas cubin: 19
//! `bar.sync` (all lanes reach every barrier, no early exit), shared memory of 1 KiB, no atomics
//! on the fault-free path.
use crate::gpu::{self, Access, GpuType, NvidiaArchitecture, NvptxBinding, NvptxOptions, Scalar};
use crate::gpu_native_collective::{
    Family, FaultClass, NativeProgram, Pass, ProgramParts, Resource, ResourceRole,
};
use crate::gpu_tile_plan::MAX_ELEMENTS;
use crate::source::{Diagnostic, Span};
use std::fmt::Write;

/// Lanes per row.
pub const LANES: u32 = 256;
pub const CUTOFF: f32 = -80.0;
pub const LOG2E: f32 = std::f32::consts::LOG2_E;
pub const C1: f32 = 0.693_145_75;
pub const C2: f32 = 1.428_606_8e-6;
pub const IDENTITY: &str = "gpu-softmax-exp-neg-approx-0-w256-v1";

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0519", message, Span::default())
}

/// `1/j!` for `j = 0..=7`, each rounded once from the exact rational to the nearest f32.
pub fn coefficients() -> [f32; 8] {
    const FACTORIAL: [f64; 8] = [1.0, 1.0, 2.0, 6.0, 24.0, 120.0, 720.0, 5040.0];
    std::array::from_fn(|j| (1.0f64 / FACTORIAL[j]) as f32)
}

/// The CPU definition of `exp-neg-approx-0`; `t` must be finite.
pub fn exp_neg_approx_0(t: f32) -> f32 {
    if t < CUTOFF {
        return 0.0;
    }
    let product = t * LOG2E;
    let n = (product + 0.5).floor();
    let reduced = (t - n * C1) - n * C2;
    let c = coefficients();
    let mut p = c[7];
    for j in (0..7).rev() {
        let multiplied = p * reduced;
        p = multiplied + c[j];
    }
    let scale = f32::from_bits(((n as i32 + 127) as u32) << 23);
    p * scale
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftmaxShape {
    pub rows: u32,
    pub cols: u32,
}
impl SoftmaxShape {
    pub fn elements(&self) -> Result<u64, Diagnostic> {
        let n = u64::from(self.rows) * u64::from(self.cols);
        if n > MAX_ELEMENTS {
            return Err(error("softmax tensor element count exceeds the target cap"));
        }
        Ok(n)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SoftmaxFault {
    /// Minimum linear index of a faulting element.
    Fault { index: u32 },
}

/// The reference execution in the device's exact order. On a fault nothing is written.
pub fn evaluate(
    shape: SoftmaxShape,
    input: &[f32],
    output: &mut [f32],
) -> Result<(), SoftmaxFault> {
    let n = shape.elements().expect("checked shape") as usize;
    assert!(input.len() == n && output.len() == n);
    let (rows, cols) = (shape.rows as usize, shape.cols as usize);
    let mut fault: Option<u32> = None;
    let mut result = vec![0.0f32; n];
    let note = |index: usize, fault: &mut Option<u32>| {
        *fault = Some(fault.map_or(index as u32, |f| f.min(index as u32)));
    };
    for r in 0..rows {
        let row = &input[r * cols..(r + 1) * cols];
        let value = |c: usize| if row[c].is_finite() { row[c] } else { 0.0 };
        for (c, v) in row.iter().enumerate() {
            if !v.is_finite() {
                note(r * cols + c, &mut fault);
            }
        }
        let max = (0..cols).map(value).fold(f32::NEG_INFINITY, f32::max);
        let term = |c: usize, fault: &mut Option<u32>| -> f32 {
            let t = value(c) - max;
            if !t.is_finite() {
                note(r * cols + c, fault);
                return exp_neg_approx_0(0.0);
            }
            exp_neg_approx_0(t)
        };
        let lanes = LANES as usize;
        let mut partial = vec![0.0f32; lanes];
        for (lane, slot) in partial.iter_mut().enumerate() {
            let mut acc = 0.0f32;
            let mut c = lane;
            while c < cols {
                acc += term(c, &mut fault);
                c += lanes;
            }
            *slot = acc;
        }
        let mut s = lanes / 2;
        while s >= 1 {
            for i in 0..s {
                partial[i] += partial[i + s];
            }
            s /= 2;
        }
        let total = partial[0];
        for c in 0..cols {
            let t = value(c) - max;
            let t = if t.is_finite() { t } else { 0.0 };
            result[r * cols + c] = exp_neg_approx_0(t) / total;
        }
    }
    match fault {
        Some(index) => Err(SoftmaxFault::Fault { index }),
        None => {
            output.copy_from_slice(&result);
            Ok(())
        }
    }
}

// ------------------------------------------------------------------ NVPTX lowering

const DECLARATIONS: &str = "declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare token @llvm.experimental.convergence.entry()\ndeclare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)\ndeclare float @llvm.floor.f32(float)\n@sm = internal addrspace(3) global [256 x float] undef, align 4\n";

fn hex(value: f32) -> String {
    format!("0x{:016X}", f64::from(value).to_bits())
}

struct Ir {
    text: String,
    counter: u32,
}
impl Ir {
    fn line(&mut self, text: &str) {
        self.text.push_str("  ");
        self.text.push_str(text);
        self.text.push('\n');
    }
    fn label(&mut self, label: &str) {
        let _ = writeln!(self.text, "{label}:");
    }
    fn v(&mut self, prefix: &str, rhs: &str) -> String {
        self.counter += 1;
        let name = format!("%{prefix}{}", self.counter);
        self.line(&format!("{name} = {rhs}"));
        name
    }
    fn barrier(&mut self) {
        self.line("call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %conv) ]");
    }
}

/// `exp-neg-approx-0(t)` for a finite `t`, as straight-line IR; returns the result value.
fn emit_exp(ir: &mut Ir, t: &str) -> String {
    let c = coefficients();
    let cutoff = ir.v("lt", &format!("fcmp olt float {t}, {}", hex(CUTOFF)));
    let product = ir.v("ep", &format!("fmul float {t}, {}", hex(LOG2E)));
    let shifted = ir.v("es", &format!("fadd float {product}, {}", hex(0.5)));
    let n = ir.v(
        "nf",
        &format!("call float @llvm.floor.f32(float {shifted})"),
    );
    // Clamp only so the integer conversion of a cut-off lane is defined; its result is unused.
    let safe = ir.v("ns", &format!("select i1 {cutoff}, float 0.0, float {n}"));
    let ni = ir.v("ni", &format!("fptosi float {safe} to i32"));
    let nm1 = ir.v("m1", &format!("fmul float {safe}, {}", hex(C1)));
    let r1 = ir.v("r1", &format!("fsub float {t}, {nm1}"));
    let nm2 = ir.v("m2", &format!("fmul float {safe}, {}", hex(C2)));
    let reduced = ir.v("rr", &format!("fsub float {r1}, {nm2}"));
    let mut p = hex(c[7]);
    for j in (0..7).rev() {
        let m = ir.v("hm", &format!("fmul float {p}, {reduced}"));
        p = ir.v("ha", &format!("fadd float {m}, {}", hex(c[j])));
    }
    let biased = ir.v("eb", &format!("add i32 {ni}, 127"));
    let shifted_bits = ir.v("ex", &format!("shl i32 {biased}, 23"));
    let scale = ir.v("sc", &format!("bitcast i32 {shifted_bits} to float"));
    let value = ir.v("ev", &format!("fmul float {p}, {scale}"));
    ir.v(
        "er",
        &format!("select i1 {cutoff}, float 0.0, float {value}"),
    )
}
fn non_finite(ir: &mut Ir, bits: &str) -> String {
    let e = ir.v("ne", &format!("and i32 {bits}, 2139095040"));
    ir.v("nn", &format!("icmp eq i32 {e}, 2139095040"))
}
fn fault(ir: &mut Ir, bad: &str, index32: &str, id: &str) {
    ir.line(&format!("br i1 {bad}, label %fl{id}, label %fj{id}"));
    ir.label(&format!("fl{id}"));
    ir.line(&format!(
        "%fo{id} = atomicrmw umin ptr addrspace(1) %fault, i32 {index32} monotonic, align 4"
    ));
    ir.line(&format!("br label %fj{id}"));
    ir.label(&format!("fj{id}"));
}

fn kernel_body() -> String {
    let mut ir = Ir {
        text: String::new(),
        counter: 0,
    };
    ir.line("%conv = call token @llvm.experimental.convergence.entry()");
    ir.line("%tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()");
    ir.line("%row = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()");
    ir.line("%row64 = zext i32 %row to i64");
    ir.line("%cols64 = zext i32 %p1 to i64");
    ir.line("%base = mul i64 %row64, %cols64");
    ir.line("%smp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %tid");
    // Pass A: lane maximum over finite values; a non-finite input faults (replaced by +0.0).
    ir.line("br label %La");
    ir.label("La");
    ir.line("%ac = phi i32 [ %tid, %entry ], [ %acn, %La2 ]");
    ir.line("%am = phi float [ 0xFFF0000000000000, %entry ], [ %amn, %La2 ]");
    ir.line("%ago = icmp ult i32 %ac, %p1");
    ir.line("br i1 %ago, label %La1, label %Ladone");
    ir.label("La1");
    ir.line("%ac64 = zext i32 %ac to i64");
    ir.line("%ai = add i64 %base, %ac64");
    ir.line("%ap = getelementptr i32, ptr addrspace(1) %b0, i64 %ai");
    ir.line("%ab = load i32, ptr addrspace(1) %ap, align 4");
    let bad = non_finite(&mut ir, "%ab");
    ir.line("%ai32 = trunc i64 %ai to i32");
    fault(&mut ir, &bad, "%ai32", "a");
    ir.line(&format!("%asb = select i1 {bad}, i32 0, i32 %ab"));
    ir.line("%av = bitcast i32 %asb to float");
    ir.line("%agt = fcmp ogt float %av, %am");
    ir.line("%amn = select i1 %agt, float %av, float %am");
    ir.line("br label %La2");
    ir.label("La2");
    ir.line("%acn = add i32 %ac, 256");
    ir.line("br label %La");
    ir.label("Ladone");
    ir.line("store float %am, ptr addrspace(3) %smp, align 4");
    ir.barrier();
    let mut s = 128;
    while s >= 1 {
        let id = s.to_string();
        ir.line(&format!("%mc{id} = icmp ult i32 %tid, {s}"));
        ir.line(&format!("br i1 %mc{id}, label %mt{id}, label %mj{id}"));
        ir.label(&format!("mt{id}"));
        ir.line(&format!("%mo{id} = add i32 %tid, {s}"));
        ir.line(&format!(
            "%mq{id} = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %mo{id}"
        ));
        ir.line(&format!(
            "%mx{id} = load float, ptr addrspace(3) %mq{id}, align 4"
        ));
        ir.line(&format!(
            "%my{id} = load float, ptr addrspace(3) %smp, align 4"
        ));
        ir.line(&format!("%mg{id} = fcmp ogt float %mx{id}, %my{id}"));
        ir.line(&format!(
            "%mn{id} = select i1 %mg{id}, float %mx{id}, float %my{id}"
        ));
        ir.line(&format!(
            "store float %mn{id}, ptr addrspace(3) %smp, align 4"
        ));
        ir.line(&format!("br label %mj{id}"));
        ir.label(&format!("mj{id}"));
        ir.barrier();
        s /= 2;
    }
    ir.line("%rmp = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 0");
    ir.line("%rowmax = load float, ptr addrspace(3) %rmp, align 4");
    ir.barrier();
    // Pass B: lane sums in ascending column order; a non-finite difference faults.
    ir.line("br label %Lb");
    ir.label("Lb");
    ir.line("%bc = phi i32 [ %tid, %mj1 ], [ %bcn, %Lb2 ]");
    ir.line("%bs = phi float [ 0.0, %mj1 ], [ %bsn, %Lb2 ]");
    ir.line("%bgo = icmp ult i32 %bc, %p1");
    ir.line("br i1 %bgo, label %Lb1, label %Lbdone");
    ir.label("Lb1");
    ir.line("%bc64 = zext i32 %bc to i64");
    ir.line("%bi = add i64 %base, %bc64");
    ir.line("%bp = getelementptr i32, ptr addrspace(1) %b0, i64 %bi");
    ir.line("%bb = load i32, ptr addrspace(1) %bp, align 4");
    let bad_in = non_finite(&mut ir, "%bb");
    ir.line(&format!("%bsb = select i1 {bad_in}, i32 0, i32 %bb"));
    ir.line("%bv = bitcast i32 %bsb to float");
    ir.line("%bt = fsub float %bv, %rowmax");
    ir.line("%btb = bitcast float %bt to i32");
    let bad_t = non_finite(&mut ir, "%btb");
    ir.line("%bi32 = trunc i64 %bi to i32");
    fault(&mut ir, &bad_t, "%bi32", "b");
    ir.line(&format!("%bts = select i1 {bad_t}, float 0.0, float %bt"));
    let e = emit_exp(&mut ir, "%bts");
    ir.line(&format!("%bsn = fadd float %bs, {e}"));
    ir.line("br label %Lb2");
    ir.label("Lb2");
    ir.line("%bcn = add i32 %bc, 256");
    ir.line("br label %Lb");
    ir.label("Lbdone");
    ir.line("store float %bs, ptr addrspace(3) %smp, align 4");
    ir.barrier();
    let mut s = 128;
    while s >= 1 {
        let id = s.to_string();
        ir.line(&format!("%sc{id} = icmp ult i32 %tid, {s}"));
        ir.line(&format!("br i1 %sc{id}, label %st{id}, label %sj{id}"));
        ir.label(&format!("st{id}"));
        ir.line(&format!("%so{id} = add i32 %tid, {s}"));
        ir.line(&format!(
            "%sq{id} = getelementptr [256 x float], ptr addrspace(3) @sm, i32 0, i32 %so{id}"
        ));
        ir.line(&format!(
            "%sx{id} = load float, ptr addrspace(3) %sq{id}, align 4"
        ));
        ir.line(&format!(
            "%sy{id} = load float, ptr addrspace(3) %smp, align 4"
        ));
        ir.line(&format!("%sn{id} = fadd float %sy{id}, %sx{id}"));
        ir.line(&format!(
            "store float %sn{id}, ptr addrspace(3) %smp, align 4"
        ));
        ir.line(&format!("br label %sj{id}"));
        ir.label(&format!("sj{id}"));
        ir.barrier();
        s /= 2;
    }
    ir.line("%total = load float, ptr addrspace(3) %rmp, align 4");
    // Pass C: normalize.
    ir.line("br label %Lc");
    ir.label("Lc");
    ir.line("%cc = phi i32 [ %tid, %sj1 ], [ %ccn, %Lc2 ]");
    ir.line("%cgo = icmp ult i32 %cc, %p1");
    ir.line("br i1 %cgo, label %Lc1, label %Lcdone");
    ir.label("Lc1");
    ir.line("%cc64 = zext i32 %cc to i64");
    ir.line("%ci = add i64 %base, %cc64");
    ir.line("%cp = getelementptr i32, ptr addrspace(1) %b0, i64 %ci");
    ir.line("%cb = load i32, ptr addrspace(1) %cp, align 4");
    let bad_c = non_finite(&mut ir, "%cb");
    ir.line(&format!("%csb = select i1 {bad_c}, i32 0, i32 %cb"));
    ir.line("%cv = bitcast i32 %csb to float");
    ir.line("%ct = fsub float %cv, %rowmax");
    ir.line("%ctb = bitcast float %ct to i32");
    let bad_ct = non_finite(&mut ir, "%ctb");
    ir.line(&format!("%cts = select i1 {bad_ct}, float 0.0, float %ct"));
    let e = emit_exp(&mut ir, "%cts");
    ir.line(&format!("%cq = fdiv float {e}, %total"));
    ir.line("%co = getelementptr float, ptr addrspace(1) %b1, i64 %ci");
    ir.line("store float %cq, ptr addrspace(1) %co, align 4");
    ir.line("br label %Lc2");
    ir.label("Lc2");
    ir.line("%ccn = add i32 %cc, 256");
    ir.line("br label %Lc");
    ir.label("Lcdone");
    ir.line("ret void");
    ir.text
}

/// Lower a softmax over `rows x cols` to one native program. Extents are launch scalars, so the
/// kernel image is shape independent; an empty tensor dispatches nothing.
pub fn lower(
    shape: SoftmaxShape,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    let elements = shape.elements()?;
    let resources = vec![
        Resource {
            role: ResourceRole::Input,
            element: GpuType::F32,
            elements: elements as u32,
        },
        Resource {
            role: ResourceRole::Output,
            element: GpuType::F32,
            elements: elements as u32,
        },
    ];
    if shape.rows == 0 || shape.cols == 0 {
        return Ok(NativeProgram::from_parts(ProgramParts {
            family: Family::Softmax,
            architecture,
            inputs: 1,
            resources,
            passes: vec![],
            kernels: vec![],
            fault: None,
            source_sha256: IDENTITY.into(),
            origin: None,
        }));
    }
    let binding = |name: &str, access| NvptxBinding {
        name: name.into(),
        element: GpuType::F32,
        access,
        atomic: false,
    };
    let kernel = gpu::assemble_native_pass(
        gpu::NativePassSpec {
            family: "softmax-f32-rows",
            entry: "khan_native_softmax_f32_w256".into(),
            declarations: DECLARATIONS,
            body: kernel_body(),
            bindings: vec![binding("x", Access::Read), binding("y", Access::InOut)],
            scalars: vec![GpuType::U32; 2],
            workgroup_size: LANES,
            convergent: true,
            identity: IDENTITY.as_bytes().to_vec(),
            variant: None,
        },
        &NvptxOptions { architecture },
    )?;
    Ok(NativeProgram::from_parts(ProgramParts {
        family: Family::Softmax,
        architecture,
        inputs: 1,
        resources,
        passes: vec![Pass {
            kernel: 0,
            grid: [shape.rows, 1, 1],
            logical_length: elements as u32,
            bindings: vec![0, 1],
            scalars: vec![Scalar::U32(shape.rows), Scalar::U32(shape.cols)],
        }],
        kernels: vec![kernel],
        fault: Some((FaultClass::NonFinite, elements as u32)),
        source_sha256: IDENTITY.into(),
        origin: None,
    }))
}
