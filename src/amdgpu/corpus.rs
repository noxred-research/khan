//! AMDGPU port of the shared portable kernel corpus (u32 histogram, reduce and scan DAGs,
//! f32 transpose, tiled matmul). Planning, pass order, grid shapes, resources and fault
//! classes come unchanged from the checked NVPTX-side `NativeProgram`; only the kernel text
//! is translated, line by line and failing closed, from NVVM spellings to AMDGPU spellings:
//!
//! * `llvm.nvvm.read.ptx.sreg.{tid,ctaid}.{x,y,z}` become `llvm.amdgcn.workitem.id.*` and
//!   `llvm.amdgcn.workgroup.id.*`;
//! * `llvm.nvvm.barrier.cta.sync.aligned.all` becomes a workgroup-scope release fence,
//!   `llvm.amdgcn.s.barrier`, and a workgroup-scope acquire fence (the barrier intrinsic alone
//!   orders no memory, so the fences carry the LDS visibility the NVVM barrier provides);
//! * convergence-control tokens are dropped: the kernels contain no loop that skips a barrier
//!   for some lanes, and every barrier sits behind a join every lane reaches;
//! * `ptx_kernel` entry points and `nvvm.reqntid` become `amdgpu_kernel` with the shared
//!   [`super::kernel_attributes`] and a required workgroup size.
//!
//! Nothing here executes on an AMD device. A produced code object proves only that the pinned
//! `llc` and `ld.lld` accept the translation and that its HSA metadata matches the sealed
//! contract.
use super::{
    AmdArchitecture, AmdArtifact, AmdBinding, AmdParameter, AmdParameterKind, CompiledAmdArtifact,
    MAX_BYTES, kernel_attributes, tool_error,
};
use crate::{
    Diagnostic,
    digest::sha256_hex,
    gpu::{Access, GpuType, NvptxArtifact, NvptxParameterKind},
    gpu_native_collective::{Family, FaultClass, NativeProgram, Pass, Resource},
};
use serde_json::json;
use std::{path::Path, sync::Arc};

const TRIPLE: &str = "target triple = \"amdgcn-amd-amdhsa\"\n";

/// A translated pass kernel plus its static facts, before any tool runs.
#[derive(Clone, Debug)]
pub struct TranslatedKernel {
    pub artifact: AmdArtifact,
    /// Workgroup barriers in the LLVM text (each one is a fence/`s.barrier`/fence triple).
    pub barriers: usize,
    /// Statically allocated LDS bytes the HSA descriptor must declare.
    pub lds_bytes: u32,
}

/// Sealed multi-pass program for one AMDGPU target. Only [`port`] constructs it.
#[derive(Clone, Debug)]
pub struct AmdProgram {
    family: Family,
    architecture: AmdArchitecture,
    inputs: usize,
    resources: Vec<Resource>,
    passes: Vec<Pass>,
    kernels: Vec<TranslatedKernel>,
    fault: Option<(FaultClass, u32)>,
    source_sha256: String,
}
impl AmdProgram {
    pub fn family(&self) -> Family {
        self.family
    }
    pub fn architecture(&self) -> AmdArchitecture {
        self.architecture
    }
    pub fn inputs(&self) -> usize {
        self.inputs
    }
    pub fn resources(&self) -> &[Resource] {
        &self.resources
    }
    pub fn passes(&self) -> &[Pass] {
        &self.passes
    }
    pub fn kernels(&self) -> &[TranslatedKernel] {
        &self.kernels
    }
    pub fn fault(&self) -> Option<(FaultClass, u32)> {
        self.fault
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    /// Run the pinned `llc` and `ld.lld` over every kernel; real code objects only.
    pub fn compile(&self, llc: &Path, linker: &Path) -> Result<CompiledAmdProgram, Diagnostic> {
        let images = self
            .kernels
            .iter()
            .map(|kernel| kernel.artifact.compile_code_object(llc, linker))
            .collect::<Result<Vec<_>, _>>()?;
        let mut identity = format!(
            "{}|{}|{}|{:?}|{:?}|{:?}",
            self.family.as_str(),
            self.architecture.name(),
            self.source_sha256,
            self.resources,
            self.passes,
            self.fault
        );
        for image in &images {
            identity.push('|');
            identity.push_str(image.code_object_sha256());
        }
        Ok(CompiledAmdProgram {
            program: self.clone(),
            images,
            sha256: sha256_hex(identity.as_bytes()),
        })
    }
}

/// Real code objects for every kernel of one sealed program.
#[derive(Clone, Debug)]
pub struct CompiledAmdProgram {
    program: AmdProgram,
    images: Vec<CompiledAmdArtifact>,
    sha256: String,
}
impl CompiledAmdProgram {
    pub fn program(&self) -> &AmdProgram {
        &self.program
    }
    pub fn images(&self) -> &[CompiledAmdArtifact] {
        &self.images
    }
    /// Digest over family, target, source identity, plan and every code-object digest.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

fn sreg(name: &str) -> Option<&'static str> {
    Some(match name {
        "tid.x" => "llvm.amdgcn.workitem.id.x",
        "tid.y" => "llvm.amdgcn.workitem.id.y",
        "tid.z" => "llvm.amdgcn.workitem.id.z",
        "ctaid.x" => "llvm.amdgcn.workgroup.id.x",
        "ctaid.y" => "llvm.amdgcn.workgroup.id.y",
        "ctaid.z" => "llvm.amdgcn.workgroup.id.z",
        _ => return None,
    })
}

/// `[N x i32]` or `[N x float]` word count of a workgroup-memory global.
fn lds_words(line: &str) -> Result<u32, Diagnostic> {
    let open = line
        .find("global [")
        .ok_or_else(|| tool_error("workgroup memory global has no array type"))?
        + "global [".len();
    let rest = &line[open..];
    let (count, element) = rest
        .split_once(" x ")
        .ok_or_else(|| tool_error("workgroup memory array type is malformed"))?;
    if !(element.starts_with("i32]") || element.starts_with("float]")) {
        return Err(tool_error("workgroup memory element must be a 32-bit word"));
    }
    count
        .parse::<u32>()
        .map_err(|_| tool_error("workgroup memory array length is not a number"))
}

/// Translate one NVPTX pass kernel text. Any remaining NVVM or convergence construct is an
/// error: the translation is exhaustive over the constructs the NVPTX corpus emits.
fn translate_text(
    nvptx: &str,
    architecture: AmdArchitecture,
    workgroup_size: u32,
) -> Result<(String, usize, u32), Diagnostic> {
    let mut out = String::from(
        "; Khan collective-amdgpu-0 port of the checked NVPTX corpus pass; no hardware qualification.\n",
    );
    out.push_str(TRIPLE);
    let mut barriers = 0usize;
    let mut lds_bytes = 0u32;
    let mut convergent = false;
    let mut defined = false;
    for line in nvptx.lines() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with("target triple") {
            continue;
        }
        if trimmed.starts_with("declare token @llvm.experimental.convergence")
            || trimmed.contains("call token @llvm.experimental.convergence")
        {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("declare i32 @llvm.nvvm.read.ptx.sreg.") {
            let name = rest
                .strip_suffix("()")
                .and_then(sreg)
                .ok_or_else(|| tool_error("unsupported NVVM special register in corpus kernel"))?;
            out.push_str(&format!("declare i32 @{name}()\n"));
            continue;
        }
        if trimmed.starts_with("declare void @llvm.nvvm.barrier.cta.sync.aligned.all") {
            out.push_str("declare void @llvm.amdgcn.s.barrier()\n");
            continue;
        }
        if trimmed.contains("@llvm.nvvm.barrier.cta.sync.aligned.all") {
            barriers += 1;
            out.push_str(&format!(
                "{indent}fence syncscope(\"workgroup\") release\n{indent}call void @llvm.amdgcn.s.barrier()\n{indent}fence syncscope(\"workgroup\") acquire\n"
            ));
            continue;
        }
        if trimmed.starts_with("define ptx_kernel void") {
            if defined {
                return Err(tool_error("corpus pass defines more than one kernel"));
            }
            defined = true;
            convergent = trimmed.contains(" convergent ");
            let marker = format!("\"nvvm.reqntid\"=\"{workgroup_size},1,1\"");
            let header = trimmed
                .replace("define ptx_kernel void", "define amdgpu_kernel void")
                .replace(" convergent ", " ")
                .replace(&marker, "#0 !reqd_work_group_size !0");
            if header.contains("nvvm") {
                return Err(tool_error(
                    "corpus kernel header has unexpected NVVM attributes",
                ));
            }
            out.push_str(&header);
            out.push('\n');
            continue;
        }
        if trimmed.starts_with('@') && trimmed.contains("addrspace(3) global") {
            lds_bytes = lds_bytes
                .checked_add(lds_words(trimmed)? * 4)
                .ok_or_else(|| tool_error("workgroup memory size overflow"))?;
        }
        let mut translated = line.to_owned();
        for name in ["tid.x", "tid.y", "tid.z", "ctaid.x", "ctaid.y", "ctaid.z"] {
            translated = translated.replace(
                &format!("@llvm.nvvm.read.ptx.sreg.{name}()"),
                &format!("@{}()", sreg(name).expect("listed register")),
            );
        }
        if translated.contains("nvvm") || translated.contains("convergencectrl") {
            return Err(tool_error(
                "corpus kernel keeps an unsupported NVVM construct",
            ));
        }
        out.push_str(&translated);
        out.push('\n');
    }
    if !defined {
        return Err(tool_error("corpus pass has no kernel definition"));
    }
    out.push_str(&kernel_attributes(architecture, workgroup_size, convergent));
    Ok((out, barriers, lds_bytes))
}

fn translate_kernel(
    nvptx: &NvptxArtifact,
    family: &str,
    architecture: AmdArchitecture,
    program_identity: &str,
) -> Result<TranslatedKernel, Diagnostic> {
    let size = nvptx.workgroup_size();
    let (llvm, barriers, lds_bytes) = translate_text(nvptx.llvm_ir(), architecture, size)?;
    let mut parameters = Vec::new();
    for p in nvptx.parameters() {
        let kind = match p.kind {
            NvptxParameterKind::StoragePointer { binding } => {
                AmdParameterKind::StoragePointer { binding }
            }
            NvptxParameterKind::StorageLength { binding } => {
                AmdParameterKind::StorageLength { binding }
            }
            NvptxParameterKind::Scalar { parameter, ty } => {
                AmdParameterKind::Scalar { parameter, ty }
            }
            NvptxParameterKind::LogicalLength => AmdParameterKind::LogicalLength,
            NvptxParameterKind::FaultPointer => AmdParameterKind::FaultPointer,
        };
        parameters.push(AmdParameter {
            kind,
            offset: p.offset,
            size: p.size,
            alignment: p.alignment,
        });
    }
    let bindings: Vec<AmdBinding> = nvptx
        .bindings()
        .iter()
        .map(|b| AmdBinding {
            name: b.name.clone(),
            element: b.element,
            access: b.access,
            atomic: b.atomic,
        })
        .collect();
    let parameter_bytes = parameters
        .last()
        .map_or(0, |p| (p.offset + p.size).div_ceil(8) * 8);
    let entry_point = nvptx.entry_point().to_owned();
    let fields: Vec<serde_json::Value> = parameters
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
    let binding_json: Vec<serde_json::Value> = bindings
        .iter()
        .map(|b| {
            json!({"name":b.name,"element":b.element.name(),
                "access":if b.access == Access::Read {"read"} else {"read_write"},"initialized":true})
        })
        .collect();
    let requires_float_domain = nvptx.requires_float_domain();
    let mut contract = json!({
        "schemaVersion":1,"kind":"khan-amdgpu-kernel","abiVersion":"collective-amdgpu-0",
        "family":family,"targetTriple":"amdgcn-amd-amdhsa",
        "architecture":architecture.name(),"targetId":architecture.target_id(),"codeObjectVersion":4,
        "entryPoint":entry_point,"kernelDescriptor":format!("{entry_point}.kd"),
        "workgroupSize":[size,1,1],"ldsBytes":lds_bytes,
        "barriers":{"count":barriers,"scope":"workgroup","lowering":"release-fence,s_barrier,acquire-fence","convergenceTokens":"none"},
        "dispatchContract":{"dimensions":"grid-from-sealed-plan","mandatory":true},
        "parameterBytes":parameter_bytes,"parameterAlignment":8,"parameters":fields,"bindings":binding_json,
        "aliasPolicy":"disjoint-data-and-fault-allocations","zeroLength":"host-no-dispatch-no-allocation",
        "numericContract":{"floatMode":"portable-finite","requiresFloatDomain":requires_float_domain,"contraction":"off","requestedDenormals":"ieee","deviceDenormals":"not-qualified","integerMode":"explicit-modulo-32"},
        "fault":{"kind":"min-logical-key-v0","initialValue":u32::MAX,"completion":"HSA-dispatch-completion-and-fault-readback","failedOutputs":"invalid"},
        "qualification":"not-qualified","runtime":"none","deviceLibraries":"none"
    });
    let reflection = format!("{contract}\n");
    let common = contract.as_object_mut().expect("contract is an object");
    common.remove("architecture");
    common.remove("targetId");
    common.insert("kind".into(), json!("khan-amdgpu-contract"));
    contract.sort_all_objects();
    let contract_identity = contract.to_string();
    if llvm.len() > MAX_BYTES || reflection.len() > MAX_BYTES {
        return Err(tool_error("AMDGPU corpus artifact byte budget exhausted"));
    }
    let artifact = AmdArtifact {
        llvm_ir: llvm,
        reflection,
        entry_point,
        architecture,
        workgroup_size: size,
        parameters,
        bindings,
        parameter_bytes,
        requires_float_domain,
        lds_bytes,
        max_artifact_bytes: MAX_BYTES,
        source_identity: Arc::from(format!("{family}|{program_identity}").into_bytes()),
        contract_identity,
    };
    Ok(TranslatedKernel {
        artifact,
        barriers,
        lds_bytes,
    })
}

/// Port a checked NVPTX-side program to one AMDGPU target. Pass order, grids, resources,
/// scalars and fault classes are copied; only kernel text is translated.
pub fn port(
    program: &NativeProgram,
    architecture: AmdArchitecture,
) -> Result<AmdProgram, Diagnostic> {
    let family = program.family();
    let mut kernels = Vec::with_capacity(program.kernels().len());
    for kernel in program.kernels() {
        kernels.push(translate_kernel(
            kernel,
            family.as_str(),
            architecture,
            program.source_sha256(),
        )?);
    }
    Ok(AmdProgram {
        family,
        architecture,
        inputs: program.inputs(),
        resources: program.resources().to_vec(),
        passes: program.passes().to_vec(),
        kernels,
        fault: program.fault(),
        source_sha256: program.source_sha256().to_owned(),
    })
}
