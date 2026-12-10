//! Adapters accept existing immutable compiler certificates, never parse KIR.
use crate::*;
use khan::{
    ast::{InterfaceSort, Literal, Type},
    kir,
};
use std::collections::BTreeMap;

fn unsupported() -> VerifyError {
    VerifyError {
        class: "unsupported_source",
        message: "source operation/type is outside common32 profile",
    }
}
fn scalar(t: InterfaceSort) -> Result<ValueType, VerifyError> {
    match t.data().ok_or_else(unsupported)? {
        Type::I32 => Ok(ValueType::I32),
        Type::Bool => Ok(ValueType::Bool),
        _ => Err(unsupported()),
    }
}

pub fn from_kir(proof: &kir::VerifiedProgram, name: &str) -> Result<ProducedImage, VerifyError> {
    // The qualified source CLI/checker path is Legacy. A scalar or empty
    // function does not erase its enclosing reference-only profile authority.
    // Do not retag the compiler certificate to acquire common32 admission.
    if proof.program().profile != khan::check::LanguageProfile::Legacy
        || !proof.program().controls.is_empty()
    {
        return Err(unsupported());
    }
    for function in &proof.program().functions {
        if function
            .inputs
            .iter()
            .chain(&function.outputs)
            .any(|sort| sort.data().is_none())
        {
            return Err(unsupported());
        }
        for block in &function.blocks {
            if matches!(
                &block.terminator,
                kir::Terminator::CpuInvoke { .. } | kir::Terminator::CpuFailure { .. }
            ) {
                return Err(unsupported());
            }
            if block
                .parameters
                .iter()
                .any(|value| value.ty.data().is_none())
                || block
                    .terminator
                    .operands()
                    .iter()
                    .any(|value| value.ty.data().is_none())
            {
                return Err(unsupported());
            }
            for instruction in &block.instructions {
                if matches!(&instruction.kind, kir::InstructionKind::Cpu(_))
                    || instruction
                        .kind
                        .outputs()
                        .into_iter()
                        .chain(instruction.kind.operands())
                        .any(|value| value.ty.data().is_none())
                {
                    return Err(unsupported());
                }
            }
        }
    }
    let f = proof
        .program()
        .functions
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(unsupported)?;
    if f.outputs.len() > 1 || f.blocks.len() > MAX_INSTRUCTIONS as usize {
        return Err(unsupported());
    }
    let mut b = ImageBuilder::default();
    let mut registers = BTreeMap::new();
    for block in &f.blocks {
        for value in block
            .parameters
            .iter()
            .copied()
            .chain(block.instructions.iter().flat_map(|i| i.kind.outputs()))
        {
            let r = b.register(scalar(value.ty)?)?;
            if registers.insert(value.id, r).is_some() {
                return Err(unsupported());
            }
        }
    }
    let reg = |v: kir::Value| registers.get(&v.id).copied().ok_or_else(unsupported);
    if let Some(t) = f.outputs.first() {
        b.output = Some(b.register(scalar(*t)?)?);
    }
    // Every edge uses a typed push/pop staging sequence so phi copies are simultaneous,
    // even for swaps and loop-carried aliases. No CALL/RET or hidden scratch register.
    let mut targets = BTreeMap::new();
    let mut patches = Vec::new();
    for block in &f.blocks {
        targets.insert(block.id, b.instructions.len() as u32 * INSTRUCTION_WORDS);
        for i in &block.instructions {
            match &i.kind {
                kir::InstructionKind::SharedUpgrade { .. }
                | kir::InstructionKind::SharedUnwrap { .. } => return Err(unsupported()),
                kir::InstructionKind::Constant { output, value } => {
                    let bits = match value {
                        Literal::I32(v) => *v as u32,
                        Literal::Bool(v) => u32::from(*v),
                        _ => return Err(unsupported()),
                    };
                    b.constant(reg(*output)?, scalar(output.ty)?, bits)?;
                }
                kir::InstructionKind::Binary {
                    output,
                    op,
                    left,
                    right,
                } => {
                    emit_binary(
                        &mut b,
                        *op,
                        scalar(left.ty)?,
                        reg(*output)?,
                        reg(*left)?,
                        reg(*right)?,
                    )?;
                }
                kir::InstructionKind::Unary { output, op, input } => {
                    let op = match (op, scalar(input.ty)?) {
                        (kir::UnaryOp::Neg, ValueType::I32) => Opcode::NEG_I32,
                        (kir::UnaryOp::Not, ValueType::Bool) => Opcode::NOT_Bool,
                        _ => return Err(unsupported()),
                    };
                    b.emit(op, reg(*output)?, reg(*input)?, 0)?;
                }
                kir::InstructionKind::Cast { output, input } if output.ty == input.ty => {
                    b.emit(Opcode::MOV, reg(*output)?, reg(*input)?, 0)?;
                }
                _ => return Err(unsupported()),
            }
        }
        let mut edge = |b: &mut ImageBuilder, e: &kir::Edge| -> Result<(), VerifyError> {
            let destination = f
                .blocks
                .iter()
                .find(|v| v.id == e.target)
                .ok_or_else(unsupported)?;
            if e.arguments.len() != destination.parameters.len() {
                return Err(unsupported());
            }
            b.stack_limit = b.stack_limit.max(e.arguments.len() as u32);
            for argument in &e.arguments {
                b.emit(Opcode::PUSH, reg(*argument)?, 0, 0)?;
            }
            for p in destination.parameters.iter().rev() {
                b.emit(Opcode::POP, reg(*p)?, 0, 0)?;
            }
            let at = b.emit(Opcode::JUMP, 0, 0, 0)?;
            patches.push((at, e.target));
            Ok(())
        };
        match &block.terminator {
            kir::Terminator::CpuInvoke { .. } | kir::Terminator::CpuFailure { .. } => {
                return Err(unsupported());
            }
            kir::Terminator::Jump(e) => edge(&mut b, e)?,
            kir::Terminator::Branch {
                condition,
                then_edge,
                else_edge,
            } => {
                let at = b.emit(Opcode::BR_FALSE, reg(*condition)?, 0, 0)?;
                edge(&mut b, then_edge)?;
                b.instructions[at].y = b.instructions.len() as u32 * INSTRUCTION_WORDS;
                edge(&mut b, else_edge)?;
            }
            kir::Terminator::Return(values) => {
                if values.len() != f.outputs.len() {
                    return Err(unsupported());
                }
                if let Some(value) = values.first() {
                    b.emit(Opcode::MOV, b.output.unwrap(), reg(*value)?, 0)?;
                }
                b.emit(Opcode::HALT, 0, 0, 0)?;
            }
            kir::Terminator::Trap { .. } => {
                b.emit(Opcode::TRAP, 0, 0, 0)?;
            }
            _ => return Err(unsupported()),
        }
    }
    b.entry = *targets.get(&f.entry).ok_or_else(unsupported)?;
    for (at, block) in patches {
        b.instructions[at].x = *targets.get(&block).ok_or_else(unsupported)?;
    }
    let entry = f
        .blocks
        .iter()
        .find(|block| block.id == f.entry)
        .ok_or_else(unsupported)?;
    if entry.parameters.len() != f.inputs.len() {
        return Err(unsupported());
    }
    let inputs = entry
        .parameters
        .iter()
        .map(|v| reg(*v))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(b.finish()?.with_source_inputs(inputs))
}

fn emit_binary(
    b: &mut ImageBuilder,
    op: kir::BinaryOp,
    ty: ValueType,
    out: u32,
    mut left: u32,
    mut right: u32,
) -> Result<(), VerifyError> {
    use kir::BinaryOp::*;
    let invert = matches!(op, Ne | Le | Ge);
    if matches!(op, Gt | Le) {
        std::mem::swap(&mut left, &mut right);
    }
    let opcode = match (op, ty) {
        (Add, ValueType::I32) => Opcode::ADD_I32,
        (Sub, ValueType::I32) => Opcode::SUB_I32,
        (Mul, ValueType::I32) => Opcode::MUL_I32,
        (Div, ValueType::I32) => Opcode::DIV_I32,
        (Rem, ValueType::I32) => Opcode::REM_I32,
        (Shl, ValueType::I32) => Opcode::SHL_I32,
        (Shr, ValueType::I32) => Opcode::SHR_I32,
        (BitAnd, ValueType::I32) => Opcode::BIT_AND_I32,
        (BitOr, ValueType::I32) => Opcode::BIT_OR_I32,
        (BitXor, ValueType::I32) => Opcode::BIT_XOR_I32,
        (Eq | Ne, ValueType::I32) => Opcode::EQ_I32,
        (Lt | Le | Gt | Ge, ValueType::I32) => Opcode::LT_I32,
        (Eq | Ne, ValueType::Bool) => Opcode::EQ_Bool,
        (And, ValueType::Bool) => Opcode::AND_Bool,
        (Or, ValueType::Bool) => Opcode::OR_Bool,
        (Add, ValueType::U32) => Opcode::ADD_U32,
        (Sub, ValueType::U32) => Opcode::SUB_U32,
        (Mul, ValueType::U32) => Opcode::MUL_U32,
        (Eq | Ne, ValueType::U32) => Opcode::EQ_U32,
        (Lt | Le | Gt | Ge, ValueType::U32) => Opcode::LT_U32,
        _ => return Err(unsupported()),
    };
    b.emit(opcode, out, left, right)?;
    if invert {
        b.emit(Opcode::NOT_Bool, out, out, 0)?;
    }
    Ok(())
}

pub struct KernelImage {
    image: ProducedImage,
    scalar_inputs: Vec<(usize, u32)>,
    /// Binding index, immutable memory role and base. Bindings use separate
    /// physical allocations for each role; writable lanes own exactly one cell.
    bindings: Vec<(usize, RegionClass, u32)>,
    scalar_parameters: Vec<(usize, khan::gpu::GpuType)>,
    lanes: u32,
}
impl KernelImage {
    pub fn image(&self) -> &ProducedImage {
        &self.image
    }
    pub fn scalar_inputs(&self) -> &[(usize, u32)] {
        &self.scalar_inputs
    }
    pub fn bindings(&self) -> &[(usize, RegionClass, u32)] {
        &self.bindings
    }

    /// One checked scalar row is replicated across every lane, preserving the
    /// existing CheckedKernel uniformity proof for scalar parameter inputs.
    pub fn initial_registers(
        &self,
        parameters: &[khan::gpu::Scalar],
    ) -> Result<Vec<Vec<u32>>, VerifyError> {
        if parameters.len() != self.scalar_parameters.len() {
            return Err(unsupported());
        }
        let proof = verify(self.image.bytes(), self.image.trusted_digest())?;
        let mut row = vec![0u32; proof.register_types().len()];
        for ((index, kind), value) in self.scalar_parameters.iter().zip(parameters) {
            if value.ty() != *kind {
                return Err(unsupported());
            }
            let bits = match value {
                khan::gpu::Scalar::I32(v) => *v as u32,
                khan::gpu::Scalar::U32(v) => *v,
                khan::gpu::Scalar::Bool(v) => u32::from(*v),
                _ => return Err(unsupported()),
            };
            for (parameter, register) in &self.scalar_inputs {
                if parameter == index {
                    row[*register as usize] = bits;
                }
            }
        }
        Ok(vec![row; self.lanes as usize])
    }
}

pub fn from_kernel(
    proof: &khan::gpu::CheckedKernel,
    lanes: u32,
) -> Result<KernelImage, VerifyError> {
    use khan::gpu::{self, OperationKind as O, ParameterKind as P};
    if lanes == 0 || lanes > MAX_LANES || proof.ir().operations.len() > MAX_INSTRUCTIONS as usize {
        return Err(unsupported());
    }
    let kind = |t: gpu::GpuType| match t {
        gpu::GpuType::I32 => Ok(ValueType::I32),
        gpu::GpuType::U32 => Ok(ValueType::U32),
        gpu::GpuType::Bool => Ok(ValueType::Bool),
        _ => Err(unsupported()),
    };
    let mut b = ImageBuilder::default();
    let mut regions = BTreeMap::new();
    let mut bindings = Vec::new();
    let mut lengths = [0u32; 2];
    for (index, p) in proof.ir().parameters.iter().enumerate() {
        match p.kind {
            P::Scalar(t) => {
                kind(t)?;
            }
            P::Storage { element, access } => {
                let t = kind(element)?;
                if t == ValueType::Bool {
                    return Err(unsupported());
                }
                let role = if access == gpu::Access::Read { 0 } else { 1 };
                let base = lengths[role];
                lengths[role] = base.checked_add(lanes).ok_or_else(unsupported)?;
                if lengths[role] > MAX_GUEST_WORDS {
                    return Err(unsupported());
                }
                let class = if role == 0 {
                    RegionClass::ReadOnly
                } else {
                    RegionClass::LanePartitioned
                };
                regions.insert(index, b.regions.len() as u32);
                bindings.push((index, class, base));
                b.regions.push(RegionDescriptor {
                    class,
                    kind: t,
                    base,
                    length: lanes,
                    stride: if role == 0 { 0 } else { 1 },
                    partitions: if role == 0 { 0 } else { lanes },
                    rights: if role == 0 { 1 } else { 3 },
                });
            }
        }
    }
    let mut values = BTreeMap::new();
    let mut scalar_inputs = Vec::new();
    let offset = b.register(ValueType::U32)?;
    b.constant(offset, ValueType::U32, 0)?;
    for (index, op) in proof.ir().operations.iter().enumerate() {
        let ty = proof.value_types().get(index).copied().flatten();
        if let Some(t) = ty {
            values.insert(index, b.register(kind(t)?)?);
        }
        let reg = |i: usize| values.get(&i).copied().ok_or_else(unsupported);
        let output = || reg(index);
        match &op.kind {
            O::Constant(v) => {
                if proof.uniformity()[index] != Some(gpu::Uniformity::Uniform) {
                    return Err(unsupported());
                }
                let bits = match v {
                    gpu::Scalar::I32(v) => *v as u32,
                    gpu::Scalar::U32(v) => *v,
                    gpu::Scalar::Bool(v) => u32::from(*v),
                    _ => return Err(unsupported()),
                };
                b.constant(output()?, kind(v.ty())?, bits)?;
            }
            O::Parameter(p) => {
                if proof.uniformity()[index] != Some(gpu::Uniformity::Uniform) {
                    return Err(unsupported());
                }
                scalar_inputs.push((*p, output()?));
            }
            O::Index => {
                if proof.uniformity()[index] != Some(gpu::Uniformity::InvocationVarying) {
                    return Err(unsupported());
                }
                b.emit(Opcode::LANE_ID, output()?, 0, 0)?;
            }
            O::Load {
                binding,
                index: idx,
            }
            | O::Store {
                binding,
                index: idx,
                ..
            } => {
                if !matches!(
                    proof.ir().operations.get(*idx).map(|i| &i.kind),
                    Some(O::Index)
                ) {
                    return Err(unsupported());
                }
                let region = *regions.get(binding).ok_or_else(unsupported)?;
                let r = &b.regions[region as usize];
                let address = if r.class == RegionClass::ReadOnly {
                    reg(*idx)?
                } else {
                    offset
                };
                let t = r.kind;
                let opcode = match (&op.kind, t) {
                    (O::Load { .. }, ValueType::I32) => Opcode::LOAD_I32,
                    (O::Load { .. }, ValueType::U32) => Opcode::LOAD_U32,
                    (O::Store { .. }, ValueType::I32) => Opcode::STORE_I32,
                    (O::Store { .. }, ValueType::U32) => Opcode::STORE_U32,
                    _ => return Err(unsupported()),
                };
                let value = match op.kind {
                    O::Store { value, .. } => reg(value)?,
                    _ => output()?,
                };
                b.emit(opcode, value, region, address)?;
            }
            O::Binary { op, left, right } => {
                use gpu::BinaryOp as G;
                let op = match op {
                    G::WrapAdd => kir::BinaryOp::Add,
                    G::WrapSub => kir::BinaryOp::Sub,
                    G::WrapMul => kir::BinaryOp::Mul,
                    G::Eq => kir::BinaryOp::Eq,
                    G::Ne => kir::BinaryOp::Ne,
                    G::Lt => kir::BinaryOp::Lt,
                    G::Le => kir::BinaryOp::Le,
                    G::Gt => kir::BinaryOp::Gt,
                    G::Ge => kir::BinaryOp::Ge,
                    G::And => kir::BinaryOp::And,
                    G::Or => kir::BinaryOp::Or,
                    _ => return Err(unsupported()),
                };
                emit_binary(
                    &mut b,
                    op,
                    kind(proof.value_types()[*left].ok_or_else(unsupported)?)?,
                    output()?,
                    reg(*left)?,
                    reg(*right)?,
                )?;
            }
            O::Select {
                otherwise,
                selected,
                condition,
            } => {
                let branch = b.emit(Opcode::BR_FALSE, reg(*condition)?, 0, 0)?;
                b.emit(Opcode::MOV, output()?, reg(*selected)?, 0)?;
                let jump = b.emit(Opcode::JUMP, 0, 0, 0)?;
                b.instructions[branch].y = b.instructions.len() as u32 * 4;
                b.emit(Opcode::MOV, output()?, reg(*otherwise)?, 0)?;
                b.instructions[jump].x = b.instructions.len() as u32 * 4;
            }
            // The common32 source adapter lowers only read-only and lane-partitioned bindings; the proposed
            // atomic add has no atomic-region binding here and is refused like any other unsupported operation.
            O::AtomicAdd { .. } | O::Unsupported(_) => return Err(unsupported()),
        }
    }
    b.emit(Opcode::HALT, 0, 0, 0)?;
    Ok(KernelImage {
        image: b.finish()?,
        scalar_inputs,
        bindings,
        scalar_parameters: proof
            .ir()
            .parameters
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p.kind {
                P::Scalar(t) => Some((i, t)),
                _ => None,
            })
            .collect(),
        lanes,
    })
}
