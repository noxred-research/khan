use crate::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    Ready,
    Complete,
    Yielded,
    FuelExhausted,
    Faulted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchDescriptor {
    pub lanes: u32,
    pub workgroup_size: u32,
    pub workgroups: [u32; 3],
    pub quantum: u32,
    pub fuel: u32,
    pub generation: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuestMemory {
    pub read_only: Vec<u32>,
    pub lane_partitioned: Vec<u32>,
    pub atomic: Vec<u32>,
}
impl GuestMemory {
    pub fn empty() -> Self {
        Self::default()
    }
}
#[derive(Clone, Debug)]
pub struct LaneState {
    pub pc: u32,
    pub sp: u32,
    pub zero: u32,
    pub halted: u32,
    pub fault: u32,
    pub fuel: u32,
    pub executed: u32,
    pub padding: u32,
    pub(crate) regs: [u32; 64],
    pub(crate) stack: [u32; 64],
}
impl LaneState {
    pub fn registers(&self) -> &[u32; 64] {
        &self.regs
    }
}
/// Safe callers cannot manufacture or clone resume authority. Serialized state
/// alone is not this capability, and cannot authorize a session or replay.
/// ```compile_fail
/// fn duplicate(ticket: khan_common_vm::Continuation) { let _ = ticket.clone(); }
/// ```
/// ```compile_fail
/// fn deserialize(bytes: Vec<u8>) -> khan_common_vm::Continuation { bytes.into() }
/// ```
#[derive(Debug)]
pub struct Continuation {
    issuer: Arc<()>,
    format: u32,
    profile: u32,
    program: [u8; 32],
    generation: u32,
    revision: u32,
    fuel: u32,
    snapshot: [u8; 32],
}
#[derive(Debug)]
pub struct ResumeError {
    pub error: VerifyError,
    pub ticket: Continuation,
}
#[derive(Debug)]
pub struct DispatchOutcome {
    pub status: RunStatus,
    pub fuel: u32,
    pub executed: u64,
    pub padding: u64,
    pub continuation: Option<Continuation>,
}
pub struct CpuSession {
    program: Arc<VerifiedProgram>,
    issuer: Arc<()>,
    launch: LaunchDescriptor,
    lanes: Vec<LaneState>,
    memory: GuestMemory,
    status: RunStatus,
    revision: u32,
    pending: Option<u32>,
    work: u64,
}
fn err(class: &'static str, message: &'static str) -> VerifyError {
    VerifyError { class, message }
}
fn check(class: &'static str, condition: bool, message: &'static str) -> Result<(), VerifyError> {
    if condition {
        Ok(())
    } else {
        Err(err(class, message))
    }
}
impl CpuSession {
    pub fn observation(&self) -> serde_json::Value {
        serde_json::json!({"status":format!("{:?}",self.status),"fuel":self.launch.fuel,"executed":self.lanes.iter().map(|s|u64::from(s.executed)).sum::<u64>(),"padding":self.lanes.iter().map(|s|u64::from(s.padding)).sum::<u64>(),"outputs":self.outputs().ok().map(|c|c.into_iter().map(|c|c.bits).collect::<Vec<_>>()),"memory":{"read_only":self.memory.read_only,"lane_partitioned":self.memory.lane_partitioned,"atomic":self.memory.atomic},"lanes":self.lanes.iter().map(|s|serde_json::json!({"pc":s.pc,"sp":s.sp,"zero":s.zero,"halted":s.halted,"fault":s.fault,"fuel":s.fuel,"executed":s.executed,"padding":s.padding,"registers":s.regs[..self.program.register_types().len()],"stack":s.stack.as_slice()})).collect::<Vec<_>>()})
    }
    pub fn new(
        program: VerifiedProgram,
        launch: LaunchDescriptor,
        memory: GuestMemory,
        initial: Option<Vec<Vec<u32>>>,
    ) -> Result<Self, VerifyError> {
        check(
            "launch",
            launch.lanes > 0
                && launch.lanes <= MAX_LANES
                && launch.workgroup_size > 0
                && launch.workgroup_size <= 256
                && launch.workgroups[1..] == [1, 1]
                && launch.workgroups[0].checked_mul(launch.workgroup_size) == Some(launch.lanes),
            "exact1D dispatch must match every lane",
        )?;
        check(
            "launch",
            launch.quantum > 0
                && launch.quantum <= program.quantum_limit()
                && launch.generation > 0,
            "quantum/generation domain",
        )?;
        let total = memory
            .read_only
            .len()
            .checked_add(memory.lane_partitioned.len())
            .and_then(|n| n.checked_add(memory.atomic.len()));
        check(
            "memory",
            total.is_some_and(|n| n <= MAX_GUEST_WORDS as usize),
            "guest memory aggregate capacity",
        )?;
        for region in program.regions() {
            if region.class == RegionClass::LanePartitioned {
                check(
                    "launch",
                    region.partitions == launch.lanes,
                    "partition/launch lane agreement",
                )?;
            }
            let data = match region.class {
                RegionClass::ReadOnly => &memory.read_only,
                RegionClass::LanePartitioned => &memory.lane_partitioned,
                RegionClass::AtomicOnly => &memory.atomic,
            };
            let end = region
                .base
                .checked_add(region.length)
                .ok_or_else(|| err("memory", "region extent overflow"))?
                as usize;
            check(
                "memory",
                end <= data.len(),
                "physical guest backing too short",
            )?;
            if region.kind == ValueType::Bool {
                check(
                    "input",
                    data[region.base as usize..end].iter().all(|v| *v <= 1),
                    "boolean guest bits",
                )?;
            }
        }
        if let Some(values) = &initial {
            check(
                "input",
                values.len() == launch.lanes as usize,
                "one register input row per lane",
            )?;
            for row in values {
                check(
                    "input",
                    row.len() == program.register_types().len(),
                    "register input row length",
                )?;
                for (bits, kind) in row.iter().zip(program.register_types()) {
                    check(
                        "input",
                        *kind != ValueType::Bool || *bits <= 1,
                        "boolean register input bits",
                    )?;
                }
            }
        }
        let mut lanes = Vec::new();
        lanes
            .try_reserve_exact(launch.lanes as usize)
            .map_err(|_| err("allocation", "lane state allocation failed"))?;
        for i in 0..launch.lanes as usize {
            let mut regs = [0; 64];
            if let Some(values) = &initial {
                regs[..values[i].len()].copy_from_slice(&values[i]);
            }
            lanes.push(LaneState {
                pc: program.entry_word(),
                sp: 0,
                zero: 0,
                halted: 0,
                fault: 0,
                fuel: launch.fuel,
                executed: 0,
                padding: 0,
                regs,
                stack: [0; 64],
            });
        }
        let work = total.unwrap() as u64 + u64::from(launch.lanes) * 128;
        check(
            "host_quota",
            work <= u64::from(MAX_SESSION_WORK),
            "initialization work budget",
        )?;
        Ok(Self {
            program: Arc::new(program),
            issuer: Arc::new(()),
            launch,
            lanes,
            memory,
            status: RunStatus::Ready,
            revision: 0,
            pending: None,
            work,
        })
    }
    pub fn lane(&self, index: usize) -> Option<&LaneState> {
        self.lanes.get(index)
    }
    pub fn audit_memory(&self) -> &GuestMemory {
        &self.memory
    }
    /// Guest buffers may contain partial writes after a fault. This accessor
    /// qualifies them as outputs only after every lane completed without fault.
    pub fn completed_memory(&self) -> Result<&GuestMemory, VerifyError> {
        check(
            "outputs",
            self.status == RunStatus::Complete,
            "guest outputs invalid until completed nonfaulted execution",
        )?;
        Ok(&self.memory)
    }
    pub fn outputs(&self) -> Result<Vec<Constant>, VerifyError> {
        check(
            "outputs",
            self.status == RunStatus::Complete,
            "outputs invalid until completed nonfaulted execution",
        )?;
        let Some(index) = self.program.output_register() else {
            return Ok(Vec::new());
        };
        Ok(self
            .lanes
            .iter()
            .map(|s| Constant {
                kind: self.program.register_types()[index],
                bits: s.regs[index],
            })
            .collect())
    }
    pub fn snapshot(&self) -> Vec<u8> {
        let mut words = vec![
            FORMAT_VERSION,
            PROFILE_ID,
            self.launch.generation,
            self.revision,
            self.launch.fuel,
            self.launch.lanes,
            self.launch.quantum,
        ];
        for c in self.program.digest().as_chunks::<4>().0 {
            words.push(u32::from_le_bytes(*c));
        }
        for s in &self.lanes {
            words.extend([
                FORMAT_VERSION,
                PROFILE_ID,
                self.launch.generation,
                self.revision,
            ]);
            for c in self.program.digest().as_chunks::<4>().0 {
                words.push(u32::from_le_bytes(*c));
            }
            words.extend([
                s.pc, s.sp, s.zero, s.halted, s.fault, s.fuel, s.executed, s.padding,
            ]);
            words.extend(s.regs);
            words.extend(s.stack);
        }
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for word in words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes
    }
    pub fn run(&mut self) -> Result<DispatchOutcome, VerifyError> {
        check(
            "continuation_identity",
            self.pending.is_none(),
            "pending capability must authorize resume",
        )?;
        check(
            "state",
            self.status == RunStatus::Ready,
            "session has already started or terminated",
        )?;
        self.dispatch(self.launch.fuel)
    }
    // Return the nonClone authority inline on validation failure; no allocation
    // or implicit capability loss is introduced solely to shrink the error.
    #[allow(clippy::result_large_err)]
    pub fn resume(
        &mut self,
        ticket: Continuation,
        snapshot: &[u8],
        refill: u32,
    ) -> Result<DispatchOutcome, ResumeError> {
        let validated = (|| {
            check(
                "continuation_version",
                ticket.format == FORMAT_VERSION,
                "capability format mismatch",
            )?;
            check(
                "continuation_profile",
                ticket.profile == PROFILE_ID,
                "capability profile mismatch",
            )?;
            check(
                "continuation_identity",
                Arc::ptr_eq(&ticket.issuer, &self.issuer)
                    && ticket.program == self.program.digest(),
                "different session/program capability",
            )?;
            check(
                "continuation_generation",
                ticket.generation == self.launch.generation,
                "resource generation mismatch",
            )?;
            check(
                "continuation_revision",
                self.pending == Some(ticket.revision) && ticket.revision == self.revision,
                "stale/reordered/consumed checkpoint",
            )?;
            check(
                "continuation_fuel",
                ticket.fuel == self.launch.fuel && self.lanes.iter().all(|s| s.fuel == ticket.fuel),
                "fuel must equal authenticated checkpoint",
            )?;
            let current_snapshot = self.snapshot();
            check(
                "continuation_identity",
                snapshot == current_snapshot.as_slice()
                    && <[u8; 32]>::from(Sha256::digest(&current_snapshot)) == ticket.snapshot,
                "serialized state changed",
            )?;
            for s in &self.lanes {
                check(
                    "continuation_pc",
                    s.pc % INSTRUCTION_WORDS == 0 && s.pc < self.program.word_count(),
                    "PC boundary",
                )?;
                let fact = self.program.pc_facts()[(s.pc / INSTRUCTION_WORDS) as usize]
                    .as_ref()
                    .ok_or_else(|| err("continuation_pc", "unreachable checkpoint"))?;
                check(
                    "continuation_stack",
                    s.sp as usize == fact.stack_types.len()
                        && s.zero <= 1
                        && s.halted <= 1
                        && s.fault == 0,
                    "typed checkpoint/control shape",
                )?;
                for (kind, bits) in fact.stack_types.iter().zip(s.stack) {
                    check(
                        "continuation_stack",
                        *kind != ValueType::Bool || bits <= 1,
                        "boolean stack bits",
                    )?;
                }
            }
            let fuel = self
                .launch
                .fuel
                .checked_add(refill)
                .ok_or_else(|| err("continuation_fuel", "u32 refill overflow"))?;
            self.preflight(fuel)?;
            Ok(fuel)
        })();
        match validated {
            Err(error) => Err(ResumeError { error, ticket }),
            Ok(fuel) => {
                self.pending = None;
                self.dispatch(fuel)
                    .map_err(|error| ResumeError { error, ticket })
            }
        }
    }
    fn preflight(&self, fuel: u32) -> Result<u64, VerifyError> {
        let slots = u64::from(fuel.min(self.launch.quantum));
        let work = slots
            .checked_mul(u64::from(self.launch.lanes))
            .and_then(|n| {
                n.checked_add(u64::from(self.launch.lanes) * CONTROL_LANE_WORDS as u64 * 6 + 1)
            })
            .ok_or_else(|| err("host_quota", "dispatch work overflow"))?;
        check(
            "host_quota",
            work <= u64::from(MAX_DISPATCH_WORK)
                && self
                    .work
                    .checked_add(work)
                    .is_some_and(|n| n <= u64::from(MAX_SESSION_WORK)),
            "dispatch/cumulative work budget",
        )?;
        check(
            "continuation_revision",
            self.revision < u32::MAX,
            "revision exhaustion",
        )?;
        Ok(work)
    }
    fn dispatch(&mut self, fuel: u32) -> Result<DispatchOutcome, VerifyError> {
        let work = self.preflight(fuel)?;
        let slots = fuel.min(self.launch.quantum);
        for (lane, s) in self.lanes.iter_mut().enumerate() {
            s.fuel = fuel;
            for _ in 0..slots {
                s.fuel -= 1;
                if s.halted != 0 || s.fault != 0 {
                    s.padding += 1;
                    continue;
                }
                s.executed += 1;
                let Some(word) = self
                    .program
                    .instructions()
                    .get((s.pc / INSTRUCTION_WORDS) as usize)
                    .copied()
                else {
                    s.fault = FAULT_ILLEGAL_STATE;
                    continue;
                };
                let old_pc = s.pc;
                let mut ctx = StepContext {
                    program: &self.program,
                    state: s,
                    memory: &mut self.memory,
                    lane: lane as u32,
                    jumped: false,
                };
                crate::cpu_generated::execute(&mut ctx, word);
                if ctx.state.halted == 0 && ctx.state.fault == 0 && !ctx.jumped {
                    ctx.state.pc = old_pc + INSTRUCTION_WORDS;
                }
            }
        }
        self.work += work;
        self.revision += 1;
        self.launch.fuel = fuel - slots;
        self.status = if self.lanes.iter().any(|s| s.fault != 0) {
            RunStatus::Faulted
        } else if self.lanes.iter().all(|s| s.halted != 0) {
            RunStatus::Complete
        } else if self.launch.fuel == 0 {
            RunStatus::FuelExhausted
        } else {
            RunStatus::Yielded
        };
        let continuation = if matches!(self.status, RunStatus::Yielded | RunStatus::FuelExhausted) {
            self.pending = Some(self.revision);
            Some(Continuation {
                issuer: self.issuer.clone(),
                format: FORMAT_VERSION,
                profile: PROFILE_ID,
                program: self.program.digest(),
                generation: self.launch.generation,
                revision: self.revision,
                fuel: self.launch.fuel,
                snapshot: Sha256::digest(self.snapshot()).into(),
            })
        } else {
            None
        };
        Ok(DispatchOutcome {
            status: self.status,
            fuel: self.launch.fuel,
            executed: self.lanes.iter().map(|s| u64::from(s.executed)).sum(),
            padding: self.lanes.iter().map(|s| u64::from(s.padding)).sum(),
            continuation,
        })
    }
}
pub struct StepContext<'a> {
    program: &'a VerifiedProgram,
    state: &'a mut LaneState,
    memory: &'a mut GuestMemory,
    lane: u32,
    jumped: bool,
}
impl StepContext<'_> {
    fn fault(&mut self, value: u32) {
        if self.state.fault == 0 {
            self.state.fault = value;
        }
    }
    pub fn illegal_state(&mut self) {
        self.fault(FAULT_ILLEGAL_STATE)
    }
    fn put(&mut self, index: u32, bits: u32, zero: bool) {
        self.state.regs[index as usize] = bits;
        if zero {
            self.state.zero = u32::from(bits == 0);
        }
    }
    pub fn execute_operation(&mut self, op: &str, ty: ValueType, w: InstructionWord, zero: bool) {
        let binary = matches!(
            op,
            "add"
                | "sub"
                | "mul"
                | "bit_and"
                | "and"
                | "bit_or"
                | "or"
                | "bit_xor"
                | "eq"
                | "lt"
                | "rotl"
                | "rotr"
                | "shl"
                | "shr"
                | "div"
                | "rem"
        );
        let a = if binary || matches!(op, "move" | "neg" | "bit_not" | "not") {
            self.state.regs[w.y as usize]
        } else {
            0
        };
        let b = if binary || matches!(op, "load" | "store" | "atomic_add") {
            self.state.regs[w.z as usize]
        } else {
            0
        };
        match op {
            "nop" => {}
            "halt" => self.state.halted = 1,
            "trap" => self.fault(FAULT_EXPLICIT_TRAP),
            "unsupported" => self.illegal_state(),
            "constant" => self.put(w.x, self.program.constants()[w.y as usize].bits, zero),
            "move" => self.put(w.x, a, zero),
            "lane_id" => self.put(w.x, self.lane, zero),
            "push" => {
                if self.state.sp >= self.program.stack_limit() {
                    self.fault(FAULT_STACK)
                } else {
                    self.state.stack[self.state.sp as usize] = self.state.regs[w.x as usize];
                    self.state.sp += 1;
                }
            }
            "pop" => {
                if self.state.sp == 0 {
                    self.fault(FAULT_STACK)
                } else {
                    self.state.sp -= 1;
                    self.put(w.x, self.state.stack[self.state.sp as usize], zero)
                }
            }
            "jump" => {
                self.state.pc = w.x;
                self.jumped = true;
            }
            "branch_false" => {
                if self.state.regs[w.x as usize] == 0 {
                    self.state.pc = w.y;
                    self.jumped = true;
                }
            }
            "load" | "store" | "atomic_add" => {
                let r = &self.program.regions()[w.y as usize];
                let offset = b;
                let address = match r.class {
                    RegionClass::LanePartitioned
                        if self.lane < r.partitions && offset < r.stride =>
                    {
                        r.base
                            .checked_add(self.lane.checked_mul(r.stride).unwrap())
                            .and_then(|n| n.checked_add(offset))
                    }
                    RegionClass::ReadOnly | RegionClass::AtomicOnly if offset < r.length => {
                        r.base.checked_add(offset)
                    }
                    _ => None,
                };
                let Some(address) = address else {
                    self.fault(FAULT_BOUNDS);
                    return;
                };
                let data = match r.class {
                    RegionClass::ReadOnly => &mut self.memory.read_only,
                    RegionClass::LanePartitioned => &mut self.memory.lane_partitioned,
                    RegionClass::AtomicOnly => &mut self.memory.atomic,
                };
                let Some(value) = data.get_mut(address as usize) else {
                    self.fault(FAULT_BOUNDS);
                    return;
                };
                if op == "load" {
                    let bits = *value;
                    self.put(w.x, bits, zero);
                } else if op == "store" {
                    *value = self.state.regs[w.x as usize];
                } else {
                    *value = value.wrapping_add(self.state.regs[w.x as usize]);
                }
            }
            _ => {
                let value = match op {
                    "add" => Some(a.wrapping_add(b)),
                    "sub" => Some(a.wrapping_sub(b)),
                    "mul" => Some(a.wrapping_mul(b)),
                    "bit_and" | "and" => Some(a & b),
                    "bit_or" | "or" => Some(a | b),
                    "bit_xor" => Some(a ^ b),
                    "neg" => Some(a.wrapping_neg()),
                    "bit_not" => Some(!a),
                    "not" => Some(u32::from(a == 0)),
                    "eq" => Some(u32::from(a == b)),
                    "lt" => Some(u32::from(if ty == ValueType::I32 {
                        (a as i32) < (b as i32)
                    } else {
                        a < b
                    })),
                    "rotl" => Some(a.rotate_left(b)),
                    "rotr" => Some(a.rotate_right(b)),
                    "shl" | "shr" => {
                        if b >= 32 {
                            self.fault(FAULT_SHIFT);
                            None
                        } else if op == "shl" {
                            Some(a << b)
                        } else if ty == ValueType::I32 {
                            Some(((a as i32) >> b) as u32)
                        } else {
                            Some(a >> b)
                        }
                    }
                    "div" | "rem" => {
                        if b == 0 {
                            self.fault(FAULT_DIV_ZERO);
                            None
                        } else if ty == ValueType::I32 && a == 0x80000000 && b == u32::MAX {
                            self.fault(FAULT_DIV_OVERFLOW);
                            None
                        } else if ty == ValueType::I32 {
                            Some(if op == "div" {
                                ((a as i32) / (b as i32)) as u32
                            } else {
                                ((a as i32) % (b as i32)) as u32
                            })
                        } else {
                            Some(if op == "div" { a / b } else { a % b })
                        }
                    }
                    _ => {
                        self.illegal_state();
                        None
                    }
                };
                if let Some(value) = value {
                    self.put(w.x, value, zero);
                }
            }
        }
    }
}

#[cfg(test)]
mod authenticated_fields {
    use super::*;
    #[test]
    fn test_only_capability_field_mutations_are_rejected_before_any_live_mutation() {
        for class in [
            "continuation_version",
            "continuation_profile",
            "continuation_identity",
            "continuation_generation",
            "continuation_revision",
            "continuation_fuel",
        ] {
            let mut b = ImageBuilder::default();
            b.emit(Opcode::NOP, 0, 0, 0).unwrap();
            b.emit(Opcode::HALT, 0, 0, 0).unwrap();
            let image = b.finish().unwrap();
            let mut s = CpuSession::new(
                verify(image.bytes(), image.trusted_digest()).unwrap(),
                LaunchDescriptor {
                    lanes: 1,
                    workgroup_size: 1,
                    workgroups: [1, 1, 1],
                    fuel: 3,
                    quantum: 1,
                    generation: 7,
                },
                GuestMemory::empty(),
                None,
            )
            .unwrap();
            let mut ticket = s.run().unwrap().continuation.unwrap();
            let snapshot = s.snapshot();
            let before = s.observation();
            match class {
                "continuation_version" => ticket.format += 1,
                "continuation_profile" => ticket.profile += 1,
                "continuation_identity" => ticket.program[0] ^= 1,
                "continuation_generation" => ticket.generation += 1,
                "continuation_revision" => ticket.revision += 1,
                "continuation_fuel" => ticket.fuel += 1,
                _ => unreachable!(),
            };
            assert_eq!(
                s.resume(ticket, &snapshot, 0).unwrap_err().error.class,
                class
            );
            assert_eq!(s.observation(), before);
            assert_eq!(s.snapshot(), snapshot);
        }
    }
}
