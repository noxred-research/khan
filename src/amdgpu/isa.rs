//! ISA inspection of sealed AMDGPU code objects through the pinned `llvm-objdump`.
//!
//! The report is static evidence about the instructions the pinned backend produced: which
//! wavefront size and workgroup barrier lowering it chose, how the local data share is used
//! and ordered around barriers, and the register and memory resources the HSA metadata
//! declares. It says nothing about speed, occupancy on a device, or correctness on hardware.
use super::{AmdArchitecture, CompiledAmdArtifact, MAX_BYTES, shared_error, tool_error};
use crate::{Diagnostic, digest::sha256_hex, gpu};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, process::Command};

/// Register, memory and launch resources the HSA metadata declares for the kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resources {
    pub vgprs: u64,
    pub sgprs: u64,
    pub agprs: u64,
    pub lds_bytes: u64,
    pub private_bytes: u64,
    pub kernarg_bytes: u64,
    pub wavefront_size: u64,
    pub max_flat_workgroup_size: u64,
    pub vgpr_spills: u64,
    pub sgpr_spills: u64,
}

/// Static facts extracted from the disassembly of one kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsaReport {
    pub architecture: AmdArchitecture,
    pub entry_point: String,
    pub instruction_count: usize,
    /// Every mnemonic with its occurrence count, in sorted order.
    pub mnemonics: BTreeMap<String, usize>,
    /// Instruction indexes of workgroup barrier events: `s_barrier`, or `s_barrier_signal` on
    /// GFX12, where the barrier is split into a signal and a separate wait.
    pub barrier_instructions: Vec<usize>,
    /// Number of `s_barrier_wait` instructions (GFX12 only; one per signal).
    pub barrier_waits: usize,
    /// For every barrier that follows an LDS write: whether an LDS completion wait
    /// (`s_waitcnt lgkmcnt(0)`, or on GFX12 a `s_wait_dscnt`/`s_wait_loadcnt_dscnt` of zero) lies
    /// between that write and the barrier.
    pub lds_drained_before_barrier: Vec<bool>,
    pub lds_reads: usize,
    pub lds_writes: usize,
    pub global_atomics: usize,
    pub matrix_instructions: usize,
    /// Floating-point fused or multiply-add instructions (`v_fma_f32`, `v_mad_f32`, ...);
    /// integer multiply-adds used for addressing are not counted.
    pub float_fused_ops: usize,
    pub branches: usize,
    pub resources: Resources,
    pub disassembly_sha256: String,
}

fn field(kernel: &Value, key: &str) -> u64 {
    kernel[key].as_u64().unwrap_or(0)
}

fn is_lds_wait(text: &str) -> bool {
    let mut parts = text.split_whitespace();
    let mnemonic = parts.next().unwrap_or("");
    (mnemonic == "s_waitcnt" && text.contains("lgkmcnt(0)"))
        || (mnemonic.starts_with("s_wait_")
            && mnemonic.ends_with("dscnt")
            && parts.next() == Some("0x0"))
}

fn is_float_fused(mnemonic: &str) -> bool {
    ["v_fma", "v_fmac", "v_mad", "v_mac", "v_pk_fma", "v_pk_mad"]
        .iter()
        .any(|prefix| mnemonic.starts_with(prefix))
        && (mnemonic.contains("f32") || mnemonic.contains("f16") || mnemonic.contains("f64"))
}

/// Disassemble the sealed code object with `llvm-objdump` and extract the report.
pub fn inspect(image: &CompiledAmdArtifact, objdump: &Path) -> Result<IsaReport, Diagnostic> {
    let work = gpu::NvptxWork::create().map_err(shared_error)?;
    let tool = gpu::nvptx_executable(objdump).map_err(shared_error)?;
    let architecture = image.artifact().architecture();
    let file = work.0.join("kernel.hsaco");
    std::fs::write(&file, image.code_object()).map_err(|e| tool_error(e.to_string()))?;
    let mut command = Command::new(&tool);
    command
        .args(["-d", "--no-show-raw-insn"])
        .arg(format!("--mcpu={}", architecture.name()))
        .arg(&file);
    let text = work.run(command, None, MAX_BYTES).map_err(shared_error)?;
    let _ = std::fs::remove_dir_all(&work.0);
    let mut mnemonics = BTreeMap::<String, usize>::new();
    let mut barrier_instructions = Vec::new();
    let mut barrier_waits = 0usize;
    let mut float_fused_ops = 0usize;
    let mut lds_drained_before_barrier = Vec::new();
    let (mut lds_reads, mut lds_writes, mut global_atomics) = (0, 0, 0);
    let (mut matrix_instructions, mut branches) = (0, 0);
    let mut index = 0usize;
    let mut last_lds_write: Option<usize> = None;
    let mut drained_since_write = true;
    for line in text.lines() {
        if !line.starts_with('\t') {
            continue;
        }
        let instruction = line.split("//").next().unwrap_or("").trim();
        if instruction.is_empty() {
            continue;
        }
        let mnemonic = instruction.split_whitespace().next().unwrap_or("");
        // LLVM 23's llvm-objdump prints the code object's target as a leading directive; it is
        // not an instruction.
        if mnemonic == ".amdgcn_target" {
            continue;
        }
        *mnemonics.entry(mnemonic.to_owned()).or_default() += 1;
        if is_lds_wait(instruction) {
            drained_since_write = true;
        }
        if mnemonic == "s_barrier_wait" {
            barrier_waits += 1;
        }
        if is_float_fused(mnemonic) {
            float_fused_ops += 1;
        }
        if mnemonic == "s_barrier" || mnemonic == "s_barrier_signal" {
            barrier_instructions.push(index);
            if last_lds_write.is_some() {
                lds_drained_before_barrier.push(drained_since_write);
            }
            last_lds_write = None;
        }
        if mnemonic.starts_with("ds_read") || mnemonic.starts_with("ds_load") {
            lds_reads += 1;
        }
        if mnemonic.starts_with("ds_write") || mnemonic.starts_with("ds_store") {
            lds_writes += 1;
            last_lds_write = Some(index);
            drained_since_write = false;
        }
        if mnemonic.contains("atomic") && !mnemonic.starts_with("ds_") {
            global_atomics += 1;
        }
        if mnemonic.starts_with("v_mfma")
            || mnemonic.starts_with("v_wmma")
            || mnemonic.starts_with("v_smfmac")
        {
            matrix_instructions += 1;
        }
        if mnemonic.starts_with("s_cbranch") || mnemonic.starts_with("s_branch") {
            branches += 1;
        }
        index += 1;
    }
    if index == 0 {
        return Err(tool_error("llvm-objdump produced no instructions"));
    }
    let kernel = &image.hsa_metadata()["amdhsa.kernels"][0];
    let resources = Resources {
        vgprs: field(kernel, ".vgpr_count"),
        sgprs: field(kernel, ".sgpr_count"),
        agprs: field(kernel, ".agpr_count"),
        lds_bytes: field(kernel, ".group_segment_fixed_size"),
        private_bytes: field(kernel, ".private_segment_fixed_size"),
        kernarg_bytes: field(kernel, ".kernarg_segment_size"),
        wavefront_size: field(kernel, ".wavefront_size"),
        max_flat_workgroup_size: field(kernel, ".max_flat_workgroup_size"),
        vgpr_spills: field(kernel, ".vgpr_spill_count"),
        sgpr_spills: field(kernel, ".sgpr_spill_count"),
    };
    Ok(IsaReport {
        architecture,
        entry_point: image.artifact().entry_point().to_owned(),
        instruction_count: index,
        mnemonics,
        barrier_instructions,
        barrier_waits,
        lds_drained_before_barrier,
        lds_reads,
        lds_writes,
        global_atomics,
        matrix_instructions,
        float_fused_ops,
        branches,
        resources,
        disassembly_sha256: sha256_hex(text.as_bytes()),
    })
}

impl IsaReport {
    /// Machine-readable form for evidence receipts. Dispatch speed, device occupancy and
    /// execution are deliberately absent: they need a device.
    pub fn to_json(&self) -> Value {
        json!({
            "architecture": self.architecture.name(),
            "entryPoint": self.entry_point,
            "instructionCount": self.instruction_count,
            "mnemonics": self.mnemonics,
            "barrierInstructions": self.barrier_instructions,
            "barrierWaits": self.barrier_waits,
            "ldsDrainedBeforeBarrier": self.lds_drained_before_barrier,
            "ldsReads": self.lds_reads,
            "ldsWrites": self.lds_writes,
            "globalAtomics": self.global_atomics,
            "matrixInstructions": self.matrix_instructions,
            "floatFusedOps": self.float_fused_ops,
            "branches": self.branches,
            "resources": {
                "vgprs": self.resources.vgprs, "sgprs": self.resources.sgprs,
                "agprs": self.resources.agprs, "ldsBytes": self.resources.lds_bytes,
                "privateBytes": self.resources.private_bytes,
                "kernargBytes": self.resources.kernarg_bytes,
                "wavefrontSize": self.resources.wavefront_size,
                "maxFlatWorkgroupSize": self.resources.max_flat_workgroup_size,
                "vgprSpills": self.resources.vgpr_spills,
                "sgprSpills": self.resources.sgpr_spills,
            },
            "occupancy": "not-computed: needs device limits that only a device query supplies",
            "disassemblySha256": self.disassembly_sha256,
        })
    }
}
