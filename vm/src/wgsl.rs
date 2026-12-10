//! Schema-generated optional common32 WebGPU VM, not a general GPU language VM.
//! Only the production verifier can supply the immutable program consumed here.
use crate::*;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchForm {
    Switch,
    SelectChain,
}

pub struct GpuVmPackage {
    bytes: Box<[u8]>,
    digest: [u8; 32],
    code: String,
}
impl GpuVmPackage {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// This producer value must reach the consumer through a separately trusted channel.
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn wgsl(&self) -> &str {
        &self.code
    }
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("String write");
    }
    result
}

pub fn emit(program: &VerifiedProgram, form: DispatchForm) -> Result<GpuVmPackage, VerifyError> {
    for word in program.instructions() {
        let spec = instruction_spec(word.opcode).ok_or(VerifyError {
            class: "opcode_domain",
            message: "unknown full-width opcode",
        })?;
        if !spec.gpu_legal {
            return Err(VerifyError {
                class: "forbidden_gpu_opcode",
                message: "schema-declared GPU-illegal opcode",
            });
        }
    }
    let template = match form {
        DispatchForm::Switch => include_str!("../generated/vm-switch.wgsl"),
        DispatchForm::SelectChain => include_str!("../generated/vm-select.wgsl"),
    };
    use std::fmt::Write;
    let mut literal = String::with_capacity(96);
    for (index, bytes) in program.digest().as_chunks::<4>().0.iter().enumerate() {
        let word = u32::from_le_bytes(*bytes);
        if index != 0 {
            literal.push(',');
        }
        write!(&mut literal, "{word}u").expect("String write");
    }
    let code = template.replace("@PROGRAM_DIGEST@", &literal);
    let facts = program
        .pc_facts()
        .iter()
        .map(|fact| {
            fact.as_ref().map(|fact| {
                fact.stack_types
                    .iter()
                    .map(|kind| *kind as u32)
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    let reflection = serde_json::json!({
        "abiVersion":"common32-gpu-v1", "entryPoint":"khan_vm", "workgroupSize":[1,1,1],
        "dispatch":"exact-lanes-1d", "programUsage":128, "programInitialization":"mappedAtCreation",
        "bindingUsages":[128,136,140,140,140,72], "bindingAccess":["read","read","read_write","read_write","read_write","uniform"],
        "bindingRoles":["immutable-program","guest-read-only","guest-lane-partitioned","guest-atomic-only","private-control","private-launch"],
        "laneSpeculationScratch":"one-word-per-lane-after-logical-guest",
        "controlLaneWords":CONTROL_LANE_WORDS, "launchWords":LAUNCH_WORDS, "wordBytes":4,
        "requiredLimits":{"maxComputeWorkgroupSizeX":1,"maxComputeInvocationsPerWorkgroup":1,
            "maxStorageBuffersPerShaderStage":5,"maxUniformBuffersPerShaderStage":1,
            "maxUniformBufferBindingSize":80,"maxBindingsPerBindGroup":6},
        "continuationAuthority":"single-use-host-capability-and-exact-snapshot",
        "outputValidity":"all-lanes-halted-no-fault-queue-and-error-scopes-complete",
        "fuel":"u32-uniform-min-fuel-quantum-including-padding", "collectives":false,
    });
    let value = serde_json::json!({
        "schemaVersion":1, "kind":"khan-common32-gpu-vm", "formatVersion":FORMAT_VERSION,"profileId":PROFILE_ID,
        "schemaSha256":hex(&SCHEMA_SHA256), "programSha256":hex(&program.digest()),
        "imageHex":hex(program.image()), "codeSha256":hex(&Sha256::digest(code.as_bytes())), "code":code,
        "dispatchForm":match form {DispatchForm::Switch=>"switch",DispatchForm::SelectChain=>"select-chain"},
        "reflection":reflection, "verified":program.reference_view(), "pcFacts":facts,
        "limits":{"lanes":MAX_LANES,"guestWords":MAX_GUEST_WORDS,"quantum":program.quantum_limit(),
            "dispatchWork":MAX_DISPATCH_WORK,"sessionWork":MAX_SESSION_WORK},
    });
    let bytes = serde_json::to_vec(&value)
        .expect("bounded primitive package serialization")
        .into_boxed_slice();
    let digest = Sha256::digest(&bytes).into();
    Ok(GpuVmPackage {
        bytes,
        digest,
        code,
    })
}
