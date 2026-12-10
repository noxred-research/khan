//! Deterministic malformed-image mutation corpus driven through the shipped verifier (`khan_common_vm::verify`), and every
//! accepted mutant executed on the shipped CPU session and compared with the independent Python reference.
//!
//! Families (all seeded or exhaustive, none random at run time):
//! * `fixtures`   - the generated actual-encoded malformed fixtures, one per rejection class;
//! * `bit_flip`   - every single bit of each seed image, under three trust treatments;
//! * `truncate`   - every prefix length, plus growth by zero/0xff bytes up to and beyond the image-size limit;
//! * `word_boundary` - every 32-bit word replaced by each boundary value, content digest re-embedded;
//! * `opcode_operand` - one instruction replaced by opcode x operand grids, including full-width opcodes;
//! * `seeded_random` - 1-4 composed structural edits (flip, set, swap, copy, insert, delete word), fixed PRNG seeds.
#![allow(dead_code)]
use crate::support::*;
use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
};

pub const BOUNDARY: [u32; 35] = [
    0,
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    15,
    16,
    31,
    32,
    33,
    63,
    64,
    65,
    127,
    128,
    255,
    256,
    257,
    1023,
    1024,
    4095,
    4096,
    65535,
    65536,
    131071,
    131072,
    0x7fff_ffff,
    0x8000_0000,
    0x8000_0001,
    0xffff_fffe,
    0xffff_ffff,
];

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trust {
    /// Content digest re-embedded and the external digest taken from the mutated bytes: a producer that lies consistently.
    Resealed,
    /// Content digest left stale, external digest taken from the mutated bytes.
    SelfTrusted,
    /// Bytes mutated but the external trusted digest is still the original image's.
    Original,
}

fn region(class: RegionClass, kind: ValueType, base: u32, length: u32) -> RegionDescriptor {
    let (stride, partitions, rights) = match class {
        RegionClass::ReadOnly => (0, 0, 1),
        RegionClass::LanePartitioned => (length / 2, 2, 3),
        RegionClass::AtomicOnly => (0, 0, 4),
    };
    RegionDescriptor {
        class,
        kind,
        base,
        length,
        stride,
        partitions,
        rights,
    }
}

/// A valid image touching every opcode family: lane id, loads/stores on all region classes, atomics, signed and unsigned
/// arithmetic, comparisons, Boolean logic, a forward branch, a jump, and a push/pop pair at a merge point.
pub fn rich_image() -> Vec<u8> {
    use Opcode::*;
    use ValueType::*;
    let mut b = ImageBuilder::default();
    let [flag, lane, off, val, int, cnt, tmp] =
        [Bool, U32, U32, U32, I32, U32, Bool].map(|t| b.register(t).unwrap());
    b.output = Some(val);
    b.stack_limit = 4;
    b.regions.push(region(RegionClass::ReadOnly, U32, 0, 8));
    b.regions
        .push(region(RegionClass::LanePartitioned, U32, 0, 8));
    b.regions.push(region(RegionClass::AtomicOnly, U32, 0, 4));
    b.regions
        .push(region(RegionClass::LanePartitioned, I32, 8, 8));
    b.regions.push(region(RegionClass::ReadOnly, I32, 8, 4));
    b.emit(LANE_ID, lane, 0, 0).unwrap();
    b.constant(off, U32, 1).unwrap();
    b.emit(LOAD_U32, val, 0, off).unwrap();
    b.emit(ADD_U32, val, val, lane).unwrap();
    b.constant(cnt, U32, 3).unwrap();
    b.emit(MUL_U32, val, val, cnt).unwrap();
    b.emit(LT_U32, flag, lane, cnt).unwrap();
    let branch = b.emit(BR_FALSE, flag, 0, 0).unwrap();
    b.emit(PUSH, val, 0, 0).unwrap();
    b.emit(POP, cnt, 0, 0).unwrap();
    let jump = b.emit(JUMP, 0, 0, 0).unwrap();
    b.instructions[branch].y = b.instructions.len() as u32 * 4;
    b.constant(int, I32, 0xffff_fff9).unwrap();
    b.emit(DIV_I32, int, int, int).unwrap();
    b.instructions[jump].x = b.instructions.len() as u32 * 4;
    b.emit(STORE_U32, val, 1, off).unwrap();
    b.emit(ATOMIC_ADD_U32, val, 2, off).unwrap();
    b.emit(LOAD_I32, int, 4, off).unwrap();
    b.emit(STORE_I32, int, 3, off).unwrap();
    b.emit(SHL_U32, cnt, cnt, off).unwrap();
    b.emit(ROTL_U32, cnt, cnt, off).unwrap();
    b.emit(NOT_Bool, tmp, flag, 0).unwrap();
    b.emit(AND_Bool, tmp, tmp, flag).unwrap();
    b.emit(EQ_U32, flag, cnt, val).unwrap();
    b.emit(NEG_I32, int, int, 0).unwrap();
    b.emit(HALT, 0, 0, 0).unwrap();
    b.finish().unwrap().bytes().to_vec()
}

pub fn good_image() -> Vec<u8> {
    let corpus = corpus();
    unhex(corpus["good_image_hex"].as_str().unwrap())
}

pub fn corpus() -> Value {
    serde_json::from_str(include_str!("../../generated/malformed.json")).unwrap()
}

#[derive(Default, Clone, Debug)]
pub struct FamilyStats {
    pub mutants: u64,
    pub accepted: u64,
    pub classes: BTreeMap<String, u64>,
}

pub struct Accepted {
    pub family: String,
    pub program: VerifiedProgram,
}

#[derive(Default)]
pub struct Sweep {
    pub families: BTreeMap<String, FamilyStats>,
    pub accepted: BTreeMap<[u8; 32], Accepted>,
    pub panics: Vec<String>,
    pub unknown_classes: BTreeSet<String>,
    pub original_trust_accepted: u64,
    pub identity_edits: u64,
    /// guard class -> mutants of the sweep that its skip-mutation turns from "rejected as that class" into something else.
    pub guard_kills: BTreeMap<String, u64>,
}

fn known_classes() -> &'static BTreeSet<String> {
    static CLASSES: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    CLASSES.get_or_init(|| {
        let mut classes: BTreeSet<String> = schema()["malformed_classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap().to_owned())
            .collect();
        classes.insert("allocation".into());
        classes
    })
}

impl Sweep {
    pub fn observe(
        &mut self,
        family: &str,
        original_trust: Option<TrustedDigest>,
        raw: Vec<u8>,
        trust: Trust,
    ) {
        let (raw, trusted) = match trust {
            Trust::Resealed => {
                let raw = reseal(&raw);
                let t = trusted_for(&raw);
                (raw, t)
            }
            Trust::SelfTrusted => {
                let t = trusted_for(&raw);
                (raw, t)
            }
            Trust::Original => {
                let original = original_trust.expect("original digest");
                if sha256(&raw) == original.bytes() {
                    // The edit changed nothing (e.g. swapped equal words): that is the original image, not a mutant.
                    self.identity_edits += 1;
                    return;
                }
                (raw, original)
            }
        };
        self.observe_exact(family, raw, trusted, trust == Trust::Original);
    }

    pub fn observe_exact(
        &mut self,
        family: &str,
        raw: Vec<u8>,
        trusted: TrustedDigest,
        original_trust: bool,
    ) {
        let stats = self.families.entry(family.to_owned()).or_default();
        stats.mutants += 1;
        let result = catch_unwind(AssertUnwindSafe(|| verify(&raw, trusted)));
        match result {
            Err(_) => self.panics.push(format!(
                "verify panicked in {family} on {} bytes",
                raw.len()
            )),
            Ok(Err(error)) => {
                *stats.classes.entry(error.class.to_owned()).or_default() += 1;
                if !known_classes().contains(error.class) {
                    self.unknown_classes.insert(error.class.to_owned());
                }
                #[cfg(feature = "mutations")]
                self.guard_kill(&raw, trusted, error.class);
            }
            Ok(Ok(program)) => {
                stats.accepted += 1;
                if original_trust {
                    self.original_trust_accepted += 1;
                }
                self.accepted.entry(program.digest()).or_insert(Accepted {
                    family: family.to_owned(),
                    program,
                });
            }
        }
    }

    #[cfg(feature = "mutations")]
    fn guard_kill(&mut self, raw: &[u8], trusted: TrustedDigest, class: &'static str) {
        // Skipping exactly the guard that rejected this mutant must change what the verifier concludes.
        let changed = match mutation_observation(raw, trusted, class) {
            Ok(()) => true,
            Err(other) => other.class != class,
        };
        if changed {
            *self.guard_kills.entry(class.to_owned()).or_default() += 1;
        }
    }

    pub fn run_all(&mut self) {
        let fixtures = corpus();
        let rich = rich_image();
        let good = good_image();
        // Seeds must themselves be accepted; otherwise a mutation result would not be about the mutation.
        for seed in [&rich, &good] {
            assert!(
                verify(seed, trusted_for(seed)).is_ok(),
                "seed image must verify"
            );
        }
        for f in fixtures["fixtures"].as_array().unwrap() {
            let raw = unhex(f["image_hex"].as_str().unwrap());
            let trusted = TrustedDigest::from_trusted_source(
                unhex(f["trusted_digest"].as_str().unwrap())
                    .try_into()
                    .unwrap(),
            );
            self.observe_exact("fixtures", raw, trusted, false);
        }
        for (name, seed) in [("rich", &rich), ("good", &good)] {
            let original = trusted_for(seed);
            self.bit_flips(name, seed, original);
            self.truncations(seed, original);
            self.word_boundaries(seed, original);
        }
        self.opcode_operands();
        self.stack_shapes(0x57ac_0001, 80_000);
        self.verifier_work_boundary();
        for (n, seed) in [&rich, &good].into_iter().enumerate() {
            self.random(seed, 0x5eed_0000 + n as u64, 24_000);
        }
    }

    fn bit_flips(&mut self, _name: &str, seed: &[u8], original: TrustedDigest) {
        for bit in 0..seed.len() * 8 {
            let mut raw = seed.to_vec();
            raw[bit / 8] ^= 1 << (bit % 8);
            for trust in [Trust::Resealed, Trust::SelfTrusted, Trust::Original] {
                self.observe("bit_flip", Some(original), raw.clone(), trust);
            }
        }
    }

    fn truncations(&mut self, seed: &[u8], original: TrustedDigest) {
        for length in 0..seed.len() {
            self.observe(
                "truncate",
                Some(original),
                seed[..length].to_vec(),
                Trust::SelfTrusted,
            );
        }
        for extra in (1..=64).chain([
            4095,
            4096,
            MAX_IMAGE_BYTES as usize - seed.len(),
            MAX_IMAGE_BYTES as usize - seed.len() + 1,
            MAX_IMAGE_BYTES as usize + 4,
            1 << 20,
        ]) {
            for fill in [0u8, 0xff] {
                let mut raw = seed.to_vec();
                raw.resize(seed.len() + extra, fill);
                self.observe("truncate", Some(original), raw, Trust::SelfTrusted);
            }
        }
    }

    fn word_boundaries(&mut self, seed: &[u8], original: TrustedDigest) {
        for word in 0..seed.len() / 4 {
            for value in BOUNDARY {
                let mut raw = seed.to_vec();
                raw[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
                if raw == seed {
                    continue;
                }
                self.observe("word_boundary", Some(original), raw, Trust::Resealed);
            }
        }
    }

    fn opcode_operands(&mut self) {
        // Template: registers of every type, constants of every type, one region of each class, then HALT.
        let template = |word: [u32; 4]| -> Vec<u8> {
            use ValueType::*;
            let mut b = ImageBuilder::default();
            for t in [U32, U32, U32, Bool, I32] {
                b.register(t).unwrap();
            }
            b.constants.push(Constant { kind: U32, bits: 5 });
            b.constants.push(Constant {
                kind: Bool,
                bits: 1,
            });
            b.regions.push(region(RegionClass::ReadOnly, U32, 0, 8));
            b.regions
                .push(region(RegionClass::LanePartitioned, U32, 8, 8));
            b.regions.push(region(RegionClass::AtomicOnly, U32, 16, 4));
            b.stack_limit = 4;
            b.instructions.push(InstructionWord {
                opcode: word[0],
                x: word[1],
                y: word[2],
                z: word[3],
            });
            b.emit(Opcode::HALT, 0, 0, 0).unwrap();
            // Built through the producer only so the surrounding image is canonical; the mutant word is not checked here.
            raw_image(&b)
        };
        let operands = [0u32, 1, 2, 3, 4, 5, 7, 16, 63, 64, 255, 256, 0xffff_ffff];
        let opcodes: Vec<u32> = (0..=60)
            .chain([
                64,
                127,
                128,
                255,
                256,
                257,
                0xffff,
                0x1_0000,
                0x7fff_ffff,
                0x8000_0000,
                0xffff_ffff,
            ])
            .collect();
        for op in opcodes {
            for &x in &operands {
                for &y in &operands {
                    for &z in &operands {
                        let raw = template([op, x, y, z]);
                        let trusted = trusted_for(&raw);
                        self.observe_exact("opcode_operand", raw, trusted, false);
                    }
                }
            }
        }
    }

    /// Straight-line programs at, one under and one over the verifier's dataflow work budget for several stack depths.
    /// The budget is the sum over reachable instructions of (1 + stack depth) against MAX_VERIFIER_WORK.
    fn verifier_work_boundary(&mut self) {
        for depth in [0u32, 1, 2, 4, 8, 16, 32, 63, 64] {
            let fixed =
                u64::from(depth) + u64::from(depth) * u64::from(depth.saturating_sub(1)) / 2;
            let fit = (u64::from(MAX_VERIFIER_WORK).saturating_sub(fixed) / (1 + u64::from(depth)))
                .saturating_sub(1);
            for nops in [fit.saturating_sub(1), fit, fit + 1] {
                let mut b = ImageBuilder::default();
                let r = b.register(ValueType::U32).unwrap();
                b.stack_limit = depth.max(1);
                let word = |op: Opcode, x: u32| InstructionWord {
                    opcode: op as u32,
                    x,
                    y: 0,
                    z: 0,
                };
                b.instructions
                    .extend((0..depth).map(|_| word(Opcode::PUSH, r)));
                b.instructions
                    .extend((0..nops).map(|_| word(Opcode::NOP, 0)));
                b.instructions.push(word(Opcode::HALT, 0));
                let raw = raw_image(&b);
                let trusted = trusted_for(&raw);
                self.observe_exact("verifier_work_boundary", raw, trusted, false);
            }
        }
    }

    /// Small control-flow programs over typed push/pop/branch/jump, built without producer verification so that stack
    /// depth/type merges, underflow and overflow are reached structurally rather than by flipping bits.
    fn stack_shapes(&mut self, state: u64, count: usize) {
        use Opcode::*;
        use ValueType::*;
        let mut rng = Rng(state | 1);
        for _ in 0..count {
            let length = 3 + rng.below(7);
            let mut b = ImageBuilder::default();
            for t in [Bool, U32, I32] {
                b.register(t).unwrap();
            }
            b.stack_limit = 1 + rng.below(4) as u32;
            for _ in 0..length {
                let (op, x, y) = match rng.below(9) {
                    0 => (NOP, 0, 0),
                    1 | 2 => (PUSH, rng.below(3) as u32, 0),
                    3 | 4 => (POP, rng.below(3) as u32, 0),
                    5 | 6 => (BR_FALSE, 0, rng.below(length + 1) as u32 * 4),
                    7 => (JUMP, rng.below(length + 1) as u32 * 4, 0),
                    _ => (HALT, 0, 0),
                };
                b.instructions.push(InstructionWord {
                    opcode: op as u32,
                    x,
                    y,
                    z: 0,
                });
            }
            b.emit(HALT, 0, 0, 0).unwrap();
            let raw = raw_image(&b);
            let trusted = trusted_for(&raw);
            self.observe_exact("stack_shapes", raw, trusted, false);
        }
    }

    fn random(&mut self, seed: &[u8], state: u64, count: usize) {
        let original = trusted_for(seed);
        let mut rng = Rng(state | 1);
        for _ in 0..count {
            let mut raw = seed.to_vec();
            for _ in 0..1 + rng.below(4) {
                let words = raw.len() / 4;
                if words == 0 {
                    break;
                }
                let at = rng.below(words) * 4;
                match rng.below(6) {
                    0 => {
                        let bit = rng.below(raw.len() * 8);
                        raw[bit / 8] ^= 1 << (bit % 8);
                    }
                    1 => raw[at..at + 4]
                        .copy_from_slice(&BOUNDARY[rng.below(BOUNDARY.len())].to_le_bytes()),
                    2 => {
                        let other = rng.below(words) * 4;
                        let (a, b): ([u8; 4], [u8; 4]) = (
                            raw[at..at + 4].try_into().unwrap(),
                            raw[other..other + 4].try_into().unwrap(),
                        );
                        raw[at..at + 4].copy_from_slice(&b);
                        raw[other..other + 4].copy_from_slice(&a);
                    }
                    3 => {
                        let other = rng.below(words) * 4;
                        let word: [u8; 4] = raw[other..other + 4].try_into().unwrap();
                        raw[at..at + 4].copy_from_slice(&word);
                    }
                    4 => {
                        let word = (rng.next() as u32).to_le_bytes();
                        raw.splice(at..at, word);
                    }
                    _ => {
                        raw.drain(at..at + 4);
                    }
                }
            }
            let trust = [
                Trust::Resealed,
                Trust::Resealed,
                Trust::Resealed,
                Trust::SelfTrusted,
                Trust::Original,
            ][rng.below(5)];
            self.observe("seeded_random", Some(original), raw, trust);
        }
    }

    /// Execute every accepted mutant on the CPU session and the reference. Returns (statuses, reference compared).
    pub fn execute_accepted(&self) -> ExecutionSummary {
        let mut summary = ExecutionSummary::default();
        let mut requests = Vec::new();
        let mut observed = Vec::new();
        for (digest, a) in &self.accepted {
            let program = a.program.clone();
            let regions = program.regions().to_vec();
            let mut sizes = [0usize; 3];
            for r in &regions {
                let slot = match r.class {
                    RegionClass::ReadOnly => 0,
                    RegionClass::LanePartitioned => 1,
                    RegionClass::AtomicOnly => 2,
                };
                sizes[slot] = sizes[slot].max((r.base + r.length) as usize);
            }
            let lanes = regions
                .iter()
                .find(|r| r.class == RegionClass::LanePartitioned)
                .map_or(2, |r| r.partitions);
            let memory = GuestMemory {
                read_only: (0..sizes[0] as u32).map(|i| i % 2).collect(),
                lane_partitioned: (0..sizes[1] as u32).map(|i| (i + 1) % 2).collect(),
                atomic: vec![1; sizes[2]],
            };
            let quantum = 64.min(program.quantum_limit());
            let (fuel, none): (u32, Option<Vec<Vec<u32>>>) = (256, None);
            let mut request =
                reference_request(&program, lanes, fuel, quantum, &memory, &none, &[]);
            let outcome = catch_unwind(AssertUnwindSafe(
                || -> Result<(String, usize, Value), &'static str> {
                    let mut session = match CpuSession::new(
                        program,
                        launch(lanes, fuel, quantum),
                        memory,
                        none,
                    ) {
                        Ok(session) => session,
                        Err(error) => return Err(error.class),
                    };
                    let mut outcome = session.run().map_err(|e| e.class)?;
                    let mut refills = 0;
                    while let Some(ticket) = outcome.continuation.take() {
                        if outcome.status == RunStatus::FuelExhausted {
                            break;
                        }
                        let snapshot = session.snapshot();
                        outcome = session
                            .resume(ticket, &snapshot, 0)
                            .map_err(|e| e.error.class)?;
                        refills += 1;
                    }
                    Ok((
                        format!("{:?}", outcome.status),
                        refills,
                        session.observation(),
                    ))
                },
            ));
            match outcome {
                Err(_) => summary.panics.push(format!(
                    "CPU panicked executing accepted mutant {} from {}",
                    hex(digest),
                    a.family
                )),
                Ok(Err(class)) => {
                    *summary.launch_refusals.entry(class.to_owned()).or_default() += 1
                }
                Ok(Ok((status, refills, observation))) => {
                    *summary.statuses.entry(status).or_default() += 1;
                    for lane in observation["lanes"].as_array().unwrap() {
                        let fault = lane["fault"].as_u64().unwrap();
                        *summary.faults.entry(fault).or_default() += 1;
                    }
                    request["refills"] = json!(vec![0; refills]);
                    requests.push(request);
                    observed.push((hex(digest), a.family.clone(), observation));
                }
            }
        }
        let reference = reference_batch(&requests);
        for ((digest, family, cpu), reference) in observed.into_iter().zip(reference) {
            if cpu == reference {
                summary.reference_equal += 1;
            } else {
                summary
                    .reference_mismatches
                    .push(format!("{digest} ({family})"));
            }
        }
        summary
    }

    pub fn receipt(&self, execution: &ExecutionSummary) -> Value {
        let total: u64 = self.families.values().map(|f| f.mutants).sum();
        let mut classes: BTreeMap<String, u64> = BTreeMap::new();
        for f in self.families.values() {
            for (class, n) in &f.classes {
                *classes.entry(class.clone()).or_default() += n;
            }
        }
        let generated: BTreeSet<&String> = self
            .families
            .iter()
            .filter(|(n, _)| *n != "fixtures")
            .flat_map(|(_, f)| f.classes.keys())
            .collect();
        json!({
            "mutants": total,
            "families": self.families.iter().map(|(n, f)| (n.clone(), json!({"mutants": f.mutants, "accepted": f.accepted, "rejected_by_class": f.classes}))).collect::<BTreeMap<_, _>>(),
            "rejection_classes_observed": classes,
            "classes_reached_by_generated_families": generated,
            "unique_accepted_mutants": self.accepted.len(),
            "accepted_with_stale_original_trust": self.original_trust_accepted,
            "identity_edits_not_counted_as_mutants": self.identity_edits,
            "verifier_panics": self.panics,
            "unknown_rejection_classes": self.unknown_classes,
            "guard_skip_kills": self.guard_kills,
            "execution": {
                "statuses": execution.statuses,
                "lane_fault_codes": execution.faults.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>(),
                "launch_refusals": execution.launch_refusals,
                "cpu_panics": execution.panics,
                "reference_equal": execution.reference_equal,
                "reference_mismatches": execution.reference_mismatches,
            },
        })
    }
}

#[derive(Default)]
pub struct ExecutionSummary {
    pub statuses: BTreeMap<String, u64>,
    pub faults: BTreeMap<u64, u64>,
    pub launch_refusals: BTreeMap<String, u64>,
    pub panics: Vec<String>,
    pub reference_equal: u64,
    pub reference_mismatches: Vec<String>,
}

/// Encode a builder's contents without the producer's verification (the mutant instruction is deliberately illegal).
pub fn raw_image(b: &ImageBuilder) -> Vec<u8> {
    let mut h = [0u32; HEADER_WORDS];
    h[H_MAGIC] = MAGIC;
    h[H_FORMAT_VERSION] = FORMAT_VERSION;
    h[H_PROFILE_ID] = PROFILE_ID;
    h[H_WORD_COUNT] = b.instructions.len() as u32 * INSTRUCTION_WORDS;
    h[H_ENTRY_WORD] = b.entry;
    h[H_CONSTANT_COUNT] = b.constants.len() as u32;
    h[H_REGISTER_COUNT] = b.registers.len() as u32;
    h[H_REGION_COUNT] = b.regions.len() as u32;
    h[H_STACK_LIMIT] = b.stack_limit;
    h[H_QUANTUM_LIMIT] = MAX_QUANTUM;
    h[H_HEADER_BYTES] = 128;
    h[H_INSTRUCTION_BYTES] = 16;
    h[H_REGION_BYTES] = 32;
    h[H_OUTPUT_REGISTER] = b.output.unwrap_or(u32::MAX);
    for (slot, bytes) in h[24..32].iter_mut().zip(SCHEMA_SHA256.as_chunks::<4>().0) {
        *slot = u32::from_le_bytes(*bytes);
    }
    let mut words = h.to_vec();
    for w in &b.instructions {
        words.extend([w.opcode, w.x, w.y, w.z]);
    }
    for c in &b.constants {
        words.extend([c.kind as u32, c.bits]);
    }
    words.extend(b.registers.iter().map(|t| *t as u32));
    for r in &b.regions {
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
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    reseal(&bytes)
}
