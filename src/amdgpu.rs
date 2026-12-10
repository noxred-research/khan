//! Experimental checked elementwise AMDGPU/HSA code objects. No HIP or device qualification.
use crate::{
    Diagnostic, Span,
    digest::sha256_hex,
    gpu::{self, Access, CheckedKernel, GpuType, ParameterKind},
};
use serde_json::{Value, json};
use std::{fmt::Write, path::Path, process::Command, sync::Arc};

pub mod corpus;
pub mod isa;
pub mod object;
pub mod package;
pub mod refmodel;

const TOOL_VERSION: &str = "23.1.7";
const MAX_BYTES: usize = 1_048_576;
const MAX_PACKAGE_IMAGES: usize = AmdArchitecture::ALL.len();
const MAX_PACKAGE_BYTES: usize = MAX_PACKAGE_IMAGES * MAX_BYTES;

fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
fn tool_error(message: impl Into<String>) -> Diagnostic {
    error("A003", message)
}
fn shared_error(mut e: Diagnostic) -> Diagnostic {
    e.code = if e.code == "N002" { "A002" } else { "A003" };
    e
}

/// Reviewed base targets only; suffixes and features are not caller-controlled.
/// `Gfx90a` and `Gfx942` carry the `any` XNACK/SRAMECC feature setting, so one image
/// is loadable whichever mode the device runs in; `Gfx900` is pinned to XNACK off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AmdArchitecture {
    Gfx900,
    Gfx90a,
    Gfx942,
    Gfx1030,
    Gfx1100,
    Gfx1201,
}
/// Dedicated matrix-multiply hardware family of a reviewed target. Naming the unit
/// records what exists on the ISA; no kernel in this crate emits it yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixUnit {
    None,
    /// CDNA matrix core instructions (`v_mfma_*`).
    Mfma,
    /// RDNA wave matrix multiply-accumulate (`v_wmma_*`).
    Wmma,
}
impl AmdArchitecture {
    /// Every reviewed target in reporting order.
    pub const ALL: [Self; 6] = [
        Self::Gfx900,
        Self::Gfx90a,
        Self::Gfx942,
        Self::Gfx1030,
        Self::Gfx1100,
        Self::Gfx1201,
    ];
    pub fn parse(name: &str) -> Result<Self, Diagnostic> {
        match name {
            "gfx900" => Ok(Self::Gfx900),
            "gfx90a" => Ok(Self::Gfx90a),
            "gfx942" => Ok(Self::Gfx942),
            "gfx1030" => Ok(Self::Gfx1030),
            "gfx1100" => Ok(Self::Gfx1100),
            "gfx1201" => Ok(Self::Gfx1201),
            _ => Err(error(
                "A001",
                "unsupported AMDGPU architecture; expected gfx900, gfx90a, gfx942, gfx1030, gfx1100 or gfx1201",
            )),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Gfx900 => "gfx900",
            Self::Gfx90a => "gfx90a",
            Self::Gfx942 => "gfx942",
            Self::Gfx1030 => "gfx1030",
            Self::Gfx1100 => "gfx1100",
            Self::Gfx1201 => "gfx1201",
        }
    }
    /// Canonical target ID (empty triple environment).
    pub fn target_id(self) -> &'static str {
        match self {
            Self::Gfx900 => "amdgcn-amd-amdhsa--gfx900:xnack-",
            Self::Gfx90a => "amdgcn-amd-amdhsa--gfx90a",
            Self::Gfx942 => "amdgcn-amd-amdhsa--gfx942",
            Self::Gfx1030 => "amdgcn-amd-amdhsa--gfx1030",
            Self::Gfx1100 => "amdgcn-amd-amdhsa--gfx1100",
            Self::Gfx1201 => "amdgcn-amd-amdhsa--gfx1201",
        }
    }
    /// Canonical spelling of an `amdhsa.target` string: the environment component of the triple
    /// is empty when LLVM 22 or ROCm's clang wrote it and `unknown` when LLVM 23 wrote it; both
    /// name the same target, so only the empty form is kept.
    pub fn canonical_target_id(raw: &str) -> String {
        let mut parts = raw.splitn(5, '-');
        match (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) {
            (Some(arch), Some(vendor), Some(os), Some("unknown"), Some(processor)) => {
                format!("{arch}-{vendor}-{os}--{processor}")
            }
            _ => raw.to_owned(),
        }
    }
    fn elf_machine(self) -> u32 {
        match self {
            Self::Gfx900 => 0x2c,
            Self::Gfx90a => 0x3f,
            Self::Gfx942 => 0x4c,
            Self::Gfx1030 => 0x36,
            Self::Gfx1100 => 0x41,
            Self::Gfx1201 => 0x4e,
        }
    }
    /// Expected `EF_AMDGPU_FEATURE_*` bits of `e_flags` (mask 0xf00): `Gfx900` is XNACK
    /// off (0x200), `Gfx90a`/`Gfx942` are XNACK any (0x100) plus SRAMECC any (0x400), and
    /// targets without either feature carry none.
    fn elf_feature_flags(self) -> u32 {
        match self {
            Self::Gfx900 => 0x200,
            Self::Gfx90a | Self::Gfx942 => 0x500,
            Self::Gfx1030 | Self::Gfx1100 | Self::Gfx1201 => 0,
        }
    }
    /// Wavefront size the reviewed `llc` selects by default for this target.
    pub fn wavefront_size(self) -> u64 {
        match self {
            Self::Gfx900 | Self::Gfx90a | Self::Gfx942 => 64,
            Self::Gfx1030 | Self::Gfx1100 | Self::Gfx1201 => 32,
        }
    }
    pub fn matrix_unit(self) -> MatrixUnit {
        match self {
            Self::Gfx900 | Self::Gfx1030 => MatrixUnit::None,
            Self::Gfx90a | Self::Gfx942 => MatrixUnit::Mfma,
            Self::Gfx1100 | Self::Gfx1201 => MatrixUnit::Wmma,
        }
    }
    /// Whether `compute_pgm_rsrc1` carries the IEEE-mode and DX10-clamp controls. GFX12
    /// removed them: arithmetic there is always IEEE-compliant.
    pub fn has_ieee_mode_bit(self) -> bool {
        self != Self::Gfx1201
    }
}
#[derive(Clone, Copy, Debug)]
pub struct AmdOptions {
    pub architecture: AmdArchitecture,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AmdParameterKind {
    StoragePointer { binding: usize },
    StorageLength { binding: usize },
    Scalar { parameter: usize, ty: GpuType },
    LogicalLength,
    FaultPointer,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmdParameter {
    pub kind: AmdParameterKind,
    pub offset: usize,
    pub size: usize,
    pub alignment: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmdBinding {
    pub name: String,
    pub element: GpuType,
    pub access: Access,
    /// Bound by `gpu.atomic.add`: its extent is independent of the logical length.
    pub atomic: bool,
}
/// Only checked lowering constructs this immutable producer artifact.
#[derive(Clone, Debug)]
pub struct AmdArtifact {
    llvm_ir: String,
    reflection: String,
    entry_point: String,
    architecture: AmdArchitecture,
    workgroup_size: u32,
    parameters: Vec<AmdParameter>,
    bindings: Vec<AmdBinding>,
    parameter_bytes: usize,
    requires_float_domain: bool,
    /// Statically allocated local data share bytes the HSA descriptor must declare.
    lds_bytes: u32,
    max_artifact_bytes: usize,
    source_identity: Arc<[u8]>,
    contract_identity: String,
}
impl AmdArtifact {
    pub fn llvm_ir(&self) -> &str {
        &self.llvm_ir
    }
    pub fn reflection(&self) -> &str {
        &self.reflection
    }
    pub fn entry_point(&self) -> &str {
        &self.entry_point
    }
    /// Names this kernel's LLVM text declares or calls that are not `llvm.*` intrinsics. The
    /// sealed route links no device library (no OCML, OCKL or `oclc_*` bitcode) and the
    /// linker refuses undefined symbols, so a sealed artifact must return an empty list.
    pub fn external_references(&self) -> Vec<String> {
        object::llvm_external_references(&self.llvm_ir)
    }
    pub fn architecture(&self) -> AmdArchitecture {
        self.architecture
    }
    pub fn workgroup_size(&self) -> u32 {
        self.workgroup_size
    }
    pub fn parameters(&self) -> &[AmdParameter] {
        &self.parameters
    }
    pub fn bindings(&self) -> &[AmdBinding] {
        &self.bindings
    }
    pub fn parameter_bytes(&self) -> usize {
        self.parameter_bytes
    }
    pub fn requires_float_domain(&self) -> bool {
        self.requires_float_domain
    }
    fn same_contract(&self, other: &Self) -> bool {
        self.source_identity == other.source_identity
            && self.contract_identity == other.contract_identity
    }
    pub fn llc_args(&self) -> Vec<String> {
        let mut args = vec![
            "-mtriple=amdgcn-amd-amdhsa".into(),
            format!("-mcpu={}", self.architecture.name()),
            "-filetype=obj".into(),
            "-amdhsa-code-object-version=4".into(),
            "-fp-contract=off".into(),
        ];
        if self.architecture == AmdArchitecture::Gfx900 {
            args.push("-mattr=-xnack".into());
        }
        args
    }
}

/// Function attributes and workgroup metadata shared by every emitted AMDGPU kernel.
/// `convergent` marks kernels whose bodies contain workgroup barriers.
pub(crate) fn kernel_attributes(
    architecture: AmdArchitecture,
    size: u32,
    convergent: bool,
) -> String {
    format!(
        "attributes #0 = {{ {}\"target-cpu\"=\"{}\" \"amdgpu-flat-work-group-size\"=\"{size},{size}\" \"amdgpu-implicitarg-num-bytes\"=\"0\" \"denormal-fp-math-f32\"=\"ieee\" \"unsafe-fp-math\"=\"false\" \"no-infs-fp-math\"=\"false\" \"no-nans-fp-math\"=\"false\" \"no-signed-zeros-fp-math\"=\"false\" \"amdgpu-ieee\"=\"true\" \"amdgpu-dx10-clamp\"=\"false\" }}\n!0 = !{{i32 {size}, i32 1, i32 1}}\n",
        if convergent { "convergent " } else { "" },
        architecture.name()
    )
}

/// Lower the immutable checked IR directly, sharing scalar operations with NVPTX.
pub fn emit(kernel: &CheckedKernel, options: &AmdOptions) -> Result<AmdArtifact, Diagnostic> {
    let has_atomics = kernel.has_atomics();
    let mut entry_point = String::from("khan_kernel_");
    for b in kernel.ir().name.bytes() {
        write!(entry_point, "{b:02x}").unwrap();
    }
    let mut parameters = Vec::new();
    let mut bindings = Vec::new();
    let mut scalar_types = Vec::new();
    let mut declarations = String::new();
    let mut offset = 0usize;
    let mut add = |kind, size: usize, alignment: usize| {
        offset = offset.div_ceil(alignment) * alignment;
        parameters.push(AmdParameter {
            kind,
            offset,
            size,
            alignment,
        });
        offset += size;
    };
    let atomic_parameters = kernel.atomic_bindings();
    for (parameter_index, p) in kernel.ir().parameters.iter().enumerate() {
        match p.kind {
            ParameterKind::Storage { element, access } => bindings.push(AmdBinding {
                name: p.name.clone(),
                element,
                access,
                atomic: atomic_parameters.contains(&parameter_index),
            }),
            ParameterKind::Scalar(ty) => scalar_types.push(ty),
        }
    }
    for n in 0..bindings.len() {
        add(AmdParameterKind::StoragePointer { binding: n }, 8, 8);
        write!(declarations, "ptr addrspace(1) %b{n}, ").unwrap();
        add(AmdParameterKind::StorageLength { binding: n }, 8, 8);
        write!(declarations, "i64 %len{n}, ").unwrap();
    }
    for (n, ty) in scalar_types.iter().enumerate() {
        add(
            AmdParameterKind::Scalar {
                parameter: n,
                ty: *ty,
            },
            4,
            4,
        );
        write!(
            declarations,
            "{} %p{n}, ",
            if *ty == GpuType::F32 { "float" } else { "i32" }
        )
        .unwrap();
    }
    add(AmdParameterKind::LogicalLength, 4, 4);
    declarations.push_str("i32 %length, ");
    add(AmdParameterKind::FaultPointer, 8, 8);
    declarations.push_str("ptr addrspace(1) %fault");
    let parameter_bytes = offset.div_ceil(8) * 8;
    let size = kernel.schedule().workgroup_size;
    let mut llvm = String::from(
        "; Khan elementwise-amdgpu-0; no hardware qualification.\ntarget triple = \"amdgcn-amd-amdhsa\"\n",
    );
    for register in [
        "workitem.id.x",
        "workgroup.id.x",
        "workgroup.id.y",
        "workgroup.id.z",
    ] {
        writeln!(llvm, "declare i32 @llvm.amdgcn.{register}()").unwrap();
    }
    writeln!(llvm, "define amdgpu_kernel void @{entry_point}({declarations}) #0 !reqd_work_group_size !0 {{\nentry:").unwrap();
    llvm.push_str("  %tid = call i32 @llvm.amdgcn.workitem.id.x()\n  %block = call i32 @llvm.amdgcn.workgroup.id.x()\n  %blocky = call i32 @llvm.amdgcn.workgroup.id.y()\n  %blockz = call i32 @llvm.amdgcn.workgroup.id.z()\n  %offy = icmp ne i32 %blocky, 0\n  %offz = icmp ne i32 %blockz, 0\n  %offaxis = or i1 %offy, %offz\n  %tid64 = zext i32 %tid to i64\n  %block64 = zext i32 %block to i64\n");
    writeln!(
        llvm,
        "  %base = mul i64 %block64, {size}\n  %lane = add i64 %base, %tid64"
    )
    .unwrap();
    llvm.push_str("  %length64 = zext i32 %length to i64\n  %outside = icmp uge i64 %lane, %length64\n  %skip = or i1 %offaxis, %outside\n  br i1 %skip, label %exit, label %bounds\nbounds:\n");
    // An atomically bound buffer is bounds-checked per atomic add, not per lane.
    let mut short = String::new();
    for (n, binding) in bindings.iter().enumerate() {
        if binding.atomic {
            continue;
        }
        writeln!(llvm, "  %short{n} = icmp uge i64 %lane, %len{n}").unwrap();
        if short.is_empty() {
            short = format!("%short{n}");
        } else {
            writeln!(llvm, "  %anyshort{n} = or i1 {short}, %short{n}").unwrap();
            short = format!("%anyshort{n}");
        }
    }
    if short.is_empty() {
        short = "false".into();
    }
    writeln!(llvm, "  br i1 {short}, label %faulted, label %body").unwrap();
    llvm.push_str("faulted:\n  %faultlane = trunc i64 %lane to i32\n  %oldfault = atomicrmw umin ptr addrspace(1) %fault, i32 %faultlane monotonic, align 4\n  br label %exit\nbody:\n");
    let (storage_numbers, scalar_numbers) = gpu::llvm_gpu_parameter_numbers(kernel);
    gpu::emit_llvm_gpu_body(kernel, &mut llvm, &storage_numbers, &scalar_numbers)
        .map_err(shared_error)?;
    llvm.push_str("  br label %exit\nexit:\n  ret void\n}\n");
    llvm.push_str(&kernel_attributes(options.architecture, size, false));
    let requires_float_domain = kernel.value_types().contains(&Some(GpuType::F32))
        || bindings.iter().any(|b| b.element == GpuType::F32)
        || scalar_types.contains(&GpuType::F32);
    let fields: Vec<Value> = parameters
        .iter()
        .map(|p| {
            let mut field = json!({"offset":p.offset,"size":p.size,"alignment":p.alignment});
            match p.kind {
                AmdParameterKind::StoragePointer { binding } => {
                    field["kind"] = json!("storage-pointer");
                    field["binding"] = json!(binding);
                }
                AmdParameterKind::StorageLength { binding } => {
                    field["kind"] = json!("storage-length-u64");
                    field["binding"] = json!(binding);
                }
                AmdParameterKind::Scalar { parameter, ty } => {
                    field["kind"] = json!("scalar");
                    field["parameter"] = json!(parameter);
                    field["type"] = json!(ty.name());
                    field["wireType"] = json!(if ty == GpuType::Bool {
                        "u32"
                    } else {
                        ty.name()
                    });
                }
                AmdParameterKind::LogicalLength => field["kind"] = json!("logical-length-u32"),
                AmdParameterKind::FaultPointer => field["kind"] = json!("fault-pointer"),
            }
            field
        })
        .collect();
    let binding_json: Vec<Value> = bindings
        .iter()
        .map(|b| {
            let mut field = json!({"name":b.name,"element":b.element.name(),"access":if b.access == Access::Read {"read"} else {"read_write"},"initialized":true});
            if b.atomic {
                field["atomic"] = json!(true);
            }
            field
        })
        .collect();
    let mut contract = json!({
        "schemaVersion":1,"kind":"khan-amdgpu-kernel","abiVersion":"elementwise-amdgpu-0",
        "targetTriple":"amdgcn-amd-amdhsa","architecture":options.architecture.name(),"targetId":options.architecture.target_id(),"codeObjectVersion":4,
        "entryPoint":entry_point,"kernelDescriptor":format!("{entry_point}.kd"),"workgroupSize":[size,1,1],
        "dispatchContract":{"dimensions":1,"workgroupsY":1,"workgroupsZ":1,"workgroupsX":"ceil(logicalLength/workgroupSizeX)","mandatory":true},
        "parameterBytes":parameter_bytes,"parameterAlignment":8,"parameters":fields,"bindings":binding_json,
        "aliasPolicy":"disjoint-data-and-fault-allocations","zeroLength":"host-no-dispatch-no-allocation",
        "numericContract":{"floatMode":"portable-finite","requiresFloatDomain":requires_float_domain,"finiteDomain":"caller-assumed-finite-inputs-intermediates-outputs","domainProof":"not-proved","shaderFaultCoverage":"bounds-only","contraction":"off","requestedDenormals":"ieee","deviceDenormals":"not-qualified","integerMode":"explicit-modulo-32","signedZero":"numerically-equivalent"},
        "fault":{"kind":"bounds-min-lane-v0","initialValue":u32::MAX,"code":"R005","completion":"HSA-dispatch-completion-and-fault-readback","failedOutputs":"invalid"},
        "qualification":"not-qualified","runtime":"none","deviceLibraries":"none"
    });
    if has_atomics {
        // Emission only: the add is `atomicrmw add ... monotonic` at the LLVM default
        // (system) scope; no AMD device has executed it.
        contract["atomics"] = json!({"operation":"u32-add-modulo-2^32","order":"relaxed","scope":"system-llvm-default-device-superset","boundsCheck":"per-atomic-add-min-lane-fault","execution":"not-measured"});
    }
    let reflection = format!("{contract}\n");
    // Canonicalize even when downstream feature unification enables preserve_order.
    // Only concrete target fields differ between members of one package.
    let common = contract.as_object_mut().unwrap();
    common.remove("architecture");
    common.remove("targetId");
    common.insert("kind".into(), json!("khan-amdgpu-contract"));
    contract.sort_all_objects();
    let contract_identity = contract.to_string();
    let max_artifact_bytes = kernel.artifact_limit().min(MAX_BYTES);
    if llvm.len() > max_artifact_bytes || reflection.len() > max_artifact_bytes {
        return Err(error("A002", "AMDGPU artifact byte budget exhausted"));
    }
    Ok(AmdArtifact {
        llvm_ir: llvm,
        reflection,
        entry_point,
        architecture: options.architecture,
        workgroup_size: size,
        parameters,
        bindings,
        parameter_bytes,
        requires_float_domain,
        lds_bytes: 0,
        max_artifact_bytes,
        source_identity: Arc::clone(kernel.source_identity()),
        contract_identity,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmdToolIdentity {
    pub path: String,
    pub resolved_path: String,
    pub version: String,
    pub sha256: String,
}
/// Minted only after real llc/linker runs, ELF/metadata checks and identity rechecks.
#[derive(Clone, Debug)]
pub struct CompiledAmdArtifact {
    artifact: AmdArtifact,
    code_object: Vec<u8>,
    tools: Vec<AmdToolIdentity>,
    llvm_sha256: String,
    reflection_sha256: String,
    source_sha256: String,
    contract_sha256: String,
    object_sha256: String,
    code_object_sha256: String,
    hsa_metadata: Value,
}
impl CompiledAmdArtifact {
    pub fn artifact(&self) -> &AmdArtifact {
        &self.artifact
    }
    pub fn code_object(&self) -> &[u8] {
        &self.code_object
    }
    pub fn tool_identities(&self) -> &[AmdToolIdentity] {
        &self.tools
    }
    pub fn llvm_sha256(&self) -> &str {
        &self.llvm_sha256
    }
    pub fn reflection_sha256(&self) -> &str {
        &self.reflection_sha256
    }
    pub fn object_sha256(&self) -> &str {
        &self.object_sha256
    }
    pub fn code_object_sha256(&self) -> &str {
        &self.code_object_sha256
    }
    pub fn hsa_metadata(&self) -> &Value {
        &self.hsa_metadata
    }
    pub fn certificate(&self) -> Value {
        let tools: Vec<Value> = self.tools.iter().zip(["llc","ld.lld"]).map(|(t, role)| json!({"role":role,"path":t.path,"resolvedPath":t.resolved_path,"version":t.version,"sha256":t.sha256})).collect();
        json!({"schemaVersion":1,"kind":"khan-amdgpu-code-object","abiVersion":"elementwise-amdgpu-0",
            "architecture":self.artifact.architecture.name(),"targetId":self.artifact.architecture.target_id(),"entryPoint":self.artifact.entry_point,
            "codeObjectVersion":4,"sourceSha256":self.source_sha256,"contractSha256":self.contract_sha256,
            "llvmSha256":self.llvm_sha256,"reflectionSha256":self.reflection_sha256,"objectSha256":self.object_sha256,"codeObjectSha256":self.code_object_sha256,
            "tools":tools,"llcArguments":self.artifact.llc_args(),"linkerArguments":["-shared","--no-undefined"],"hsaMetadata":self.hsa_metadata,"qualification":"not-qualified"})
    }
}

/// An in-memory AOT package of sealed images for exact reviewed targets.
/// Digests identify content; they do not authenticate a publisher.
#[derive(Debug)]
pub struct AmdCodeObjectPackage {
    images: Vec<CompiledAmdArtifact>,
}
impl AmdCodeObjectPackage {
    pub fn new(mut images: Vec<CompiledAmdArtifact>) -> Result<Self, Diagnostic> {
        if images.is_empty() || images.len() > MAX_PACKAGE_IMAGES {
            return Err(tool_error("AMDGPU package image count budget"));
        }
        let mut total_bytes = 0usize;
        for (index, image) in images.iter().enumerate() {
            total_bytes = total_bytes
                .checked_add(image.code_object.len())
                .ok_or_else(|| tool_error("AMDGPU package byte budget"))?;
            if total_bytes > MAX_PACKAGE_BYTES {
                return Err(tool_error("AMDGPU package byte budget"));
            }
            if images[..index]
                .iter()
                .any(|previous| previous.artifact.architecture == image.artifact.architecture)
            {
                return Err(tool_error("duplicate AMDGPU package target"));
            }
            if !images[0].artifact.same_contract(&image.artifact) {
                return Err(tool_error(
                    "AMDGPU package checked source or contract mismatch",
                ));
            }
        }
        images.sort_unstable_by_key(|image| image.artifact.architecture.name());
        Ok(Self { images })
    }
    pub fn images(&self) -> &[CompiledAmdArtifact] {
        &self.images
    }
    pub fn select(
        &self,
        architecture: AmdArchitecture,
        expected: &AmdArtifact,
    ) -> Result<&CompiledAmdArtifact, Diagnostic> {
        if !self.images[0].artifact.same_contract(expected) {
            return Err(tool_error(
                "AMDGPU package expected checked source or contract mismatch",
            ));
        }
        self.images
            .iter()
            .find(|image| image.artifact.architecture == architecture)
            .ok_or_else(|| tool_error("AMDGPU package lacks exact target"))
    }
    pub fn manifest(&self) -> Value {
        let first = &self.images[0];
        let images: Vec<Value> = self
            .images
            .iter()
            .map(|image| image.certificate())
            .collect();
        json!({
            "schemaVersion":1,"kind":"khan-native-amdgpu-package","abiVersion":"elementwise-amdgpu-0",
            "sourceSha256":first.source_sha256,"contractSha256":first.contract_sha256,
            "runtimeCompilation":false,"qualification":"not-qualified","images":images
        })
    }
}
fn file_hash(path: &Path, limit: usize) -> Result<String, Diagnostic> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| tool_error(e.to_string()))?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(tool_error("AMDGPU pipeline file type/size limit"));
    }
    let mut file = std::fs::File::open(path).map_err(|e| tool_error(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 4096];
    let mut count = 0usize;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| tool_error(e.to_string()))?;
        if read == 0 {
            break;
        }
        count += read;
        if count > limit {
            return Err(tool_error("AMDGPU pipeline file byte budget"));
        }
        hasher.update(&buffer[..read]);
    }
    let mut hash = String::with_capacity(64);
    for byte in hasher.finalize() {
        write!(hash, "{byte:02x}").unwrap();
    }
    Ok(hash)
}
fn identity(
    work: &gpu::NvptxWork,
    path: &Path,
    linker: bool,
) -> Result<AmdToolIdentity, Diagnostic> {
    let mut command = Command::new(path);
    command.arg("--version");
    let version = work.run(command, None, MAX_BYTES).map_err(shared_error)?;
    let valid = if linker {
        version
            .lines()
            .any(|l| l.split_whitespace().take(2).eq(["LLD", TOOL_VERSION]))
    } else {
        version
            .lines()
            .any(|l| l.split_whitespace().eq(["LLVM", "version", TOOL_VERSION]))
            && version
                .lines()
                .any(|l| l.trim_start().starts_with("amdgcn "))
    };
    if !valid {
        return Err(tool_error(
            "AMDGPU pipeline requires exact LLVM/LLD 23.1.7 with AMDGCN support",
        ));
    }
    Ok(AmdToolIdentity {
        path: path.to_string_lossy().into_owned(),
        resolved_path: path
            .canonicalize()
            .map_err(|e| tool_error(e.to_string()))?
            .to_string_lossy()
            .into_owned(),
        version,
        sha256: work.sha256(path).map_err(shared_error)?,
    })
}
impl AmdArtifact {
    pub fn compile_code_object(
        &self,
        llc_path: &Path,
        linker_path: &Path,
    ) -> Result<CompiledAmdArtifact, Diagnostic> {
        let work = gpu::NvptxWork::create().map_err(shared_error)?;
        let llc = gpu::nvptx_executable(llc_path).map_err(shared_error)?;
        let linker = gpu::nvptx_executable(linker_path).map_err(shared_error)?;
        let tools = vec![
            identity(&work, &llc, false)?,
            identity(&work, &linker, true)?,
        ];
        let input = work.0.join("kernel.ll");
        let reflection = work.0.join("kernel.reflect.json");
        let object = work.0.join("kernel.o");
        let output = work.0.join("kernel.hsaco");
        std::fs::write(&input, &self.llvm_ir).map_err(|e| tool_error(e.to_string()))?;
        std::fs::write(&reflection, &self.reflection).map_err(|e| tool_error(e.to_string()))?;
        let llvm_sha256 = sha256_hex(self.llvm_ir.as_bytes());
        let reflection_sha256 = sha256_hex(self.reflection.as_bytes());
        let mut command = Command::new(&llc);
        command
            .args(self.llc_args())
            .arg(&input)
            .arg("-o")
            .arg(&object);
        work.run(command, Some(&object), self.max_artifact_bytes)
            .map_err(shared_error)?;
        let object_bytes =
            gpu::nvptx_read(&object, self.max_artifact_bytes).map_err(shared_error)?;
        let object_metadata = inspect_elf(&object_bytes, self, 1)?;
        let object_sha256 = sha256_hex(&object_bytes);
        drop(object_bytes);
        let mut command = Command::new(&linker);
        command
            .args(["-shared", "--no-undefined"])
            .arg(&object)
            .arg("-o")
            .arg(&output);
        work.run(command, Some(&output), self.max_artifact_bytes)
            .map_err(shared_error)?;
        let code_object =
            gpu::nvptx_read(&output, self.max_artifact_bytes).map_err(shared_error)?;
        let hsa_metadata = inspect_elf(&code_object, self, 3)?;
        if hsa_metadata != object_metadata {
            return Err(tool_error("linker changed bound HSA metadata"));
        }
        let code_object_sha256 = sha256_hex(&code_object);
        if identity(&work, &llc, false)? != tools[0]
            || identity(&work, &linker, true)? != tools[1]
            || file_hash(&input, self.max_artifact_bytes)? != llvm_sha256
            || file_hash(&reflection, self.max_artifact_bytes)? != reflection_sha256
            || file_hash(&object, self.max_artifact_bytes)? != object_sha256
            || file_hash(&output, self.max_artifact_bytes)? != code_object_sha256
        {
            return Err(tool_error(
                "AMDGPU tools or pipeline inputs/outputs changed during compilation",
            ));
        }
        Ok(CompiledAmdArtifact {
            artifact: self.clone(),
            code_object,
            tools,
            llvm_sha256,
            reflection_sha256,
            source_sha256: sha256_hex(&self.source_identity),
            contract_sha256: sha256_hex(self.contract_identity.as_bytes()),
            object_sha256,
            code_object_sha256,
            hsa_metadata,
        })
    }
}

fn slice(bytes: &[u8], offset: u64, size: u64) -> Result<&[u8], Diagnostic> {
    let start = usize::try_from(offset).map_err(|_| tool_error("ELF offset overflow"))?;
    let end = usize::try_from(
        offset
            .checked_add(size)
            .ok_or_else(|| tool_error("ELF range overflow"))?,
    )
    .map_err(|_| tool_error("ELF size overflow"))?;
    bytes
        .get(start..end)
        .ok_or_else(|| tool_error("truncated ELF range"))
}
fn uint(bytes: &[u8], offset: usize, size: usize) -> Result<u64, Diagnostic> {
    let mut result = 0;
    for (i, b) in slice(bytes, offset as u64, size as u64)?.iter().enumerate() {
        result |= (*b as u64) << (i * 8);
    }
    Ok(result)
}
#[derive(Clone, Copy)]
struct Section {
    kind: u64,
    flags: u64,
    address: u64,
    offset: u64,
    size: u64,
    link: usize,
    entry_size: u64,
}
/// The ELF section table, with every non-NOBITS range checked against the file.
fn read_sections(bytes: &[u8]) -> Result<Vec<Section>, Diagnostic> {
    let section_offset = uint(bytes, 40, 8)?;
    let count = uint(bytes, 60, 2)?;
    if count == 0 || count > 4096 {
        return Err(tool_error("ELF section count budget"));
    }
    let table = slice(bytes, section_offset, count * 64)?;
    let mut sections = Vec::with_capacity(count as usize);
    for row in table.as_chunks::<64>().0 {
        let section = Section {
            kind: uint(row, 4, 4)?,
            flags: uint(row, 8, 8)?,
            address: uint(row, 16, 8)?,
            offset: uint(row, 24, 8)?,
            size: uint(row, 32, 8)?,
            link: uint(row, 40, 4)? as usize,
            entry_size: uint(row, 56, 8)?,
        };
        if section.kind != 8 {
            slice(bytes, section.offset, section.size)?;
        }
        sections.push(section);
    }
    Ok(sections)
}
/// The one `NT_AMDGPU_METADATA` note of the code object, decoded with explicit limits.
fn read_metadata(bytes: &[u8], sections: &[Section]) -> Result<Option<Value>, Diagnostic> {
    let mut metadata = None;
    for section in sections.iter().filter(|section| section.kind == 7) {
        let data = slice(bytes, section.offset, section.size)?;
        let mut at = 0usize;
        while at < data.len() {
            let namesize = uint(data, at, 4)? as usize;
            let descsize = uint(data, at + 4, 4)? as usize;
            let note_kind = uint(data, at + 8, 4)?;
            at += 12;
            let name = slice(data, at as u64, namesize as u64)?;
            at = at
                .checked_add(namesize)
                .ok_or_else(|| tool_error("ELF note overflow"))?
                .div_ceil(4)
                * 4;
            let desc = slice(data, at as u64, descsize as u64)?;
            at = at
                .checked_add(descsize)
                .ok_or_else(|| tool_error("ELF note overflow"))?
                .div_ceil(4)
                * 4;
            if name == b"AMDGPU\0" && note_kind == 32 {
                if metadata.is_some() {
                    return Err(tool_error("duplicate HSA metadata"));
                }
                metadata = Some(decode_metadata(desc)?);
            }
        }
    }
    Ok(metadata)
}
fn inspect_elf(bytes: &[u8], artifact: &AmdArtifact, kind: u64) -> Result<Value, Diagnostic> {
    if slice(bytes, 0, 16)?[..9] != [0x7f, b'E', b'L', b'F', 2, 1, 1, 64, 2]
        || uint(bytes, 16, 2)? != kind
        || uint(bytes, 18, 2)? != 224
        || uint(bytes, 20, 4)? != 1
        || uint(bytes, 48, 4)? & 0xff != artifact.architecture.elf_machine() as u64
        || uint(bytes, 52, 2)? != 64
        || uint(bytes, 58, 2)? != 64
    {
        return Err(tool_error(
            "ELF HSA ABI/target/type disagrees with sealed artifact",
        ));
    }
    // Each reviewed target carries exactly its sealed XNACK/SRAMECC feature setting.
    let features = uint(bytes, 48, 4)? & 0xf00;
    if features != artifact.architecture.elf_feature_flags() as u64 {
        return Err(tool_error(
            "ELF XNACK/SRAMECC feature disagrees with sealed target",
        ));
    }
    let mut executable_loads = Vec::new();
    if kind == 3 {
        let count = uint(bytes, 56, 2)?;
        if count == 0 || count > 64 || uint(bytes, 54, 2)? != 56 {
            return Err(tool_error("HSA code object program-header budget/shape"));
        }
        for row in slice(bytes, uint(bytes, 32, 8)?, count * 56)?
            .as_chunks::<56>()
            .0
        {
            if uint(row, 0, 4)? == 1 {
                let file_size = uint(row, 32, 8)?;
                if file_size > uint(row, 40, 8)? {
                    return Err(tool_error("ELF load segment size"));
                }
                slice(bytes, uint(row, 8, 8)?, file_size)?;
                if uint(row, 4, 4)? & 1 != 0 && file_size > 0 {
                    executable_loads.push((uint(row, 16, 8)?, file_size));
                }
            }
        }
        if executable_loads.is_empty() {
            return Err(tool_error("HSA code object lacks executable load segment"));
        }
    }
    let sections = read_sections(bytes)?;
    let metadata = read_metadata(bytes, &sections)?;
    let mut descriptor = None;
    let descriptor_name = format!("{}.kd", artifact.entry_point);
    let mut entry_address = None;
    let mut descriptor_entry = None;
    for section in &sections {
        if section.kind == 2 || section.kind == 11 {
            if section.entry_size != 24 || section.size % 24 != 0 {
                return Err(tool_error("invalid ELF symbol table"));
            }
            let strings = sections
                .get(section.link)
                .ok_or_else(|| tool_error("ELF symbol string table missing"))?;
            if strings.kind != 3 {
                return Err(tool_error("ELF symbol names lack string table"));
            }
            let names = slice(bytes, strings.offset, strings.size)?;
            for row in slice(bytes, section.offset, section.size)?
                .as_chunks::<24>()
                .0
            {
                let index = uint(row, 0, 4)? as usize;
                let tail = names
                    .get(index..)
                    .ok_or_else(|| tool_error("ELF symbol name offset"))?;
                let end = tail
                    .iter()
                    .position(|b| *b == 0)
                    .ok_or_else(|| tool_error("unterminated ELF symbol"))?;
                let name = std::str::from_utf8(&tail[..end])
                    .map_err(|_| tool_error("non-UTF8 ELF symbol"))?;
                let section_index = uint(row, 6, 2)? as usize;
                if kind == 3 && section_index == 0 && !name.is_empty() {
                    return Err(tool_error("undefined symbol in HSA code object"));
                }
                if name == artifact.entry_point || name == descriptor_name {
                    let target = sections
                        .get(section_index)
                        .ok_or_else(|| tool_error("ELF kernel symbol section"))?;
                    let value = uint(row, 8, 8)?;
                    let relative = value
                        .checked_sub(target.address)
                        .ok_or_else(|| tool_error("ELF symbol address"))?;
                    if name == artifact.entry_point {
                        if row[4] & 15 != 2 || target.flags & 4 == 0 || uint(row, 16, 8)? == 0 {
                            return Err(tool_error("ELF kernel entry is not executable function"));
                        }
                        slice(
                            slice(bytes, target.offset, target.size)?,
                            relative,
                            uint(row, 16, 8)?,
                        )?;
                        entry_address = Some(value);
                    } else {
                        if row[4] & 15 != 1
                            || uint(row, 16, 8)? != 64
                            || target.flags & 2 == 0
                            || value % 64 != 0
                        {
                            return Err(tool_error("ELF kernel descriptor shape"));
                        }
                        let data = slice(slice(bytes, target.offset, target.size)?, relative, 64)?;
                        if uint(data, 0, 4)? != u64::from(artifact.lds_bytes)
                            || uint(data, 8, 4)? != artifact.parameter_bytes as u64
                        {
                            return Err(tool_error("HSA descriptor group/kernarg layout mismatch"));
                        }
                        let rsrc1 = uint(data, 48, 4)?;
                        // GFX12 has no IEEE-mode or DX10-clamp control: operations are always
                        // IEEE-compliant and rsrc1 bit 21 is the round-robin enable.
                        let ieee_bit = artifact.architecture.has_ieee_mode_bit();
                        if artifact.requires_float_domain
                            && ((rsrc1 >> 12) & 3 != 0
                                || (rsrc1 >> 14) & 3 != 0
                                || (rsrc1 >> 16) & 3 != 3
                                || (rsrc1 >> 18) & 3 != 3
                                || rsrc1 & (1 << 21) != 0
                                || (ieee_bit && rsrc1 & (1 << 23) == 0))
                        {
                            return Err(tool_error(
                                "HSA descriptor float rounding/denormal/IEEE mode mismatch",
                            ));
                        }
                        if kind == 3 {
                            let delta = uint(data, 16, 8)? as i64;
                            let code = value
                                .checked_add_signed(delta)
                                .ok_or_else(|| tool_error("HSA descriptor entry overflow"))?;
                            descriptor_entry = Some(code);
                            if code % 256 != 0
                                || !executable_loads
                                    .iter()
                                    .any(|(base, size)| code >= *base && code - base < *size)
                            {
                                return Err(tool_error(
                                    "HSA descriptor entry lacks aligned executable load mapping",
                                ));
                            }
                            if !sections.iter().any(|s| {
                                s.flags & 4 != 0 && code >= s.address && code - s.address < s.size
                            }) {
                                return Err(tool_error(
                                    "HSA descriptor does not point to executable code",
                                ));
                            }
                        }
                        if descriptor.is_some_and(|previous| previous != data) {
                            return Err(tool_error("conflicting HSA descriptors"));
                        }
                        descriptor = Some(data);
                    }
                }
            }
        }
    }
    if entry_address.is_none() || descriptor.is_none() {
        return Err(tool_error("HSA kernel entry/descriptor missing"));
    }
    if kind == 3 && descriptor_entry != entry_address {
        return Err(tool_error(
            "HSA descriptor entry differs from named kernel function",
        ));
    }
    let metadata = metadata.ok_or_else(|| tool_error("HSA metadata missing"))?;
    check_metadata(&metadata, artifact)?;
    Ok(metadata)
}
fn check_metadata(metadata: &Value, artifact: &AmdArtifact) -> Result<(), Diagnostic> {
    if metadata["amdhsa.version"] != json!([1, 1])
        || metadata["amdhsa.target"]
            .as_str()
            .map(AmdArchitecture::canonical_target_id)
            .as_deref()
            != Some(artifact.architecture.target_id())
    {
        return Err(tool_error("HSA metadata version/target mismatch"));
    }
    let kernels = metadata["amdhsa.kernels"]
        .as_array()
        .ok_or_else(|| tool_error("HSA kernels missing"))?;
    if kernels.len() != 1 {
        return Err(tool_error("HSA kernel count mismatch"));
    }
    let k = &kernels[0];
    if k[".name"] != artifact.entry_point
        || k[".symbol"] != format!("{}.kd", artifact.entry_point)
        || k[".kernarg_segment_size"].as_u64() != Some(artifact.parameter_bytes as u64)
        || k[".kernarg_segment_align"].as_u64() != Some(8)
        || k[".reqd_workgroup_size"] != json!([artifact.workgroup_size, 1, 1])
        || k[".max_flat_workgroup_size"].as_u64() != Some(artifact.workgroup_size as u64)
        || k[".wavefront_size"].as_u64() != Some(artifact.architecture.wavefront_size())
    {
        return Err(tool_error("HSA metadata entry/kernarg/workgroup mismatch"));
    }
    let args = k[".args"]
        .as_array()
        .ok_or_else(|| tool_error("HSA arguments missing"))?;
    if args.len() != artifact.parameters.len() {
        return Err(tool_error("HSA argument count mismatch"));
    }
    for (arg, p) in args.iter().zip(&artifact.parameters) {
        let pointer = matches!(
            p.kind,
            AmdParameterKind::StoragePointer { .. } | AmdParameterKind::FaultPointer
        );
        if arg[".offset"].as_u64() != Some(p.offset as u64)
            || arg[".size"].as_u64() != Some(p.size as u64)
            || arg[".value_kind"] != if pointer { "global_buffer" } else { "by_value" }
            || (pointer && arg[".address_space"] != "global")
        {
            return Err(tool_error("HSA argument layout/address-space mismatch"));
        }
    }
    Ok(())
}

/// Decode LLVM's finite metadata subset with explicit depth, node and byte limits.
fn decode_metadata(bytes: &[u8]) -> Result<Value, Diagnostic> {
    struct Decoder<'a> {
        bytes: &'a [u8],
        at: usize,
        nodes: usize,
    }
    impl Decoder<'_> {
        fn take(&mut self, n: usize) -> Result<&[u8], Diagnostic> {
            let out = slice(self.bytes, self.at as u64, n as u64)?;
            self.at += n;
            Ok(out)
        }
        fn number(&mut self, n: usize) -> Result<u64, Diagnostic> {
            let mut value = 0u64;
            for b in self.take(n)? {
                value = (value << 8) | *b as u64;
            }
            Ok(value)
        }
        fn value(&mut self, depth: usize) -> Result<Value, Diagnostic> {
            self.nodes += 1;
            if depth > 16 || self.nodes > 65536 {
                return Err(tool_error("HSA metadata nesting/node budget"));
            }
            let tag = self.number(1)? as u8;
            let (kind, len) = match tag {
                0x00..=0x7f => return Ok(json!(tag)),
                0xe0..=0xff => return Ok(json!(tag as i8)),
                0xc0 => return Ok(Value::Null),
                0xc2 | 0xc3 => return Ok(json!(tag == 0xc3)),
                0xcc..=0xcf => return Ok(json!(self.number(1 << (tag - 0xcc))?)),
                0xd0..=0xd3 => {
                    let bits = 8usize << (tag - 0xd0);
                    let value = self.number(bits / 8)?;
                    return Ok(json!(((value << (64 - bits)) as i64) >> (64 - bits)));
                }
                0xa0..=0xbf => (0, (tag & 31) as usize),
                0xd9..=0xdb => (0, self.number(1 << (tag - 0xd9))? as usize),
                0x90..=0x9f => (1, (tag & 15) as usize),
                0xdc => (1, self.number(2)? as usize),
                0xdd => (1, self.number(4)? as usize),
                0x80..=0x8f => (2, (tag & 15) as usize),
                0xde => (2, self.number(2)? as usize),
                0xdf => (2, self.number(4)? as usize),
                _ => return Err(tool_error("unsupported HSA metadata encoding")),
            };
            if len > 65536 {
                return Err(tool_error("HSA metadata collection budget"));
            }
            match kind {
                0 => Ok(json!(
                    std::str::from_utf8(self.take(len)?)
                        .map_err(|_| tool_error("non-UTF8 HSA metadata"))?
                )),
                1 => {
                    let mut values = Vec::with_capacity(len);
                    for _ in 0..len {
                        values.push(self.value(depth + 1)?);
                    }
                    Ok(Value::Array(values))
                }
                _ => {
                    let mut values = serde_json::Map::new();
                    for _ in 0..len {
                        let key = self
                            .value(depth + 1)?
                            .as_str()
                            .ok_or_else(|| tool_error("HSA metadata map key"))?
                            .to_owned();
                        if values.insert(key, self.value(depth + 1)?).is_some() {
                            return Err(tool_error("duplicate HSA metadata key"));
                        }
                    }
                    Ok(Value::Object(values))
                }
            }
        }
    }
    let mut decoder = Decoder {
        bytes,
        at: 0,
        nodes: 0,
    };
    let value = decoder.value(0)?;
    if decoder.at != bytes.len() {
        return Err(tool_error("trailing HSA metadata bytes"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_elf_and_metadata_fail_closed() {
        let kernel = gpu::compile(
            "kernel k(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}",
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        let artifact = emit(
            &kernel,
            &AmdOptions {
                architecture: AmdArchitecture::Gfx900,
            },
        )
        .unwrap();
        for bytes in [vec![], vec![0; 64], b"not an ELF HSA code object".to_vec()] {
            assert!(inspect_elf(&bytes, &artifact, 3).is_err());
        }
        for bytes in [
            vec![0xc1],
            vec![0x81, 0xa1, b'x'],
            vec![0x80, 0x00],
            vec![0xdf, 0xff, 0xff, 0xff, 0xff],
        ] {
            assert!(decode_metadata(&bytes).is_err());
        }
        assert!(
            check_metadata(
                &json!({"amdhsa.version":[1,1],"amdhsa.target":"wrong"}),
                &artifact
            )
            .is_err()
        );
    }
}
