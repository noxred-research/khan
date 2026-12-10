use crate::*;
use sha2::{Digest, Sha256};

/// Producer output. The external digest is a separate host value;
/// it identifies the produced bytes and is never image-supplied authority.
pub struct ProducedImage {
    bytes: Vec<u8>,
    digest: TrustedDigest,
    source_inputs: Vec<u32>,
}
impl ProducedImage {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn trusted_digest(&self) -> TrustedDigest {
        self.digest
    }
    pub fn source_inputs(&self) -> &[u32] {
        &self.source_inputs
    }
    #[cfg(feature = "source")]
    pub(crate) fn with_source_inputs(mut self, inputs: Vec<u32>) -> Self {
        self.source_inputs = inputs;
        self
    }
}

#[derive(Default)]
pub struct ImageBuilder {
    pub instructions: Vec<InstructionWord>,
    pub constants: Vec<Constant>,
    pub registers: Vec<ValueType>,
    pub regions: Vec<RegionDescriptor>,
    pub output: Option<u32>,
    pub entry: u32,
    pub stack_limit: u32,
}
impl ImageBuilder {
    pub fn finish(self) -> Result<ProducedImage, VerifyError> {
        let bad = || VerifyError {
            class: "declaration_limits",
            message: "producer exceeds common profile bounds",
        };
        if self.instructions.is_empty()
            || self.instructions.len() > MAX_INSTRUCTIONS as usize
            || self.constants.len() > MAX_CONSTANTS as usize
            || self.registers.len() > MAX_REGISTERS as usize
            || self.regions.len() > MAX_REGIONS as usize
            || self.stack_limit > MAX_STACK
        {
            return Err(bad());
        }
        let mut h = [0u32; HEADER_WORDS];
        h[H_MAGIC] = MAGIC;
        h[H_FORMAT_VERSION] = FORMAT_VERSION;
        h[H_PROFILE_ID] = PROFILE_ID;
        h[H_WORD_COUNT] = self.instructions.len() as u32 * INSTRUCTION_WORDS;
        h[H_ENTRY_WORD] = self.entry;
        h[H_CONSTANT_COUNT] = self.constants.len() as u32;
        h[H_REGISTER_COUNT] = self.registers.len() as u32;
        h[H_REGION_COUNT] = self.regions.len() as u32;
        h[H_STACK_LIMIT] = self.stack_limit;
        h[H_QUANTUM_LIMIT] = MAX_QUANTUM;
        h[H_HEADER_BYTES] = 128;
        h[H_INSTRUCTION_BYTES] = 16;
        h[H_REGION_BYTES] = 32;
        h[H_OUTPUT_REGISTER] = self.output.unwrap_or(u32::MAX);
        for (slot, bytes) in h[24..32].iter_mut().zip(SCHEMA_SHA256.as_chunks::<4>().0) {
            *slot = u32::from_le_bytes(*bytes);
        }
        let mut words = h.to_vec();
        for w in self.instructions {
            words.extend([w.opcode, w.x, w.y, w.z]);
        }
        for c in self.constants {
            words.extend([c.kind as u32, c.bits]);
        }
        words.extend(self.registers.iter().map(|t| *t as u32));
        for r in self.regions {
            words.extend([
                r.class as u32,
                r.kind as u32,
                r.base,
                r.length,
                r.stride,
                r.partitions,
                r.rights,
                0,
            ]);
        }
        if words.len() > MAX_IMAGE_BYTES as usize / 4 {
            return Err(bad());
        }
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let content = Sha256::digest(&bytes);
        bytes[64..96].copy_from_slice(&content);
        let digest = TrustedDigest::from_trusted_source(Sha256::digest(&bytes).into());
        verify(&bytes, digest)?;
        Ok(ProducedImage {
            bytes,
            digest,
            source_inputs: Vec::new(),
        })
    }
    pub fn emit(&mut self, op: Opcode, x: u32, y: u32, z: u32) -> Result<usize, VerifyError> {
        if self.instructions.len() >= MAX_INSTRUCTIONS as usize {
            return Err(VerifyError {
                class: "declaration_limits",
                message: "instruction producer bound",
            });
        }
        let at = self.instructions.len();
        self.instructions.push(InstructionWord {
            opcode: op as u32,
            x,
            y,
            z,
        });
        Ok(at)
    }
    pub fn register(&mut self, kind: ValueType) -> Result<u32, VerifyError> {
        if self.registers.len() >= MAX_REGISTERS as usize || kind == ValueType::Any {
            return Err(VerifyError {
                class: "declaration_limits",
                message: "register producer bound/type",
            });
        }
        let at = self.registers.len() as u32;
        self.registers.push(kind);
        Ok(at)
    }
    pub fn constant(&mut self, target: u32, kind: ValueType, bits: u32) -> Result<(), VerifyError> {
        let at = self
            .constants
            .iter()
            .position(|c| c.kind == kind && c.bits == bits)
            .unwrap_or(self.constants.len());
        if at == self.constants.len() {
            if at >= MAX_CONSTANTS as usize {
                return Err(VerifyError {
                    class: "declaration_limits",
                    message: "constant producer bound",
                });
            }
            self.constants.push(Constant { kind, bits });
        }
        self.emit(Opcode::CONST, target, at as u32, 0)?;
        Ok(())
    }
}
