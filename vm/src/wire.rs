use crate::*;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fmt;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustedDigest([u8; 32]);
impl TrustedDigest {
    /// The caller obtains this value independently from a trusted source.
    pub fn from_trusted_source(value: [u8; 32]) -> Self {
        Self(value)
    }
    pub fn bytes(self) -> [u8; 32] {
        self.0
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyError {
    pub class: &'static str,
    pub message: &'static str,
}
impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}
impl std::error::Error for VerifyError {}
fn error(class: &'static str, message: &'static str) -> VerifyError {
    VerifyError { class, message }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct InstructionWord {
    pub opcode: u32,
    pub x: u32,
    pub y: u32,
    pub z: u32,
}
const _: [(); 16] = [(); std::mem::size_of::<InstructionWord>()];
#[derive(Clone, Debug)]
#[repr(C)]
pub struct RawHeader {
    pub words: [u32; HEADER_WORDS],
}
const _: [(); 128] = [(); std::mem::size_of::<RawHeader>()];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Constant {
    pub kind: ValueType,
    pub bits: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RegionClass {
    ReadOnly = REGION_READONLY,
    LanePartitioned = REGION_LANEPARTITIONED,
    AtomicOnly = REGION_ATOMICONLY,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionDescriptor {
    pub class: RegionClass,
    pub kind: ValueType,
    pub base: u32,
    pub length: u32,
    pub stride: u32,
    pub partitions: u32,
    pub rights: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcFact {
    pub stack_types: Vec<ValueType>,
}
#[derive(Clone, Debug)]
pub struct VerifiedProgram {
    image: Box<[u8]>,
    digest: [u8; 32],
    header: RawHeader,
    instructions: Box<[InstructionWord]>,
    constants: Box<[Constant]>,
    register_types: Box<[ValueType]>,
    regions: Box<[RegionDescriptor]>,
    facts: Box<[Option<PcFact>]>,
}
impl VerifiedProgram {
    pub fn reference_view(&self) -> serde_json::Value {
        serde_json::json!({"image_hex":self.image.iter().map(|b|format!("{b:02x}")).collect::<String>(),"digest":self.digest.iter().map(|b|format!("{b:02x}")).collect::<String>(),"schema_digest":SCHEMA_SHA256.iter().map(|b|format!("{b:02x}")).collect::<String>(),"entry":self.entry_word(),"output":self.output_register(),"stack_limit":self.stack_limit(),"register_types":self.register_types.iter().map(|t|*t as u32).collect::<Vec<_>>(),"instructions":self.instructions.iter().map(|w|[w.opcode,w.x,w.y,w.z]).collect::<Vec<_>>(),"constants":self.constants.iter().map(|c|[c.kind as u32,c.bits]).collect::<Vec<_>>(),"regions":self.regions.iter().map(|r|[r.class as u32,r.kind as u32,r.base,r.length,r.stride,r.partitions,r.rights]).collect::<Vec<_>>()})
    }
    pub fn image(&self) -> &[u8] {
        &self.image
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn header(&self) -> &RawHeader {
        &self.header
    }
    pub fn instructions(&self) -> &[InstructionWord] {
        &self.instructions
    }
    pub fn constants(&self) -> &[Constant] {
        &self.constants
    }
    pub fn register_types(&self) -> &[ValueType] {
        &self.register_types
    }
    pub fn regions(&self) -> &[RegionDescriptor] {
        &self.regions
    }
    pub fn pc_facts(&self) -> &[Option<PcFact>] {
        &self.facts
    }
    pub fn word_count(&self) -> u32 {
        self.header.words[H_WORD_COUNT]
    }
    pub fn entry_word(&self) -> u32 {
        self.header.words[H_ENTRY_WORD]
    }
    pub fn stack_limit(&self) -> u32 {
        self.header.words[H_STACK_LIMIT]
    }
    pub fn quantum_limit(&self) -> u32 {
        self.header.words[H_QUANTUM_LIMIT]
    }
    pub fn output_register(&self) -> Option<usize> {
        let r = self.header.words[H_OUTPUT_REGISTER];
        (r != u32::MAX).then_some(r as usize)
    }
}
struct Checks {
    skip: Option<&'static str>,
}
impl Checks {
    fn require(
        &self,
        class: &'static str,
        condition: bool,
        message: &'static str,
    ) -> Result<(), VerifyError> {
        if !condition && self.skip != Some(class) {
            Err(error(class, message))
        } else {
            Ok(())
        }
    }
}
fn u32_at(raw: &[u8], word: usize) -> Result<u32, VerifyError> {
    let start = word
        .checked_mul(4)
        .ok_or_else(|| error("image_length", "offset overflow"))?;
    let end = start
        .checked_add(4)
        .ok_or_else(|| error("image_length", "offset overflow"))?;
    let bytes = raw
        .get(start..end)
        .ok_or_else(|| error("image_length", "truncated word"))?;
    Ok(u32::from_le_bytes(
        bytes.try_into().expect("four checked bytes"),
    ))
}
pub fn verify(raw: &[u8], trusted: TrustedDigest) -> Result<VerifiedProgram, VerifyError> {
    verify_internal(raw, trusted, &Checks { skip: None })
}
fn verify_internal(
    raw: &[u8],
    trusted: TrustedDigest,
    checks: &Checks,
) -> Result<VerifiedProgram, VerifyError> {
    checks.require(
        "image_length",
        raw.len() >= 128 && raw.len() <= MAX_IMAGE_BYTES as usize && raw.len().is_multiple_of(4),
        "image byte extent",
    )?;
    let mut h = [0; HEADER_WORDS];
    for (i, v) in h.iter_mut().enumerate() {
        *v = u32_at(raw, i)?;
    }
    let at = |i: usize| h[i];
    checks.require("header_magic", at(H_MAGIC) == MAGIC, "magic mismatch")?;
    checks.require(
        "format_version",
        at(H_FORMAT_VERSION) == FORMAT_VERSION,
        "format mismatch",
    )?;
    checks.require(
        "profile_id",
        at(H_PROFILE_ID) == PROFILE_ID,
        "profile mismatch",
    )?;
    checks.require(
        "header_layout",
        at(H_HEADER_BYTES) == 128 && at(H_REGION_BYTES) == 32,
        "header/region layout mismatch",
    )?;
    checks.require(
        "instruction_layout",
        at(H_INSTRUCTION_BYTES) == 16,
        "instruction layout mismatch",
    )?;
    checks.require(
        "reserved_header",
        at(H_FLAGS) == 0 && at(H_RESERVED) == 0,
        "noncanonical reserved header",
    )?;
    checks.require(
        "declaration_limits",
        at(H_WORD_COUNT) > 0
            && at(H_WORD_COUNT) % INSTRUCTION_WORDS == 0
            && at(H_WORD_COUNT) / INSTRUCTION_WORDS <= MAX_INSTRUCTIONS
            && at(H_REGISTER_COUNT) <= MAX_REGISTERS
            && at(H_CONSTANT_COUNT) <= MAX_CONSTANTS
            && at(H_STACK_LIMIT) <= MAX_STACK
            && at(H_REGION_COUNT) <= MAX_REGIONS
            && at(H_QUANTUM_LIMIT) > 0
            && at(H_QUANTUM_LIMIT) <= MAX_QUANTUM,
        "resource declaration limit",
    )?;
    let expected = 128u32
        .checked_add(
            at(H_WORD_COUNT)
                .checked_mul(4)
                .ok_or_else(|| error("image_length", "instruction length overflow"))?,
        )
        .and_then(|n| {
            at(H_CONSTANT_COUNT)
                .checked_mul(8)
                .and_then(|c| n.checked_add(c))
        })
        .and_then(|n| {
            at(H_REGISTER_COUNT)
                .checked_mul(4)
                .and_then(|r| n.checked_add(r))
        })
        .and_then(|n| {
            at(H_REGION_COUNT)
                .checked_mul(32)
                .and_then(|r| n.checked_add(r))
        })
        .ok_or_else(|| error("image_length", "image length overflow"))?;
    checks.require(
        "image_length",
        raw.len() == expected as usize,
        "exact image length required",
    )?;
    checks.require(
        "entry_target",
        at(H_ENTRY_WORD) < at(H_WORD_COUNT) && at(H_ENTRY_WORD) % INSTRUCTION_WORDS == 0,
        "entry not an instruction boundary",
    )?;
    checks.require(
        "schema_digest",
        raw.get(96..128) == Some(SCHEMA_SHA256.as_slice()),
        "instruction schema mismatch",
    )?;
    let digest: [u8; 32] = Sha256::digest(raw).into();
    checks.require(
        "trusted_digest",
        digest == trusted.0,
        "full image differs from independent trusted source",
    )?;
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(raw.len())
        .map_err(|_| error("allocation", "image allocation failed"))?;
    owned.extend_from_slice(raw);
    let mut normalized = owned.clone();
    normalized[64..96].fill(0);
    let content: [u8; 32] = Sha256::digest(&normalized).into();
    checks.require(
        "content_digest",
        raw.get(64..96) == Some(content.as_slice()),
        "embedded content digest mismatch",
    )?;
    let count = at(H_WORD_COUNT) / INSTRUCTION_WORDS;
    let mut instructions = Vec::new();
    for i in 0..count as usize {
        let p = HEADER_WORDS + i * 4;
        instructions.push(InstructionWord {
            opcode: u32_at(raw, p)?,
            x: u32_at(raw, p + 1)?,
            y: u32_at(raw, p + 2)?,
            z: u32_at(raw, p + 3)?,
        });
    }
    let mut offset = HEADER_WORDS + at(H_WORD_COUNT) as usize;
    let mut constants = Vec::new();
    for _ in 0..at(H_CONSTANT_COUNT) {
        let tag = u32_at(raw, offset)?;
        let kind = ValueType::from_wire(tag);
        checks.require("constant_type", kind.is_some(), "constant type domain")?;
        let kind = kind.unwrap_or(ValueType::Any);
        let bits = u32_at(raw, offset + 1)?;
        checks.require(
            "boolean_bits",
            kind != ValueType::Bool || bits <= 1,
            "boolean constant bits",
        )?;
        constants.push(Constant { kind, bits });
        offset += 2;
    }
    let mut register_types = Vec::new();
    for _ in 0..at(H_REGISTER_COUNT) {
        let kind = ValueType::from_wire(u32_at(raw, offset)?);
        checks.require("register_type", kind.is_some(), "register type domain")?;
        register_types.push(kind.unwrap_or(ValueType::Any));
        offset += 1;
    }
    checks.require(
        "operand_register",
        at(H_OUTPUT_REGISTER) == u32::MAX || at(H_OUTPUT_REGISTER) < at(H_REGISTER_COUNT),
        "output register domain",
    )?;
    let mut regions = Vec::<RegionDescriptor>::new();
    let mut partition_count = None;
    for _ in 0..at(H_REGION_COUNT) {
        let mut r = [0; 8];
        for (i, v) in r.iter_mut().enumerate() {
            *v = u32_at(raw, offset + i)?;
        }
        offset += 8;
        let class = match r[0] {
            REGION_READONLY => Some(RegionClass::ReadOnly),
            REGION_LANEPARTITIONED => Some(RegionClass::LanePartitioned),
            REGION_ATOMICONLY => Some(RegionClass::AtomicOnly),
            _ => None,
        };
        checks.require("region_class", class.is_some(), "guest region class domain")?;
        let class = class.unwrap_or(RegionClass::ReadOnly);
        let kind = ValueType::from_wire(r[1]);
        checks.require("region_bounds", kind.is_some(), "region value type domain")?;
        let kind = kind.unwrap_or(ValueType::Any);
        let rights = match class {
            RegionClass::ReadOnly => 1,
            RegionClass::LanePartitioned => 3,
            RegionClass::AtomicOnly => 4,
        };
        checks.require(
            "region_rights",
            r[6] == rights && r[7] == 0,
            "exact region rights/reserved",
        )?;
        let extent = r[2].checked_add(r[3]);
        let geometry = match class {
            RegionClass::ReadOnly | RegionClass::AtomicOnly => r[4] == 0 && r[5] == 0,
            RegionClass::LanePartitioned => {
                r[4] > 0 && r[5] > 0 && r[5] <= MAX_LANES && r[4].checked_mul(r[5]) == Some(r[3])
            }
        };
        checks.require(
            "region_bounds",
            r[3] > 0 && extent.is_some_and(|n| n <= MAX_GUEST_WORDS) && geometry,
            "bounded exact region geometry",
        )?;
        if class == RegionClass::LanePartitioned {
            checks.require(
                "region_bounds",
                partition_count.is_none_or(|v| v == r[5]),
                "partition counts must agree",
            )?;
            partition_count = Some(r[5]);
        }
        for other in &regions {
            let disjoint = extent.is_some_and(|end| end <= other.base)
                || other
                    .base
                    .checked_add(other.length)
                    .is_some_and(|end| end <= r[2]);
            checks.require(
                "region_overlap",
                other.class != class || class == RegionClass::ReadOnly || disjoint,
                "writable regions cannot alias",
            )?;
        }
        regions.push(RegionDescriptor {
            class,
            kind,
            base: r[2],
            length: r[3],
            stride: r[4],
            partitions: r[5],
            rights: r[6],
        });
    }
    let reg = |id: u32| {
        register_types
            .get(id as usize)
            .copied()
            .unwrap_or(ValueType::Any)
    };
    for w in &instructions {
        let spec = instruction_spec(w.opcode);
        checks.require("opcode_domain", spec.is_some(), "full32bit opcode domain")?;
        let s = spec.unwrap_or_else(|| instruction_spec(Opcode::NOP as u32).expect("schema NOP"));
        checks.require(
            "unimplemented_opcode",
            s.implemented,
            "listed opcode is unimplemented",
        )?;
        checks.require(
            "forbidden_gpu_opcode",
            s.gpu_legal,
            "opcode forbidden in common GPU subset",
        )?;
        for (i, value) in [w.x, w.y, w.z].into_iter().enumerate() {
            match s.operands[i] {
                OperandKind::Zero => {
                    checks.require("operand_unused", value == 0, "unused operand must be zero")?
                }
                OperandKind::Read | OperandKind::Write => {
                    checks.require(
                        "operand_register",
                        value < at(H_REGISTER_COUNT),
                        "register operand domain",
                    )?;
                    checks.require(
                        "operand_type",
                        s.types[i] == ValueType::Any || reg(value) == s.types[i],
                        "register operand type",
                    )?;
                }
                OperandKind::Constant => checks.require(
                    "operand_constant",
                    value < at(H_CONSTANT_COUNT),
                    "constant operand domain",
                )?,
                OperandKind::Target => checks.require(
                    "jump_target",
                    value < at(H_WORD_COUNT) && value % INSTRUCTION_WORDS == 0,
                    "jump target instruction boundary",
                )?,
                OperandKind::Region => {
                    checks.require(
                        "region_bounds",
                        value < at(H_REGION_COUNT),
                        "region operand domain",
                    )?;
                    let kind = regions
                        .get(value as usize)
                        .map(|r| r.kind)
                        .unwrap_or(ValueType::Any);
                    checks.require(
                        "operand_type",
                        s.types[i] == ValueType::Any || kind == s.types[i],
                        "region operand type",
                    )?;
                }
            }
        }
        if s.operation == "constant" {
            checks.require(
                "operand_type",
                constants
                    .get(w.y as usize)
                    .is_some_and(|v| v.kind == reg(w.x)),
                "constant/register type agreement",
            )?;
        }
        if s.operation == "move" {
            checks.require("operand_type", reg(w.x) == reg(w.y), "move type agreement")?;
        }
        if matches!(s.operation, "load" | "store" | "atomic_add") {
            let class = regions
                .get(w.y as usize)
                .map(|r| r.class)
                .unwrap_or(RegionClass::ReadOnly);
            if s.operation == "store" {
                checks.require(
                    "write_readonly",
                    class != RegionClass::ReadOnly,
                    "readonly store forbidden",
                )?;
                checks.require(
                    "write_nonatomic",
                    class != RegionClass::AtomicOnly,
                    "nonatomic store into atomic region",
                )?;
            } else if s.operation == "atomic_add" {
                checks.require(
                    "write_nonatomic",
                    class == RegionClass::AtomicOnly,
                    "atomic operation requires atomic-only region",
                )?;
            } else {
                checks.require(
                    "write_nonatomic",
                    class != RegionClass::AtomicOnly,
                    "nonatomic load from atomic region",
                )?;
            }
        }
    }
    let mut facts = vec![None::<PcFact>; count as usize];
    let mut queue = VecDeque::new();
    let entry = (at(H_ENTRY_WORD) / INSTRUCTION_WORDS) as usize;
    if entry >= facts.len() {
        return Err(error("entry_target", "entry beyond bounded facts"));
    }
    facts[entry] = Some(PcFact {
        stack_types: vec![],
    });
    queue.push_back(entry);
    let mut work = 0u32;
    while let Some(pc) = queue.pop_front() {
        let w = instructions[pc];
        let s = instruction_spec(w.opcode)
            .unwrap_or_else(|| instruction_spec(Opcode::NOP as u32).unwrap());
        let mut stack = facts[pc].as_ref().expect("queued fact").stack_types.clone();
        work = work
            .checked_add(1 + stack.len() as u32)
            .ok_or_else(|| error("verifier_work", "work overflow"))?;
        checks.require(
            "verifier_work",
            work <= MAX_VERIFIER_WORK,
            "dataflow work budget",
        )?;
        if s.pops != 0 {
            checks.require(
                "stack_underflow",
                stack.len() >= s.pops,
                "reachable stack underflow",
            )?;
            let top = stack.pop().unwrap_or(ValueType::Any);
            checks.require(
                "operand_type",
                top == reg(w.x),
                "popped value/destination type",
            )?;
        }
        if s.pushes != 0 {
            checks.require(
                "stack_overflow",
                stack.len() < at(H_STACK_LIMIT) as usize,
                "reachable stack overflow",
            )?;
            stack.push(reg(w.x));
        }
        let next = match s.flow {
            Flow::Halt | Flow::Forbidden => vec![],
            Flow::Jump => vec![w.x / INSTRUCTION_WORDS],
            Flow::Branch => vec![w.y / INSTRUCTION_WORDS, pc as u32 + 1],
            Flow::Next => vec![pc as u32 + 1],
        };
        for target in next {
            checks.require(
                "jump_target",
                target < count,
                "reachable fallthrough out of program",
            )?;
            let target = target as usize;
            if target >= facts.len() {
                return Err(error("jump_target", "invalid dataflow target"));
            }
            if let Some(previous) = &facts[target] {
                checks.require(
                    "stack_merge_depth",
                    previous.stack_types.len() == stack.len(),
                    "one depth required at merge",
                )?;
                checks.require(
                    "stack_merge_type",
                    previous.stack_types == stack,
                    "one typed stack required at merge",
                )?;
            } else {
                facts[target] = Some(PcFact {
                    stack_types: stack.clone(),
                });
                queue.push_back(target);
            }
        }
    }
    Ok(VerifiedProgram {
        image: owned.into_boxed_slice(),
        digest,
        header: RawHeader { words: h },
        instructions: instructions.into_boxed_slice(),
        constants: constants.into_boxed_slice(),
        register_types: register_types.into_boxed_slice(),
        regions: regions.into_boxed_slice(),
        facts: facts.into_boxed_slice(),
    })
}
#[cfg(feature = "mutations")]
pub fn mutation_observation(
    raw: &[u8],
    trusted: TrustedDigest,
    skip: &'static str,
) -> Result<(), VerifyError> {
    verify_internal(raw, trusted, &Checks { skip: Some(skip) }).map(|_| ())
}
