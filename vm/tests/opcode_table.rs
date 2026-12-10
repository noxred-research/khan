//! P012-T01 opcode-table consistency. The instruction schema is the single declaration of every opcode's operands,
//! register/stack/flag effects, fault classes and control flow. This file proves that declaration three ways:
//!
//! 1. the shipped decoder, verifier spec and generated CPU/reference dispatch agree with every schema row;
//! 2. every executable opcode, run on the real `CpuSession`, has exactly the declared effects over an edge-value matrix
//!    and agrees with an oracle written here from first principles and with the independent Python reference;
//! 3. the generator refuses declarations that disagree with their operation, and the effect checker itself rejects a
//!    wrong declaration (it is not vacuous).
mod support;
use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use support::*;

#[derive(Clone, Debug)]
struct Declared {
    name: String,
    opcode: u32,
    operation: String,
    kinds: Vec<String>,
    types: Vec<String>,
    value_type: String,
    writes: bool,
    pops: usize,
    pushes: usize,
    set_zero: bool,
    faults: BTreeSet<u32>,
    flow: String,
    implemented: bool,
    gpu_legal: bool,
}

fn declared() -> Vec<Declared> {
    let table = schema();
    let codes = &table["faults"];
    table["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| Declared {
            name: r["name"].as_str().unwrap().to_owned(),
            opcode: r["opcode"].as_u64().unwrap() as u32,
            operation: r["operation"].as_str().unwrap().to_owned(),
            kinds: strings(&r["operand_kinds"]),
            types: strings(&r["operand_types"]),
            value_type: r["value_type"].as_str().unwrap().to_owned(),
            writes: !r["register_write"].as_array().unwrap().is_empty(),
            pops: r["stack_effect"]["pop"].as_u64().unwrap() as usize,
            pushes: r["stack_effect"]["push"].as_u64().unwrap() as usize,
            set_zero: r["flag_effect"] == "set_zero",
            faults: r["fault_classes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| codes[f.as_str().unwrap()].as_u64().unwrap() as u32)
                .collect(),
            flow: r["flow"].as_str().unwrap().to_owned(),
            implemented: r["implemented"].as_bool().unwrap(),
            gpu_legal: r["gpu_legal"].as_bool().unwrap(),
        })
        .collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}

fn opcode(d: &Declared) -> Opcode {
    Opcode::decode(d.opcode).unwrap()
}

fn kind(name: &str) -> ValueType {
    match name {
        "I32" => ValueType::I32,
        "U32" => ValueType::U32,
        "Bool" => ValueType::Bool,
        other => panic!("not a register type: {other}"),
    }
}

fn executable(rows: &[Declared]) -> Vec<&Declared> {
    rows.iter()
        .filter(|d| d.operation != "unsupported")
        .collect()
}

// ---- 1. schema rows against the shipped decoder, verifier spec and generated dispatch ------------------------------------------

#[test]
fn schema_rows_agree_with_shipped_decoder_spec_and_generated_sources() {
    let rows = declared();
    let cpu = include_str!("../generated/cpu.rs");
    let reference = include_str!("../generated/reference.py");
    let ids: BTreeSet<u32> = rows.iter().map(|d| d.opcode).collect();
    assert_eq!(ids.len(), rows.len(), "opcode numbers are unique");
    for d in &rows {
        let op = Opcode::decode(d.opcode).unwrap_or_else(|| panic!("{} undecodable", d.name));
        assert_eq!(op as u32, d.opcode);
        assert_eq!(format!("{op:?}"), d.name);
        let spec = instruction_spec(d.opcode).unwrap_or_else(|| panic!("{} has no spec", d.name));
        assert_eq!(spec.name, d.name);
        assert_eq!(spec.operation, d.operation, "{}", d.name);
        assert_eq!(format!("{:?}", spec.value_type), d.value_type, "{}", d.name);
        assert_eq!(spec.pops, d.pops, "{}", d.name);
        assert_eq!(spec.pushes, d.pushes, "{}", d.name);
        assert_eq!(spec.writes, d.writes, "{}", d.name);
        assert_eq!(spec.set_zero, d.set_zero, "{}", d.name);
        assert_eq!(spec.implemented, d.implemented, "{}", d.name);
        assert_eq!(spec.gpu_legal, d.gpu_legal, "{}", d.name);
        assert_eq!(
            format!("{:?}", spec.flow).to_lowercase(),
            d.flow,
            "{}",
            d.name
        );
        let kinds: Vec<String> = spec
            .operands
            .iter()
            .map(|k| format!("{k:?}").to_lowercase())
            .collect();
        assert_eq!(kinds, d.kinds, "{}", d.name);
        let types: Vec<String> = spec.types.iter().map(|t| format!("{t:?}")).collect();
        assert_eq!(types, d.types, "{}", d.name);
        // Every opcode has generated CPU dispatch and generated reference dispatch bound to the declared operation.
        let zero = if d.set_zero { "true" } else { "false" };
        let line = format!(
            "{}=>ctx.execute_operation(\"{}\",ValueType::{},word,{zero}),",
            d.opcode, d.operation, d.value_type
        );
        assert!(
            cpu.contains(&line),
            "generated CPU lacks dispatch for {}",
            d.name
        );
        assert!(
            reference.contains(&format!("DISPATCH[{}]=op_{}", d.opcode, d.name)),
            "generated reference lacks dispatch for {}",
            d.name
        );
    }
    // Nothing outside the table decodes: the whole low domain and the full-width edge values.
    let mut domain: Vec<u32> = (0..=4096).collect();
    domain.extend([
        0x7fff_ffff,
        0x8000_0000,
        0xffff_fffe,
        u32::MAX,
        0x0001_0000,
        0x0100_0000,
    ]);
    for value in domain {
        assert_eq!(
            Opcode::decode(value).is_some(),
            ids.contains(&value),
            "decode {value}"
        );
        assert_eq!(
            instruction_spec(value).is_some(),
            ids.contains(&value),
            "spec {value}"
        );
    }
    // The generated CPU dispatch has exactly one arm per schema row.
    assert_eq!(cpu.matches("=>ctx.execute_operation(").count(), rows.len());
    assert_eq!(
        reference.matches("DISPATCH[").count(),
        rows.len(),
        "one reference arm per row"
    );
}

#[test]
fn non_executable_opcodes_are_refused_by_the_verifier_with_the_class_their_flags_declare() {
    let mut refused = Vec::new();
    for d in declared().iter().filter(|d| !d.implemented || !d.gpu_legal) {
        let mut b = ImageBuilder::default();
        b.emit(opcode(d), 0, 0, 0).unwrap();
        b.emit(Opcode::HALT, 0, 0, 0).unwrap();
        let error = b.finish().rejection();
        let expected = if !d.implemented {
            "unimplemented_opcode"
        } else {
            "forbidden_gpu_opcode"
        };
        assert_eq!(error.class, expected, "{}", d.name);
        refused.push((d.name.clone(), error.class));
    }
    assert_eq!(
        refused.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["CALL", "RET", "HOST_IMPORT", "RESERVED_UNIMPLEMENTED"]
    );
}

// ---- 2. effects of every executable opcode, observed on the real CPU session --------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Snap {
    pc: u32,
    sp: u32,
    zero: u32,
    halted: u32,
    fault: u32,
    regs: Vec<u32>,
}

fn snap(session: &CpuSession, lane: usize, registers: usize) -> Snap {
    let s = session.lane(lane).unwrap();
    Snap {
        pc: s.pc,
        sp: s.sp,
        zero: s.zero,
        halted: s.halted,
        fault: s.fault,
        regs: s.registers()[..registers].to_vec(),
    }
}

struct Probe {
    /// states[step][lane]: state after the prefix, then after each probed instruction (shorter when a lane faulted).
    states: Vec<Vec<Snap>>,
    memory: Vec<GuestMemory>,
    request: Value,
    observation: Value,
}

/// Run `steps[0]` instructions, then `steps[1]`, ... on the real session, observing every boundary through the
/// authenticated one-shot continuation path. The same launch is described to the independent Python reference.
fn probe(
    builder: ImageBuilder,
    lanes: u32,
    memory: GuestMemory,
    initial: Vec<Vec<u32>>,
    steps: &[u32],
) -> Probe {
    let image = builder.finish().unwrap();
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let registers = program.register_types().len();
    let initial = Some(initial);
    let mut request = reference_request(&program, lanes, steps[0], 64, &memory, &initial, &[]);
    let mut session =
        CpuSession::new(program, launch(lanes, steps[0], 64), memory, initial).unwrap();
    let mut outcome = session.run().unwrap();
    let mut states = Vec::new();
    let mut mems = Vec::new();
    let mut refills = Vec::new();
    let mut step = 0;
    loop {
        states.push(
            (0..lanes as usize)
                .map(|l| snap(&session, l, registers))
                .collect::<Vec<_>>(),
        );
        mems.push(session.audit_memory().clone());
        step += 1;
        let Some(ticket) = outcome.continuation.take() else {
            break;
        };
        if step == steps.len() {
            break;
        }
        let snapshot = session.snapshot();
        outcome = session.resume(ticket, &snapshot, steps[step]).unwrap();
        refills.push(steps[step]);
    }
    request["refills"] = json!(refills);
    Probe {
        states,
        memory: mems,
        request,
        observation: session.observation(),
    }
}

/// Declared effects against what one instruction did to one lane. Returns every disagreement.
fn violations(d: &Declared, x: u32, target: u32, before: &Snap, after: &Snap) -> Vec<String> {
    let mut out = Vec::new();
    if after.fault != 0 {
        if !d.faults.contains(&after.fault) {
            out.push(format!("fault {} is not declared", after.fault));
        }
        if after.regs != before.regs {
            out.push("registers changed on a faulting instruction".into());
        }
        if after.zero != before.zero {
            out.push("flag changed on a faulting instruction".into());
        }
        if after.sp != before.sp {
            out.push("stack changed on a faulting instruction".into());
        }
        if after.pc != before.pc {
            out.push("pc moved on a faulting instruction".into());
        }
        return out;
    }
    for (i, (a, b)) in after.regs.iter().zip(&before.regs).enumerate() {
        if a != b && !(d.writes && i == x as usize) {
            out.push(format!("undeclared write to r{i}"));
        }
    }
    if i64::from(after.sp) != i64::from(before.sp) + d.pushes as i64 - d.pops as i64 {
        out.push(format!(
            "stack depth {} -> {} disagrees with pop {} push {}",
            before.sp, after.sp, d.pops, d.pushes
        ));
    }
    if d.set_zero {
        if after.zero != u32::from(after.regs[x as usize] == 0) {
            out.push("flag does not describe the written value".into());
        }
    } else if after.zero != before.zero {
        out.push("undeclared flag write".into());
    }
    let next = before.pc + 4;
    let ok = match d.flow.as_str() {
        "next" => after.pc == next && after.halted == 0,
        "halt" => after.pc == before.pc && after.halted == 1,
        "jump" => after.pc == target && after.halted == 0,
        "branch" => (after.pc == target || after.pc == next) && after.halted == 0,
        other => panic!("flow {other} is not executable"),
    };
    if !ok {
        out.push(format!(
            "flow {} observed pc {} -> {}",
            d.flow, before.pc, after.pc
        ));
    }
    out
}

const EDGE: [u32; 12] = [
    0,
    1,
    2,
    3,
    31,
    32,
    33,
    0x7fff_ffff,
    0x8000_0000,
    0x8000_0001,
    0xffff_fffe,
    0xffff_ffff,
];

/// First-principles semantics by opcode *name* (never by the operation string the generated CPU dispatches on).
fn oracle(name: &str, a: u32, b: u32) -> Result<u32, u32> {
    let (base, ty) = name.rsplit_once('_').unwrap();
    let signed = ty == "I32";
    let (sa, sb) = (a as i32, b as i32);
    Ok(match base {
        "ADD" => a.wrapping_add(b),
        "SUB" => a.wrapping_sub(b),
        "MUL" => a.wrapping_mul(b),
        "DIV" | "REM" => {
            if b == 0 {
                return Err(FAULT_DIV_ZERO);
            }
            if signed {
                if sa == i32::MIN && sb == -1 {
                    return Err(FAULT_DIV_OVERFLOW);
                }
                (if base == "DIV" { sa / sb } else { sa % sb }) as u32
            } else if base == "DIV" {
                a / b
            } else {
                a % b
            }
        }
        "SHL" | "SHR" => {
            if b >= 32 {
                return Err(FAULT_SHIFT);
            }
            match (base, signed) {
                ("SHL", true) => (sa << b) as u32,
                ("SHL", false) => a << b,
                (_, true) => (sa >> b) as u32,
                (_, false) => a >> b,
            }
        }
        "BIT_AND" | "AND" => a & b,
        "BIT_OR" | "OR" => a | b,
        "BIT_XOR" => a ^ b,
        "EQ" => u32::from(a == b),
        "LT" => u32::from(if signed { sa < sb } else { a < b }),
        "NEG" => a.wrapping_neg(),
        "BIT_NOT" => !a,
        "NOT" => u32::from(a == 0),
        "ROTL" => a.rotate_left(b),
        "ROTR" => a.rotate_right(b),
        other => panic!("no oracle for {other}"),
    })
}

/// Registers: operands first, then three U32 registers used to set the zero flag before the probed instruction.
struct Layout {
    builder: ImageBuilder,
    flag: [u32; 3],
}

fn layout(types: &[ValueType]) -> Layout {
    let mut builder = ImageBuilder::default();
    for t in types {
        builder.register(*t).unwrap();
    }
    let flag = [0, 1, 2].map(|_| builder.register(ValueType::U32).unwrap());
    Layout { builder, flag }
}

impl Layout {
    /// One instruction that leaves the zero flag at `zero` (r_flag0 = 0, r_flag1 = 1 initially).
    fn set_flag(&mut self, zero: bool) {
        let [f0, f1, out] = self.flag;
        if zero {
            self.builder.emit(Opcode::SUB_U32, out, f0, f0).unwrap();
        } else {
            self.builder.emit(Opcode::ADD_U32, out, f1, f1).unwrap();
        }
    }
    fn row(&self, operands: &[u32]) -> Vec<u32> {
        let mut row = operands.to_vec();
        row.extend([0, 1, 0]);
        row
    }
}

#[derive(Default)]
struct Evidence {
    exercised: BTreeSet<String>,
    observed_faults: BTreeMap<String, BTreeSet<u32>>,
    cases: usize,
    requests: Vec<Value>,
    observations: Vec<Value>,
    violations: Vec<String>,
}

impl Evidence {
    fn record(
        &mut self,
        d: &Declared,
        x: u32,
        target: u32,
        p: Probe,
        step: usize,
        label: &str,
    ) -> Snap {
        // Lane 0 is the lane every single-lane probe observes; multi-lane probes check the other lanes themselves.
        let (before, after) = (&p.states[step - 1][0], &p.states[step][0]);
        for v in violations(d, x, target, before, after) {
            self.violations.push(format!("{} [{label}]: {v}", d.name));
        }
        if after.fault != 0 {
            self.observed_faults
                .entry(d.name.clone())
                .or_default()
                .insert(after.fault);
        }
        self.exercised.insert(d.name.clone());
        self.cases += 1;
        let after = after.clone();
        self.requests.push(p.request);
        self.observations.push(p.observation);
        after
    }
}

fn arithmetic(d: &Declared, e: &mut Evidence) {
    let binary = d.kinds[2] == "read";
    let (ta, tb) = (
        kind(&d.types[1]),
        if binary {
            kind(&d.types[2])
        } else {
            ValueType::U32
        },
    );
    let td = kind(&d.types[0]);
    let domain = |t: ValueType| -> Vec<u32> {
        if t == ValueType::Bool {
            vec![0, 1]
        } else {
            EDGE.to_vec()
        }
    };
    let right = if binary { domain(tb) } else { vec![0] };
    for a in domain(ta) {
        for &b in &right {
            let expect = oracle(&d.name, a, b);
            let sentinel = match (expect, td) {
                (Ok(r), ValueType::Bool) => 1 - r,
                (Ok(r), _) => !r,
                (Err(_), ValueType::Bool) => 1,
                (Err(_), _) => 0xa5a5_a5a5,
            };
            for zero in [true, false] {
                let mut l = layout(&[td, ta, tb]);
                l.set_flag(zero);
                l.builder
                    .emit(opcode(d), 0, 1, if binary { 2 } else { 0 })
                    .unwrap();
                l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
                let initial = vec![l.row(&[sentinel, a, b])];
                let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]);
                let label = format!("a={a:#x} b={b:#x} flag={}", u32::from(zero));
                let after = e.record(d, 0, 0, p, 1, &label);
                match expect {
                    Ok(r) => {
                        assert_eq!(after.fault, 0, "{} {label}", d.name);
                        assert_eq!(after.regs[0], r, "{} {label}: value", d.name);
                    }
                    Err(code) => assert_eq!(after.fault, code, "{} {label}: fault", d.name),
                }
            }
        }
    }
}

fn control(rows: &[Declared], e: &mut Evidence) {
    let by = |n: &str| rows.iter().find(|d| d.name == n).unwrap();
    for zero in [true, false] {
        let label = format!("flag={}", u32::from(zero));
        for name in ["NOP", "HALT", "TRAP"] {
            let d = by(name);
            let mut l = layout(&[]);
            l.set_flag(zero);
            l.builder.emit(opcode(d), 0, 0, 0).unwrap();
            l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
            let initial = vec![l.row(&[])];
            let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]);
            let after = e.record(d, 0, 0, p, 1, &label);
            if name == "TRAP" {
                assert_eq!(after.fault, FAULT_EXPLICIT_TRAP);
            } else if name == "HALT" {
                assert_eq!(after.halted, 1);
            }
        }
        // CONST and MOV in every value type; the destination starts at a sentinel distinct from the result.
        for (t, values) in [
            (ValueType::I32, vec![0x8000_0000u32, 7]),
            (ValueType::U32, vec![0, u32::MAX]),
            (ValueType::Bool, vec![0, 1]),
        ] {
            for v in values {
                let sentinel = if t == ValueType::Bool { 1 - v } else { !v };
                let d = by("CONST");
                let mut l = layout(&[t]);
                l.set_flag(zero);
                l.builder.constant(0, t, v).unwrap();
                l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
                let initial = vec![l.row(&[sentinel])];
                let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]);
                let after = e.record(d, 0, 0, p, 1, &format!("{label} {t:?} {v:#x}"));
                assert_eq!(after.regs[0], v, "CONST {t:?}");
                let d = by("MOV");
                let mut l = layout(&[t, t]);
                l.set_flag(zero);
                l.builder.emit(Opcode::MOV, 0, 1, 0).unwrap();
                l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
                let initial = vec![l.row(&[sentinel, v])];
                let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]);
                let after = e.record(d, 0, 0, p, 1, &format!("{label} {t:?} {v:#x}"));
                assert_eq!(after.regs[0], v, "MOV {t:?}");
            }
        }
        // PUSH then POP: depth moves by the declared amount and the value survives the round trip.
        for t in [ValueType::I32, ValueType::U32, ValueType::Bool] {
            let value = if t == ValueType::Bool { 1 } else { 0xdead_beef };
            let mut l = layout(&[t, t]);
            l.builder.stack_limit = 4;
            l.set_flag(zero);
            l.builder.emit(Opcode::PUSH, 0, 0, 0).unwrap();
            l.builder.emit(Opcode::POP, 1, 0, 0).unwrap();
            l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
            let initial = vec![l.row(&[value, 0])];
            let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1, 1]);
            assert_eq!(p.states.len(), 3);
            let label = format!("{label} {t:?}");
            let (push, pop) = (by("PUSH"), by("POP"));
            for v in violations(push, 0, 0, &p.states[0][0], &p.states[1][0]) {
                e.violations.push(format!("PUSH [{label}]: {v}"));
            }
            for v in violations(pop, 1, 0, &p.states[1][0], &p.states[2][0]) {
                e.violations.push(format!("POP [{label}]: {v}"));
            }
            assert_eq!(p.states[1][0].sp, 1);
            assert_eq!(p.states[2][0].sp, 0);
            assert_eq!(p.states[2][0].regs[1], value, "round trip {t:?}");
            e.exercised.extend(["PUSH".to_owned(), "POP".to_owned()]);
            e.cases += 2;
            e.requests.push(p.request);
            e.observations.push(p.observation);
        }
        // JUMP lands on its target and skips what lies between.
        let d = by("JUMP");
        let mut l = layout(&[]);
        l.set_flag(zero);
        let jump = l.builder.emit(Opcode::JUMP, 0, 0, 0).unwrap();
        l.builder.emit(Opcode::TRAP, 0, 0, 0).unwrap();
        let target = l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap() as u32 * 4;
        l.builder.instructions[jump].x = target;
        let initial = vec![l.row(&[])];
        let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1, 1]);
        assert_eq!(p.states.len(), 3, "the skipped TRAP never ran");
        assert_eq!(p.states[2][0].halted, 1);
        e.record(d, target, target, p, 1, &label);
        // BR_FALSE is taken exactly when its Bool register is false.
        let d = by("BR_FALSE");
        for condition in [0u32, 1] {
            let mut l = layout(&[ValueType::Bool]);
            l.set_flag(zero);
            let branch = l.builder.emit(Opcode::BR_FALSE, 0, 0, 0).unwrap();
            l.builder.emit(Opcode::NOP, 0, 0, 0).unwrap();
            let target = l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap() as u32 * 4;
            l.builder.instructions[branch].y = target;
            let initial = vec![l.row(&[condition])];
            let p = probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]);
            let pc = p.states[0][0].pc;
            let after = e.record(d, 0, target, p, 1, &format!("{label} cond={condition}"));
            assert_eq!(
                after.pc,
                if condition == 0 { target } else { pc + 4 },
                "BR_FALSE cond {condition}"
            );
        }
        // LANE_ID gives each lane its own index.
        let d = by("LANE_ID");
        let mut l = layout(&[ValueType::U32]);
        l.set_flag(zero);
        l.builder.emit(Opcode::LANE_ID, 0, 0, 0).unwrap();
        l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
        let initial = (0..4).map(|_| l.row(&[0xffff_ffff])).collect();
        let p = probe(l.builder, 4, GuestMemory::empty(), initial, &[1, 1]);
        for lane in 0..4 {
            assert_eq!(p.states[1][lane].regs[0], lane as u32);
            for v in violations(d, 0, 0, &p.states[0][lane], &p.states[1][lane]) {
                e.violations
                    .push(format!("LANE_ID [{label}] lane {lane}: {v}"));
            }
        }
        e.exercised.insert("LANE_ID".into());
        e.cases += 1;
        e.requests.push(p.request);
        e.observations.push(p.observation);
    }
}

const OFFSETS: [u32; 6] = [0, 1, 2, 3, 4, 0xffff_ffff];
const READ_ONLY: [u32; 4] = [11, 12, 13, 14];
const PARTITIONED: [u32; 4] = [21, 22, 23, 24];
const ATOMIC: [u32; 4] = [31, 32, 33, 34];

fn region(class: RegionClass, kind: ValueType) -> RegionDescriptor {
    let (stride, partitions, rights) = match class {
        RegionClass::ReadOnly => (0, 0, 1),
        RegionClass::LanePartitioned => (2, 2, 3),
        RegionClass::AtomicOnly => (0, 0, 4),
    };
    RegionDescriptor {
        class,
        kind,
        base: 0,
        length: 4,
        stride,
        partitions,
        rights,
    }
}

fn memory() -> GuestMemory {
    GuestMemory {
        read_only: READ_ONLY.to_vec(),
        lane_partitioned: PARTITIONED.to_vec(),
        atomic: ATOMIC.to_vec(),
    }
}

fn memory_ops(rows: &[Declared], e: &mut Evidence) {
    for d in rows
        .iter()
        .filter(|d| matches!(d.operation.as_str(), "load" | "store" | "atomic_add"))
    {
        let t = kind(&d.value_type);
        let class = |c: RegionClass| region(c, t);
        let legal: &[RegionClass] = match d.operation.as_str() {
            "load" => &[RegionClass::ReadOnly, RegionClass::LanePartitioned],
            "store" => &[RegionClass::LanePartitioned],
            _ => &[RegionClass::AtomicOnly],
        };
        // Verifier refusals: the region class the operation may not touch, and a region of the wrong value type.
        for (c, refusal) in [
            (
                RegionClass::ReadOnly,
                if d.operation == "store" {
                    Some("write_readonly")
                } else if d.operation == "load" {
                    None
                } else {
                    Some("write_nonatomic")
                },
            ),
            (
                RegionClass::LanePartitioned,
                if d.operation == "atomic_add" {
                    Some("write_nonatomic")
                } else {
                    None
                },
            ),
            (
                RegionClass::AtomicOnly,
                if d.operation == "atomic_add" {
                    None
                } else {
                    Some("write_nonatomic")
                },
            ),
        ] {
            let mut l = layout(&[t, ValueType::U32]);
            l.builder.regions.push(class(c));
            l.builder.emit(opcode(d), 0, 0, 1).unwrap();
            l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
            match (refusal, l.builder.finish()) {
                (Some(want), Err(error)) => assert_eq!(error.class, want, "{} on {c:?}", d.name),
                (None, Ok(_)) => {}
                (want, got) => panic!(
                    "{} on {c:?}: wanted {want:?} observed {:?}",
                    d.name,
                    got.err()
                ),
            }
        }
        let other = if t == ValueType::I32 {
            ValueType::U32
        } else {
            ValueType::I32
        };
        let mut l = layout(&[t, ValueType::U32]);
        let mut wrong = class(legal[0]);
        wrong.kind = other;
        l.builder.regions.push(wrong);
        l.builder.emit(opcode(d), 0, 0, 1).unwrap();
        l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
        assert_eq!(
            l.builder.finish().rejection().class,
            "operand_type",
            "{} region type",
            d.name
        );
        for &c in legal {
            for &o0 in &OFFSETS {
                for &o1 in &OFFSETS {
                    for zero in [true, false] {
                        let mut l = layout(&[t, ValueType::U32]);
                        l.builder.regions.push(class(c));
                        l.set_flag(zero);
                        l.builder.emit(opcode(d), 0, 0, 1).unwrap();
                        l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
                        let initial = vec![l.row(&[0x100, o0]), l.row(&[0x200, o1])];
                        let p = probe(l.builder, 2, memory(), initial, &[1, 1]);
                        let label =
                            format!("{c:?} offsets {o0:#x},{o1:#x} flag={}", u32::from(zero));
                        let (mut expect, mut faults) = (memory(), [0u32; 2]);
                        for (lane, (&o, data)) in [o0, o1].iter().zip([0x100u32, 0x200]).enumerate()
                        {
                            let limit = if c == RegionClass::LanePartitioned {
                                2
                            } else {
                                4
                            };
                            if o >= limit {
                                faults[lane] = FAULT_BOUNDS;
                                continue;
                            }
                            let cell = if c == RegionClass::LanePartitioned {
                                lane as u32 * 2 + o
                            } else {
                                o
                            } as usize;
                            match (d.operation.as_str(), c) {
                                ("load", _) => {}
                                ("store", _) => expect.lane_partitioned[cell] = data,
                                _ => expect.atomic[cell] = expect.atomic[cell].wrapping_add(data),
                            }
                        }
                        let after_memory = p.memory[1].clone();
                        let states = p.states.clone();
                        e.record(d, 0, 0, p, 1, &label);
                        assert_eq!(after_memory, expect, "{} {label}: guest memory", d.name);
                        for lane in 0..2usize {
                            let (before, after) = (&states[0][lane], &states[1][lane]);
                            assert_eq!(after.fault, faults[lane], "{} {label} lane {lane}", d.name);
                            if lane == 1 {
                                for v in violations(d, 0, 0, before, after) {
                                    e.violations
                                        .push(format!("{} [{label}] lane 1: {v}", d.name));
                                }
                                if after.fault != 0 {
                                    e.observed_faults
                                        .entry(d.name.clone())
                                        .or_default()
                                        .insert(after.fault);
                                }
                            }
                            if d.operation == "load" && faults[lane] == 0 {
                                let o = [o0, o1][lane];
                                let word = if c == RegionClass::LanePartitioned {
                                    PARTITIONED[lane * 2 + o as usize]
                                } else {
                                    READ_ONLY[o as usize]
                                };
                                assert_eq!(
                                    after.regs[0], word,
                                    "{} {label} lane {lane}: loaded word",
                                    d.name
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn every_executable_opcode_has_exactly_its_declared_effects_on_the_real_cpu_session() {
    let rows = declared();
    let mut e = Evidence::default();
    for d in rows.iter().filter(|d| {
        matches!(d.kinds.as_slice(), [a, b, _] if a == "write" && b == "read")
            && !matches!(d.operation.as_str(), "move")
    }) {
        arithmetic(d, &mut e);
    }
    control(&rows, &mut e);
    memory_ops(&rows, &mut e);
    assert!(
        e.violations.is_empty(),
        "declared effects disagree with behaviour:\n{}",
        e.violations.join("\n")
    );

    let wanted: BTreeSet<String> = executable(&rows).iter().map(|d| d.name.clone()).collect();
    assert_eq!(
        e.exercised, wanted,
        "every executable opcode must be exercised"
    );
    // Observed faults equal the declared ones. STACK is raised only by a guard the verifier makes unreachable for any
    // accepted program: the static dataflow refuses the same programs first (see the next test).
    for d in executable(&rows) {
        let observed = e.observed_faults.get(&d.name).cloned().unwrap_or_default();
        let statically_excluded: BTreeSet<u32> = if d.operation == "push" || d.operation == "pop" {
            [FAULT_STACK].into()
        } else {
            BTreeSet::new()
        };
        assert_eq!(
            &observed | &statically_excluded,
            d.faults,
            "{}: observed vs declared fault classes",
            d.name
        );
        assert!(observed.is_subset(&d.faults), "{}", d.name);
    }

    // Independent Python reference agrees on every probed program, including the guest memory it leaves behind.
    let reference = reference_batch(&e.requests);
    for (i, (got, want)) in e.observations.iter().zip(&reference).enumerate() {
        assert_eq!(got, want, "reference disagrees with CPU on case {i}");
    }
    println!(
        "OPCODE_TABLE_RECEIPT {}",
        json!({"executable_opcodes": wanted.len(), "cases": e.cases, "reference_cases_equal": reference.len(), "observed_faults": e.observed_faults.iter().map(|(k, v)| (k.clone(), v.iter().copied().collect::<Vec<_>>())).collect::<BTreeMap<_, _>>()})
    );
}

#[test]
fn stack_faults_are_excluded_statically_so_the_runtime_guards_are_defence_in_depth() {
    let mut b = ImageBuilder::default();
    let r = b.register(ValueType::U32).unwrap();
    b.stack_limit = 2;
    b.emit(Opcode::POP, r, 0, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    assert_eq!(b.finish().rejection().class, "stack_underflow");
    let mut b = ImageBuilder::default();
    let r = b.register(ValueType::U32).unwrap();
    b.stack_limit = 1;
    b.emit(Opcode::PUSH, r, 0, 0).unwrap();
    b.emit(Opcode::PUSH, r, 0, 0).unwrap();
    b.emit(Opcode::HALT, 0, 0, 0).unwrap();
    assert_eq!(b.finish().rejection().class, "stack_overflow");
}

// ---- 3. the checks are not vacuous --------------------------------------------------------------------------------------------

#[test]
fn the_effect_checker_rejects_a_wrong_declaration_for_every_effect_dimension() {
    let rows = declared();
    let by = |n: &str| rows.iter().find(|d| d.name == n).unwrap().clone();
    let run = |d: &Declared, a: u32, b: u32| {
        let mut l = layout(&[ValueType::U32; 3]);
        l.set_flag(false);
        l.builder.emit(opcode(d), 0, 1, 2).unwrap();
        l.builder.emit(Opcode::HALT, 0, 0, 0).unwrap();
        let initial = vec![l.row(&[9, a, b])];
        probe(l.builder, 1, GuestMemory::empty(), initial, &[1, 1]).states
    };
    let add = by("ADD_U32");
    let s = run(&add, 5, 0);
    let (before, after) = (&s[0][0], &s[1][0]);
    assert!(
        violations(&add, 0, 0, before, after).is_empty(),
        "the true declaration holds"
    );
    // Result is zero here, so a flag-preserving declaration is falsified; and so on for each dimension.
    let wrong: Vec<(&str, Declared)> = vec![
        (
            "register write",
            Declared {
                writes: false,
                ..add.clone()
            },
        ),
        (
            "stack push",
            Declared {
                pushes: 1,
                ..add.clone()
            },
        ),
        (
            "stack pop",
            Declared {
                pops: 1,
                ..add.clone()
            },
        ),
        (
            "control flow",
            Declared {
                flow: "halt".into(),
                ..add.clone()
            },
        ),
    ];
    for (what, d) in wrong {
        assert!(
            !violations(&d, 0, 0, before, after).is_empty(),
            "wrong {what} declaration went unnoticed"
        );
    }
    let s = run(&add, 0, 0);
    assert!(
        !violations(
            &Declared {
                set_zero: false,
                ..add.clone()
            },
            0,
            0,
            &s[0][0],
            &s[1][0]
        )
        .is_empty(),
        "wrong flag declaration unnoticed"
    );
    let div = by("DIV_U32");
    let s = run(&div, 1, 0);
    assert_eq!(s[1][0].fault, FAULT_DIV_ZERO);
    assert!(
        !violations(
            &Declared {
                faults: BTreeSet::new(),
                ..div.clone()
            },
            0,
            0,
            &s[0][0],
            &s[1][0]
        )
        .is_empty(),
        "undeclared fault unnoticed"
    );
    // The oracle itself is falsifiable: it disagrees with a deliberately wrong expectation.
    assert_ne!(oracle("SUB_U32", 1, 2).unwrap(), 1);
    assert_eq!(
        oracle("DIV_I32", 0x8000_0000, 0xffff_ffff),
        Err(FAULT_DIV_OVERFLOW)
    );
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("khan-vm-table-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("schema")).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn generator_refuses_inconsistent_declarations_and_reproduces_the_shipped_outputs_from_a_clean_copy()
 {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Apply edits with Python so key order (which fixes the generated constant order) is preserved.
    const EDIT: &str = "import json,sys\np=sys.argv[1]\nt=json.load(open(p))\nfor name,field,value in zip(*[iter(sys.argv[2:])]*3):\n    for r in t['instructions']:\n        if r['name']==name or (name.startswith('operation=') and r['operation']==name[10:]):\n            r[field]=json.loads(value)\njson.dump(t,open(p,'w'),indent=1)\n";
    let generate = |tag: &str, edits: &[(&str, &str, &str)], check: bool| {
        let scratch = Scratch::new(tag);
        for file in ["generate.py", "corpus.py", "wgsl_generate.py"] {
            fs::copy(root.join(file), scratch.0.join(file)).unwrap();
        }
        let schema = scratch.0.join("schema/instructions.json");
        fs::copy(root.join("schema/instructions.json"), &schema).unwrap();
        if !edits.is_empty() {
            let mut edit = Command::new("python3");
            edit.arg("-c").arg(EDIT).arg(&schema);
            for (name, field, value) in edits {
                edit.args([name, field, value]);
            }
            assert!(edit.status().unwrap().success());
        }
        let mut command = Command::new("python3");
        command
            .arg(scratch.0.join("generate.py"))
            .env("PYTHONDONTWRITEBYTECODE", "1");
        if check {
            command
                .arg("--check")
                .arg("--output")
                .arg(root.join("generated"));
        } else {
            command.arg("--output").arg(scratch.0.join("out"));
        }
        let output = command.output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    // A byte-identical copy regenerates the shipped bytes, so the copy harness is itself sound.
    let (ok, stderr) = generate("clean", &[], true);
    assert!(
        ok,
        "clean copy must match the shipped generated sources: {stderr}"
    );
    type Edit<'a> = (&'a str, &'a str, &'a str);
    type Case<'a> = (&'a str, Vec<Edit<'a>>, &'a str);
    let cases: Vec<Case> = vec![
        (
            "register_write",
            vec![("ADD_U32", "register_write", "[]")],
            "ADD_U32: declared register_write",
        ),
        (
            "flag_effect",
            vec![("ADD_I32", "flag_effect", "\"preserve\"")],
            "ADD_I32: declared flag_effect",
        ),
        (
            "fault_classes",
            vec![("DIV_U32", "fault_classes", "[]")],
            "DIV_U32: declared fault_classes",
        ),
        (
            "stack_effect",
            vec![("PUSH", "stack_effect", "{\"pop\":0,\"push\":0}")],
            "PUSH: declared stack_effect",
        ),
        (
            "flow",
            vec![("JUMP", "flow", "\"next\"")],
            "JUMP: declared flow",
        ),
        (
            "operand_types",
            vec![("LT_I32", "operand_types", "[\"I32\",\"I32\",\"I32\"]")],
            "LT_I32: declared operand_types",
        ),
        (
            "operand_kinds",
            vec![("ADD_U32", "operand_kinds", "[\"write\",\"read\",\"zero\"]")],
            "ADD_U32: declared operand_kinds",
        ),
        (
            "unknown_operation",
            vec![("ADD_U32", "operation", "\"mystery\"")],
            "operation without declared semantics: mystery",
        ),
        (
            "executable_not_implemented",
            vec![("NOP", "implemented", "false")],
            "NOP: executable operation must be implemented",
        ),
        (
            "unsupported_marked_gpu_legal",
            vec![
                ("CALL", "implemented", "true"),
                ("CALL", "gpu_legal", "true"),
            ],
            "CALL: implemented unsupported operation must be forbidden on GPU",
        ),
        (
            "cost_class",
            vec![("LOAD_U32", "cost_class", "\"scalar_1\"")],
            "LOAD_U32: cost class",
        ),
        (
            "duplicate_name",
            vec![("NOP", "name", "\"HALT\"")],
            "duplicate opcode name",
        ),
        (
            "trap_fault_undeclared",
            vec![("TRAP", "fault_classes", "[]")],
            "TRAP: declared fault_classes",
        ),
        (
            "bounds_fault_never_declared",
            vec![
                ("LOAD_I32", "fault_classes", "[]"),
                ("LOAD_U32", "fault_classes", "[]"),
                ("STORE_I32", "fault_classes", "[]"),
                ("STORE_U32", "fault_classes", "[]"),
                ("ATOMIC_ADD_U32", "fault_classes", "[]"),
            ],
            "declared fault_classes",
        ),
    ];
    for (tag, edits, expected) in cases {
        let (ok, stderr) = generate(tag, &edits, false);
        assert!(!ok, "generator accepted mutation {tag}");
        assert!(
            stderr.contains(expected),
            "mutation {tag}: expected {expected:?} in {stderr}"
        );
    }
}

#[test]
fn every_generated_artifact_is_drift_checked_and_a_missing_one_is_refused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let generate = |directory: &Path, check: bool| {
        let mut command = Command::new("python3");
        command
            .arg(root.join("generate.py"))
            .arg("--output")
            .arg(directory)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        if check {
            command.arg("--check");
        }
        let output = command.output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let scratch = Scratch::new("drift");
    let generated = scratch.0.join("generated");
    assert!(generate(&generated, false).0);
    assert!(generate(&generated, true).0);
    let mut names: Vec<String> = fs::read_dir(root.join("generated"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    // The generator emits exactly the committed artifacts, byte for byte.
    let mut emitted: Vec<String> = fs::read_dir(&generated)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    emitted.sort();
    assert_eq!(emitted, names);
    assert!(names.len() >= 10, "{names:?}");
    for name in &names {
        assert_eq!(
            fs::read(generated.join(name)).unwrap(),
            fs::read(root.join("generated").join(name)).unwrap(),
            "{name} differs from the generator output"
        );
        let original = fs::read(generated.join(name)).unwrap();
        let mut stale = original.clone();
        stale.push(b'\n');
        fs::write(generated.join(name), &stale).unwrap();
        let (ok, stderr) = generate(&generated, true);
        assert!(!ok, "a stale {name} was accepted");
        assert!(
            stderr.contains(&format!("generated source differs: {name}")),
            "{name}: {stderr}"
        );
        fs::remove_file(generated.join(name)).unwrap();
        let (ok, stderr) = generate(&generated, true);
        assert!(!ok, "a missing {name} was accepted");
        assert!(
            stderr.contains(&format!("generated source differs: {name}")),
            "{name}: {stderr}"
        );
        fs::write(generated.join(name), original).unwrap();
    }
    assert!(
        generate(&generated, true).0,
        "restored artifacts match again"
    );
}
