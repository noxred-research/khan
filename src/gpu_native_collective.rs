//! Native NVPTX/cubin targets for the whole-tensor collective programs.
//!
//! Every pass is one fixed kernel emitted through the same assembler, pinned
//! `llc`, pinned `ptxas` and cubin validation as elementwise kernels. A program is
//! sealed: only `from_*` constructors consume a checked source witness, and only
//! `compile` runs the real tools. Nothing here edits emitted LLVM/PTX text to
//! recover legality, and no pass falls back to CPU execution.
use crate::gpu::{
    self, Access, BindingDescriptor, CompiledCubinArtifact, GpuType, LaunchLimits,
    NvidiaArchitecture, NvptxArtifact, NvptxBinding, NvptxOptions, Scalar,
};
use crate::gpu_collective_dag::{self as dag, PassKind};
use crate::gpu_collective_source;
use crate::gpu_histogram;
use crate::gpu_transpose;
use crate::source::{Diagnostic, Span};
use std::path::Path;

pub const WORKGROUP: u32 = 64;
const SREGS: &str = "declare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\n";
/// Convergence-control entry token and the workgroup barrier. Every barrier call
/// binds the entry token; the kernels contain no loops, early exits or branches that
/// skip a barrier, so the token is the one convergence instance of the whole kernel.
const BARRIERS: &str = "declare token @llvm.experimental.convergence.entry()\ndeclare void @llvm.nvvm.barrier.cta.sync.aligned.all(i32)\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Histogram,
    Reduce,
    Scan,
    Transpose,
    Matmul,
    Softmax,
}
impl Family {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Histogram => "histogram",
            Self::Reduce => "reduce",
            Self::Scan => "scan",
            Self::Transpose => "transpose",
            Self::Matmul => "matmul",
            Self::Softmax => "softmax",
        }
    }
}
/// How a nonsentinel fault word is decoded; the key is always a logical index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultClass {
    IndexOutOfBounds,
    /// A transpose source element was NaN or infinite; the key is its source-linear index.
    NonFinite,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceRole {
    Input,
    Output,
    Scratch,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub role: ResourceRole,
    pub element: GpuType,
    pub elements: u32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    /// Index into [`NativeProgram::kernels`].
    pub kernel: usize,
    pub grid: [u32; 3],
    pub logical_length: u32,
    /// Resource ids, in the kernel's declared binding order.
    pub bindings: Vec<u32>,
    pub scalars: Vec<Scalar>,
}
/// Sealed multi-pass program. The leading `inputs` resources (one for every family except
/// matmul) are the caller's read-only inputs, the next is the caller's initialized output,
/// and later resources are private scratch.
#[derive(Clone, Debug)]
pub struct NativeProgram {
    family: Family,
    architecture: NvidiaArchitecture,
    inputs: usize,
    resources: Vec<Resource>,
    passes: Vec<Pass>,
    kernels: Vec<NvptxArtifact>,
    fault: Option<(FaultClass, u32)>,
    source_sha256: String,
    origin: Option<gpu::NativeKhanOrigin>,
    debug: bool,
}
impl NativeProgram {
    pub fn family(&self) -> Family {
        self.family
    }
    pub fn architecture(&self) -> NvidiaArchitecture {
        self.architecture
    }
    pub fn resources(&self) -> &[Resource] {
        &self.resources
    }
    /// Number of leading read-only input resources.
    pub fn inputs(&self) -> usize {
        self.inputs
    }
    /// Assemble a sealed program from lowering output. Only crate lowerings call this.
    pub(crate) fn from_parts(parts: ProgramParts) -> Self {
        Self {
            family: parts.family,
            architecture: parts.architecture,
            inputs: parts.inputs,
            resources: parts.resources,
            passes: parts.passes,
            kernels: parts.kernels,
            fault: parts.fault,
            source_sha256: parts.source_sha256,
            origin: parts.origin,
            debug: false,
        }
    }
    pub fn passes(&self) -> &[Pass] {
        &self.passes
    }
    pub fn kernels(&self) -> &[NvptxArtifact] {
        &self.kernels
    }
    /// Fault classification and the number of logical keys a fault may report.
    pub fn fault(&self) -> Option<(FaultClass, u32)> {
        self.fault
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    /// Khan source witness of the program, if a checked source produced it.
    pub fn origin(&self) -> Option<&gpu::NativeKhanOrigin> {
        self.origin.as_ref()
    }
    /// True for the explicit private `native-program-lines-v1` profile.
    pub fn is_debug(&self) -> bool {
        self.debug
    }
    /// Bind the Khan source witness of a checked source to a program lowered from its
    /// structure alone (optimized tile schedules). Crate lowerings only.
    pub(crate) fn with_origin(mut self, origin: gpu::NativeKhanOrigin) -> Self {
        self.origin = Some(origin);
        self
    }
    /// Explicit private line-correlation profile: every pass kernel gets `!dbg` locations
    /// over its generated LLVM text. The ordinary program and its artifacts are unchanged;
    /// the result is a separate program whose images are built with the debug tool profile.
    pub fn debug_profile(&self) -> Result<NativeProgram, Diagnostic> {
        if self.debug {
            return Err(error("native program already carries the debug profile"));
        }
        let kernels = self
            .kernels
            .iter()
            .map(|kernel| gpu::emit_native_pass_debug(kernel, self.origin.as_ref()))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            kernels,
            debug: true,
            ..self.clone()
        })
    }
    /// Run pinned `llc` then pinned `ptxas`; the result retains every real cubin.
    pub fn compile(&self, llc: &Path, ptxas: &Path) -> Result<CompiledNativeProgram, Diagnostic> {
        let images = self
            .kernels
            .iter()
            .map(|kernel| kernel.compile_ptx(llc)?.compile_cubin(ptxas))
            .collect::<Result<Vec<_>, _>>()?;
        self.bind_images(images)
    }
    /// Bind cubins already produced by the real tools. Each image must have been
    /// compiled from exactly this program's kernel at the same position (identical
    /// LLVM text and sealed contract), so identical kernels shared by programs that
    /// differ only in plan extents can be compiled once.
    pub fn bind_images(
        &self,
        images: Vec<CompiledCubinArtifact>,
    ) -> Result<CompiledNativeProgram, Diagnostic> {
        if images.len() != self.kernels.len()
            || images.iter().zip(&self.kernels).any(|(image, kernel)| {
                image.artifact().llvm_ir() != kernel.llvm_ir()
                    || !image.artifact().same_contract(kernel)
            })
        {
            return Err(error(
                "cubin images do not match the sealed program kernels",
            ));
        }
        let mut identity = format!(
            "{}|{}|{}|{:?}|{:?}|{:?}",
            self.family.as_str(),
            self.architecture.name(),
            self.source_sha256,
            self.resources,
            self.passes,
            self.fault
        );
        if self.debug {
            identity.push('|');
            identity.push_str("native-program-lines-v1");
        }
        for image in &images {
            identity.push('|');
            identity.push_str(image.cubin_sha256());
        }
        Ok(CompiledNativeProgram {
            program: self.clone(),
            images,
            sha256: crate::digest::sha256_hex(identity.as_bytes()),
        })
    }
}
/// Everything a lowering supplies to seal a [`NativeProgram`].
pub(crate) struct ProgramParts {
    pub family: Family,
    pub architecture: NvidiaArchitecture,
    pub inputs: usize,
    pub resources: Vec<Resource>,
    pub passes: Vec<Pass>,
    pub kernels: Vec<NvptxArtifact>,
    pub fault: Option<(FaultClass, u32)>,
    pub source_sha256: String,
    /// Khan source witness, present only when a checked source produced the program.
    pub origin: Option<gpu::NativeKhanOrigin>,
}
/// Real cubins for every kernel of one sealed program.
#[derive(Clone, Debug)]
pub struct CompiledNativeProgram {
    program: NativeProgram,
    images: Vec<CompiledCubinArtifact>,
    sha256: String,
}
impl CompiledNativeProgram {
    pub fn program(&self) -> &NativeProgram {
        &self.program
    }
    pub fn images(&self) -> &[CompiledCubinArtifact] {
        &self.images
    }
    /// Digest over family, architecture, source identity, plan and every cubin digest.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

fn error(message: &str) -> Diagnostic {
    Diagnostic::new("E0512", message, Span::default())
}
fn binding(name: &str, access: Access) -> NvptxBinding {
    NvptxBinding {
        name: name.into(),
        element: GpuType::U32,
        access,
        atomic: false,
    }
}
fn groups(length: u32) -> u32 {
    length.div_ceil(WORKGROUP)
}

/// Shared head: lane = ctaid.x * 64 + tid.x as a 64-bit index, exits outside the
/// logical length, then faults a lane whose first binding is physically too short.
fn lane_head() -> String {
    "  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %tid64 = zext i32 %tid to i64\n  %block64 = zext i32 %block to i64\n  %base = mul i64 %block64, 64\n  %lane = add i64 %base, %tid64\n  %length64 = zext i32 %length to i64\n  %outside = icmp uge i64 %lane, %length64\n  br i1 %outside, label %exit, label %bounds\nbounds:\n  %short = icmp uge i64 %lane, %len0\n  br i1 %short, label %faulted, label %body\nfaulted:\n  %faultlane = trunc i64 %lane to i32\n  %oldfault = atomicrmw umin ptr addrspace(1) %fault, i32 %faultlane monotonic, align 4\n  br label %exit\n"
        .into()
}
/// Zero `output[lane]` for every logical lane.
fn fill_body() -> String {
    let mut body = lane_head();
    body += "body:\n  %slot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane\n  store i32 0, ptr addrspace(1) %slot, align 4\n  br label %exit\nexit:\n  ret void\n";
    body
}
/// `counts[indices[lane]] += 1` as one relaxed device atomic, or fault the lane
/// with the minimum failing logical index when the bin is out of range.
fn histogram_body() -> String {
    // Binding 0 is indices (Read) and binding 1 is counts (InOut); `lane_head`
    // bounds-checks binding 0.
    let mut body = lane_head();
    body += "body:\n  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane\n  %bin = load i32, ptr addrspace(1) %inslot, align 4\n  %bin64 = zext i32 %bin to i64\n  %outofrange = icmp uge i64 %bin64, %len1\n  br i1 %outofrange, label %faulted, label %count\ncount:\n  %slot = getelementptr i32, ptr addrspace(1) %b1, i64 %bin64\n  %old = atomicrmw add ptr addrspace(1) %slot, i32 1 monotonic, align 4\n  br label %exit\nexit:\n  ret void\n";
    body
}
fn pass_artifact(
    family: &str,
    entry: &str,
    body: String,
    bindings: Vec<NvptxBinding>,
    architecture: NvidiaArchitecture,
    identity: &str,
) -> Result<NvptxArtifact, Diagnostic> {
    gpu::assemble_native_pass(
        gpu::NativePassSpec {
            family,
            entry: entry.into(),
            declarations: SREGS,
            body,
            bindings,
            scalars: vec![],
            workgroup_size: WORKGROUP,
            convergent: false,
            identity: identity.as_bytes().to_vec(),
            variant: None,
        },
        &NvptxOptions { architecture },
    )
}

/// Lower the checked histogram source to a zero-fill pass and one atomic pass.
/// Zero logical lengths dispatch nothing; an empty bin table faults every index.
pub fn from_histogram(
    source: &gpu_histogram::CheckedSource,
    architecture: NvidiaArchitecture,
) -> Result<NativeProgram, Diagnostic> {
    let (length, bins) = (source.length(), source.bins());
    if length > gpu_histogram::MAX_LENGTH || bins > gpu_histogram::MAX_LENGTH {
        return Err(error("histogram extent exceeds native target hard cap"));
    }
    let identity = source.source_sha256();
    let mut kernels = Vec::new();
    let mut passes = Vec::new();
    if bins > 0 {
        kernels.push(pass_artifact(
            "histogram-fill",
            "khan_native_fill_u32",
            fill_body(),
            vec![binding("counts", Access::InOut)],
            architecture,
            identity,
        )?);
        passes.push(Pass {
            kernel: kernels.len() - 1,
            grid: [groups(bins), 1, 1],
            logical_length: bins,
            bindings: vec![1],
            scalars: vec![],
        });
    }
    if length > 0 {
        kernels.push(pass_artifact(
            "histogram-count",
            "khan_native_histogram_u32",
            histogram_body(),
            vec![
                binding("indices", Access::Read),
                binding("counts", Access::InOut),
            ],
            architecture,
            identity,
        )?);
        passes.push(Pass {
            kernel: kernels.len() - 1,
            grid: [groups(length), 1, 1],
            logical_length: length,
            bindings: vec![0, 1],
            scalars: vec![],
        });
    }
    Ok(NativeProgram {
        family: Family::Histogram,
        architecture,
        inputs: 1,
        resources: vec![
            Resource {
                role: ResourceRole::Input,
                element: GpuType::U32,
                elements: length,
            },
            Resource {
                role: ResourceRole::Output,
                element: GpuType::U32,
                elements: bins,
            },
        ],
        passes,
        kernels,
        fault: (length > 0).then_some((FaultClass::IndexOutOfBounds, length)),
        source_sha256: identity.into(),
        origin: Some(gpu::NativeKhanOrigin::new(
            source.source(),
            source.source_sha256(),
            source.operation_span(),
        )?),
        debug: false,
    })
}

const BARRIER: &str = "  call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0) [ \"convergencectrl\"(token %conv) ]\n";
fn shared_global(name: &str, words: u32) -> String {
    format!("@{name} = internal addrspace(3) global [{words} x i32] undef, align 4\n")
}
fn shared_slot(out: &str, name: &str, words: u32, index: &str) -> String {
    format!(
        "  %{out} = getelementptr [{words} x i32], ptr addrspace(3) @{name}, i32 0, i32 {index}\n"
    )
}
/// Fault the logical key `{key}` (an i32 value) once, then continue at `{next}`.
fn fault_block(label: &str, key: &str, next: &str) -> String {
    format!(
        "{label}:\n  %{label}old = atomicrmw umin ptr addrspace(1) %fault, i32 {key} monotonic, align 4\n  br label %{next}\n"
    )
}

/// Every lane loads its element (zero when padded or short), publishes it into the
/// 64-word workgroup array and reaches the first barrier. Tail lanes keep
/// participating: validity changes the data, never the participant set.
fn load_to_shared() -> String {
    let mut body = String::from(
        "  %conv = call token @llvm.experimental.convergence.entry()\n  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %tid64 = zext i32 %tid to i64\n  %block64 = zext i32 %block to i64\n  %base = mul i64 %block64, 64\n  %lane = add i64 %base, %tid64\n  %lane32 = trunc i64 %lane to i32\n  %length64 = zext i32 %length to i64\n  %inside = icmp ult i64 %lane, %length64\n  br i1 %inside, label %check, label %loaded\ncheck:\n  %short = icmp uge i64 %lane, %len0\n  br i1 %short, label %faulted, label %load\n",
    );
    body += &fault_block("faulted", "%lane32", "loaded");
    body += "load:\n  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %lane\n  %loadedvalue = load i32, ptr addrspace(1) %inslot, align 4\n  br label %loaded\nloaded:\n  %value = phi i32 [ 0, %entry ], [ 0, %faulted ], [ %loadedvalue, %load ]\n";
    body += &shared_slot("mine", "values", 64, "%tid");
    body += "  store i32 %value, ptr addrspace(3) %mine, align 4\n";
    body += BARRIER;
    body
}
/// One workgroup's adjacent-pair sum tree; lane 0 publishes the group total.
fn reduce_body() -> String {
    let mut body = load_to_shared();
    for stride in [1u32, 2, 4, 8, 16, 32] {
        body += &format!(
            "  %left{stride} = mul i32 %tid, {}\n  %active{stride} = icmp ult i32 %left{stride}, 64\n  br i1 %active{stride}, label %combine{stride}, label %joined{stride}\ncombine{stride}:\n",
            stride * 2
        );
        body += &shared_slot(
            &format!("lp{stride}"),
            "values",
            64,
            &format!("%left{stride}"),
        );
        body += &format!("  %rightindex{stride} = add i32 %left{stride}, {stride}\n");
        body += &shared_slot(
            &format!("rp{stride}"),
            "values",
            64,
            &format!("%rightindex{stride}"),
        );
        body += &format!(
            "  %lv{stride} = load i32, ptr addrspace(3) %lp{stride}, align 4\n  %rv{stride} = load i32, ptr addrspace(3) %rp{stride}, align 4\n  %sum{stride} = add i32 %lv{stride}, %rv{stride}\n  store i32 %sum{stride}, ptr addrspace(3) %lp{stride}, align 4\n  br label %joined{stride}\njoined{stride}:\n"
        );
        body += BARRIER;
    }
    body += "  %first = icmp eq i32 %tid, 0\n  br i1 %first, label %publish, label %exit\npublish:\n  %oshort = icmp uge i64 %block64, %len1\n  br i1 %oshort, label %ofault, label %store\n";
    body += &fault_block("ofault", "%block", "exit");
    body += "store:\n";
    body += &shared_slot("rootslot", "values", 64, "0");
    body += "  %root = load i32, ptr addrspace(3) %rootslot, align 4\n  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %block64\n  store i32 %root, ptr addrspace(1) %outslot, align 4\n  br label %exit\nexit:\n  ret void\n";
    body
}
/// Blelloch exclusive scan of one 64-word chunk. `with_totals` writes each
/// chunk total to binding 2 before the root is zeroed; the top level has none.
fn scan_body(with_totals: bool) -> String {
    let mut body = load_to_shared();
    let right = |phase: &str, stride: u32| {
        format!(
            "  %{phase}t{stride} = add i32 %tid, 1\n  %{phase}m{stride} = mul i32 %{phase}t{stride}, {}\n  %{phase}right{stride} = sub i32 %{phase}m{stride}, 1\n  %{phase}active{stride} = icmp ult i32 %{phase}right{stride}, 64\n",
            stride * 2
        )
    };
    for stride in [1u32, 2, 4, 8, 16, 32] {
        body += &right("u", stride);
        body += &format!(
            "  br i1 %uactive{stride}, label %up{stride}, label %joined{stride}\nup{stride}:\n  %leftindex{stride} = sub i32 %uright{stride}, {stride}\n"
        );
        body += &shared_slot(
            &format!("lp{stride}"),
            "values",
            64,
            &format!("%leftindex{stride}"),
        );
        body += &shared_slot(
            &format!("rp{stride}"),
            "values",
            64,
            &format!("%uright{stride}"),
        );
        body += &format!(
            "  %lv{stride} = load i32, ptr addrspace(3) %lp{stride}, align 4\n  %rv{stride} = load i32, ptr addrspace(3) %rp{stride}, align 4\n  %sum{stride} = add i32 %lv{stride}, %rv{stride}\n  store i32 %sum{stride}, ptr addrspace(3) %rp{stride}, align 4\n  br label %joined{stride}\njoined{stride}:\n"
        );
        body += BARRIER;
    }
    body += "  %first = icmp eq i32 %tid, 0\n  br i1 %first, label %root, label %rooted\nroot:\n";
    body += &shared_slot("lastslot", "values", 64, "63");
    if with_totals {
        body += "  %total = load i32, ptr addrspace(3) %lastslot, align 4\n  %tshort = icmp uge i64 %block64, %len2\n  br i1 %tshort, label %totalfault, label %totalstore\n";
        body += &fault_block("totalfault", "%block", "zero");
        body += "totalstore:\n  %totalslot = getelementptr i32, ptr addrspace(1) %b2, i64 %block64\n  store i32 %total, ptr addrspace(1) %totalslot, align 4\n  br label %zero\nzero:\n";
    }
    body += "  store i32 0, ptr addrspace(3) %lastslot, align 4\n  br label %rooted\nrooted:\n";
    body += BARRIER;
    for stride in [32u32, 16, 8, 4, 2, 1] {
        body += &right("d", stride);
        body += &format!(
            "  br i1 %dactive{stride}, label %down{stride}, label %downjoined{stride}\ndown{stride}:\n  %dl{stride} = sub i32 %dright{stride}, {stride}\n"
        );
        body += &shared_slot(
            &format!("dlp{stride}"),
            "values",
            64,
            &format!("%dl{stride}"),
        );
        body += &shared_slot(
            &format!("drp{stride}"),
            "values",
            64,
            &format!("%dright{stride}"),
        );
        body += &format!(
            "  %lefttotal{stride} = load i32, ptr addrspace(3) %dlp{stride}, align 4\n  %parent{stride} = load i32, ptr addrspace(3) %drp{stride}, align 4\n  store i32 %parent{stride}, ptr addrspace(3) %dlp{stride}, align 4\n  %child{stride} = add i32 %parent{stride}, %lefttotal{stride}\n  store i32 %child{stride}, ptr addrspace(3) %drp{stride}, align 4\n  br label %downjoined{stride}\ndownjoined{stride}:\n"
        );
        body += BARRIER;
    }
    body += "  %emitlane = icmp ult i64 %lane, %length64\n  br i1 %emitlane, label %emit, label %exit\nemit:\n  %oshort = icmp uge i64 %lane, %len1\n  br i1 %oshort, label %ofault, label %ostore\n";
    body += &fault_block("ofault", "%lane32", "exit");
    body += "ostore:\n";
    body += &shared_slot("resultslot", "values", 64, "%tid");
    body += "  %result = load i32, ptr addrspace(3) %resultslot, align 4\n  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %lane\n  store i32 %result, ptr addrspace(1) %outslot, align 4\n  br label %exit\nexit:\n  ret void\n";
    body
}
/// `output[lane] = offsets[group] + output[lane]`; no shared memory or barrier.
fn offset_body() -> String {
    "  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %block = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %tid64 = zext i32 %tid to i64\n  %block64 = zext i32 %block to i64\n  %base = mul i64 %block64, 64\n  %lane = add i64 %base, %tid64\n  %lane32 = trunc i64 %lane to i32\n  %length64 = zext i32 %length to i64\n  %outside = icmp uge i64 %lane, %length64\n  br i1 %outside, label %exit, label %bounds\nbounds:\n  %offshort = icmp uge i64 %block64, %len0\n  %outshort = icmp uge i64 %lane, %len1\n  %anyshort = or i1 %offshort, %outshort\n  br i1 %anyshort, label %faulted, label %body\nfaulted:\n  %faultold = atomicrmw umin ptr addrspace(1) %fault, i32 %lane32 monotonic, align 4\n  br label %exit\nbody:\n  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %lane\n  %current = load i32, ptr addrspace(1) %outslot, align 4\n  %offsetslot = getelementptr i32, ptr addrspace(1) %b0, i64 %block64\n  %offset = load i32, ptr addrspace(1) %offsetslot, align 4\n  %sum = add i32 %offset, %current\n  store i32 %sum, ptr addrspace(1) %outslot, align 4\n  br label %exit\nexit:\n  ret void\n".into()
}
/// 8x8 tile transpose through integer bits. Every lane reaches the barrier; a
/// nonfinite source element faults its source-linear index and is not stored.
fn transpose_body() -> String {
    let mut body = String::from(
        "  %conv = call token @llvm.experimental.convergence.entry()\n  %tid = call i32 @llvm.nvvm.read.ptx.sreg.tid.x()\n  %gx = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\n  %gy = call i32 @llvm.nvvm.read.ptx.sreg.ctaid.y()\n  %lx = and i32 %tid, 7\n  %ly = lshr i32 %tid, 3\n  %gx8 = mul i32 %gx, 8\n  %gy8 = mul i32 %gy, 8\n  %sx = add i32 %gx8, %lx\n  %sy = add i32 %gy8, %ly\n  %yin = icmp ult i32 %sy, %p0\n  %xin = icmp ult i32 %sx, %p1\n  %inside = and i1 %yin, %xin\n  br i1 %inside, label %check, label %loaded\ncheck:\n  %sx64 = zext i32 %sx to i64\n  %sy64 = zext i32 %sy to i64\n  %cols64 = zext i32 %p1 to i64\n  %row = mul i64 %sy64, %cols64\n  %source = add i64 %row, %sx64\n  %source32 = trunc i64 %source to i32\n  %short = icmp uge i64 %source, %len0\n  br i1 %short, label %faulted, label %load\n",
    );
    body += &fault_block("faulted", "%source32", "loaded");
    body += "load:\n  %inslot = getelementptr i32, ptr addrspace(1) %b0, i64 %source\n  %bits = load i32, ptr addrspace(1) %inslot, align 4\n  %exponent = and i32 %bits, 2139095040\n  %nonfinite = icmp eq i32 %exponent, 2139095040\n  br i1 %nonfinite, label %nffault, label %finite\n";
    body += &fault_block("nffault", "%source32", "loaded");
    body += "finite:\n  br label %loaded\nloaded:\n  %bitsvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ %bits, %finite ]\n  %validvalue = phi i32 [ 0, %entry ], [ 0, %faulted ], [ 0, %nffault ], [ 1, %finite ]\n  %bitrow = mul i32 %ly, 9\n  %bitindex = add i32 %bitrow, %lx\n  %validrow = mul i32 %ly, 8\n  %validindex = add i32 %validrow, %lx\n";
    body += &shared_slot("bitslot", "tile_bits", 72, "%bitindex");
    body += &shared_slot("validslot", "tile_valid", 64, "%validindex");
    body += "  store i32 %bitsvalue, ptr addrspace(3) %bitslot, align 4\n  store i32 %validvalue, ptr addrspace(3) %validslot, align 4\n";
    body += BARRIER;
    body += "  %readvalidrow = mul i32 %lx, 8\n  %readvalidindex = add i32 %readvalidrow, %ly\n  %readbitrow = mul i32 %lx, 9\n  %readbitindex = add i32 %readbitrow, %ly\n";
    body += &shared_slot("readvalidslot", "tile_valid", 64, "%readvalidindex");
    body += "  %readvalid = load i32, ptr addrspace(3) %readvalidslot, align 4\n  %isvalid = icmp ne i32 %readvalid, 0\n  br i1 %isvalid, label %emit, label %exit\nemit:\n";
    body += &shared_slot("readbitslot", "tile_bits", 72, "%readbitindex");
    body += "  %outbits = load i32, ptr addrspace(3) %readbitslot, align 4\n  %ox = add i32 %gy8, %lx\n  %oy = add i32 %gx8, %ly\n  %ox64 = zext i32 %ox to i64\n  %oy64 = zext i32 %oy to i64\n  %rows64 = zext i32 %p0 to i64\n  %orow = mul i64 %oy64, %rows64\n  %dest = add i64 %orow, %ox64\n  %dest32 = trunc i64 %dest to i32\n  %dshort = icmp uge i64 %dest, %len1\n  br i1 %dshort, label %dfault, label %store\n";
    body += &fault_block("dfault", "%dest32", "exit");
    body += "store:\n  %outslot = getelementptr i32, ptr addrspace(1) %b1, i64 %dest\n  store i32 %outbits, ptr addrspace(1) %outslot, align 4\n  br label %exit\nexit:\n  ret void\n";
    body
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Fill,
    Reduce,
    Scan,
    ScanTop,
    Offset,
}
struct Kernels<'a> {
    architecture: NvidiaArchitecture,
    identity: &'a str,
    list: Vec<(Kind, NvptxArtifact)>,
}
impl Kernels<'_> {
    fn index(&mut self, kind: Kind) -> Result<usize, Diagnostic> {
        if let Some(index) = self.list.iter().position(|(k, _)| *k == kind) {
            return Ok(index);
        }
        let read = |name| binding(name, Access::Read);
        let inout = |name| binding(name, Access::InOut);
        let barriered = format!("{SREGS}{BARRIERS}{}", shared_global("values", 64));
        let (family, entry, declarations, body, bindings, convergent) = match kind {
            Kind::Fill => (
                "dag-fill",
                "khan_native_fill_u32",
                SREGS.to_owned(),
                fill_body(),
                vec![inout("output")],
                false,
            ),
            Kind::Reduce => (
                "dag-reduce",
                "khan_native_reduce_u32_w64",
                barriered,
                reduce_body(),
                vec![read("input"), inout("output")],
                true,
            ),
            Kind::Scan => (
                "dag-scan",
                "khan_native_scan_u32_w64",
                barriered,
                scan_body(true),
                vec![read("input"), inout("output"), inout("totals")],
                true,
            ),
            Kind::ScanTop => (
                "dag-scan-top",
                "khan_native_scan_top_u32_w64",
                barriered,
                scan_body(false),
                vec![read("input"), inout("output")],
                true,
            ),
            Kind::Offset => (
                "dag-offset",
                "khan_native_offset_u32",
                SREGS.to_owned(),
                offset_body(),
                vec![read("offsets"), inout("output")],
                false,
            ),
        };
        self.list.push((
            kind,
            gpu::assemble_native_pass(
                gpu::NativePassSpec {
                    family,
                    entry: entry.into(),
                    declarations: &declarations,
                    body,
                    bindings,
                    scalars: vec![],
                    workgroup_size: WORKGROUP,
                    convergent,
                    identity: self.identity.as_bytes().to_vec(),
                    variant: None,
                },
                &NvptxOptions {
                    architecture: self.architecture,
                },
            )?,
        ));
        Ok(self.list.len() - 1)
    }
}

fn u32_descriptor(
    tensor: &crate::gpu_collectives::TensorDesc,
) -> Result<BindingDescriptor, Diagnostic> {
    Ok(BindingDescriptor {
        identity: tensor.identity,
        element_count: tensor.storage_elements,
        byte_length: tensor
            .storage_elements
            .checked_mul(4)
            .ok_or_else(|| error("descriptor byte size overflow"))?,
        byte_offset: 0,
        initialized: tensor.initialized,
    })
}

/// Lower the checked whole-tensor reduction or scan through the existing checked
/// DAG planner, one native kernel launch per planned pass in dependency order.
/// The plan, not this function, decides resources, lengths and group counts.
pub fn from_collective(
    source: &gpu_collective_source::CheckedSource,
    architecture: NvidiaArchitecture,
    launch: &LaunchLimits,
    limits: &dag::Limits,
) -> Result<NativeProgram, Diagnostic> {
    let tensors = source.host_semantics().tensors();
    let bindings = [u32_descriptor(&tensors[0])?, u32_descriptor(&tensors[1])?];
    let plan = gpu_collective_source::plan(source, &bindings, launch, limits)?;
    let mut kernels = Kernels {
        architecture,
        identity: source.source_sha256(),
        list: Vec::new(),
    };
    let mut passes = Vec::new();
    for pass in plan.passes() {
        let (kind, bindings, logical_length, grid) = match pass.kind {
            PassKind::Reduce => (
                Kind::Reduce,
                vec![pass.input.expect("reduce reads"), pass.output],
                pass.length,
                pass.groups,
            ),
            PassKind::Scan => (
                Kind::Scan,
                vec![
                    pass.input.expect("scan reads"),
                    pass.output,
                    pass.totals.expect("scan writes totals"),
                ],
                pass.length,
                pass.groups,
            ),
            PassKind::ScanTop => (
                Kind::ScanTop,
                vec![pass.input.expect("scan reads"), pass.output],
                pass.length,
                pass.groups,
            ),
            PassKind::Offset => (
                Kind::Offset,
                vec![pass.input.expect("offset reads offsets"), pass.output],
                pass.length,
                pass.groups,
            ),
            // The planner reports length 0 for the empty-reduction fill; its
            // physical extent is the single output element.
            PassKind::Fill => (
                Kind::Fill,
                vec![pass.output],
                plan.resources()[pass.output as usize].elements,
                1,
            ),
        };
        passes.push(Pass {
            kernel: kernels.index(kind)?,
            grid: [grid, 1, 1],
            logical_length,
            bindings,
            scalars: vec![],
        });
    }
    let resources = plan
        .resources()
        .iter()
        .map(|resource| Resource {
            role: match resource.role {
                dag::ResourceRole::Input => ResourceRole::Input,
                dag::ResourceRole::Output => ResourceRole::Output,
                dag::ResourceRole::Scratch => ResourceRole::Scratch,
            },
            element: GpuType::U32,
            elements: resource.elements,
        })
        .collect();
    let family = match plan.operation() {
        dag::CollectiveOperation::Reduce => Family::Reduce,
        dag::CollectiveOperation::Scan => Family::Scan,
    };
    Ok(NativeProgram {
        family,
        architecture,
        inputs: 1,
        resources,
        passes,
        kernels: kernels.list.into_iter().map(|(_, k)| k).collect(),
        fault: None,
        source_sha256: source.source_sha256().into(),
        origin: Some(gpu::NativeKhanOrigin::new(
            source.source(),
            source.source_sha256(),
            source.operation_span(),
        )?),
        debug: false,
    })
}

/// Lower the checked finite-f32 transpose to one barrier kernel over 8x8 tiles.
pub fn from_transpose(
    source: &gpu_transpose::CheckedSource,
    architecture: NvidiaArchitecture,
    launch: &LaunchLimits,
    limits: &gpu_transpose::Limits,
) -> Result<NativeProgram, Diagnostic> {
    let tensors = source.host_semantics().tensors();
    let descriptors = [u32_descriptor(&tensors[0])?, u32_descriptor(&tensors[1])?];
    let plan = gpu_transpose::plan(source, &descriptors, launch, limits)?;
    let [rows, columns] = plan.shape();
    let length = plan.logical_length();
    let f32_binding = |name, access| NvptxBinding {
        name: String::from(name),
        element: GpuType::F32,
        access,
        atomic: false,
    };
    let mut kernels = Vec::new();
    let mut passes = Vec::new();
    if length > 0 {
        kernels.push(gpu::assemble_native_pass(
            gpu::NativePassSpec {
                family: "transpose-f32-bits",
                entry: "khan_native_transpose_f32_w8".into(),
                declarations: &format!(
                    "{SREGS}{BARRIERS}{}{}",
                    shared_global("tile_bits", 72),
                    shared_global("tile_valid", 64)
                ),
                body: transpose_body(),
                bindings: vec![
                    f32_binding("x", Access::Read),
                    f32_binding("y", Access::InOut),
                ],
                scalars: vec![GpuType::U32, GpuType::U32],
                workgroup_size: WORKGROUP,
                convergent: true,
                identity: source.source_sha256().as_bytes().to_vec(),
                variant: None,
            },
            &NvptxOptions { architecture },
        )?);
        passes.push(Pass {
            kernel: 0,
            grid: plan.dispatch(),
            logical_length: length,
            bindings: vec![0, 1],
            scalars: vec![Scalar::U32(rows), Scalar::U32(columns)],
        });
    }
    Ok(NativeProgram {
        family: Family::Transpose,
        architecture,
        inputs: 1,
        resources: vec![
            Resource {
                role: ResourceRole::Input,
                element: GpuType::F32,
                elements: length,
            },
            Resource {
                role: ResourceRole::Output,
                element: GpuType::F32,
                elements: length,
            },
        ],
        passes,
        kernels,
        fault: (length > 0).then_some((FaultClass::NonFinite, length)),
        source_sha256: source.source_sha256().into(),
        origin: Some(gpu::NativeKhanOrigin::new(
            source.source(),
            source.source_sha256(),
            source.operation_span(),
        )?),
        debug: false,
    })
}
