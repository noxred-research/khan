//! Pure, bounded execution of checked source; never a macro or host-code engine.
use crate::{
    CheckedProgram, Diagnostic, Span,
    eval::{self, RunLimits, Value},
    kir::InstructionKind,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct ConstantLimits {
    pub max_analysis_steps: usize,
    pub execution: RunLimits,
}
impl Default for ConstantLimits {
    fn default() -> Self {
        Self {
            max_analysis_steps: 1_000_000,
            execution: RunLimits {
                max_steps: 100_000,
                max_heap_bytes: 1_048_576,
                max_output_bytes: 0,
                ..RunLimits::default()
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConstantResult {
    pub values: Vec<Value>,
    pub steps: usize,
    pub analysis_steps: usize,
}

/// Inspect every block of every transitively called function before execution.
/// Unrelated functions may have effects; even an untaken reachable branch may not.
/// Only scalar arguments/results cross this boundary. Internal buffers and
/// Copy records use the checked ownership and bounded reference heap. Owning
/// aggregates and projections require a separate constant execution contract.
pub fn evaluate(
    checked: &CheckedProgram,
    function: &str,
    args: Vec<Value>,
    limits: &ConstantLimits,
) -> Result<ConstantResult, Diagnostic> {
    if checked.profile().is_cpu() || !checked.program().controls.is_empty() {
        return Err(Diagnostic::new(
            "CE002",
            "CPU source has no admitted constant evaluation contract",
            Span::default(),
        ));
    }
    if checked.profile().is_shared() {
        return Err(Diagnostic::new(
            "CE002",
            "source sharing has no admitted constant evaluation contract",
            Span::default(),
        ));
    }
    if checked.profile().is_text_views() {
        return Err(Diagnostic::new(
            "CE002",
            "lexical octet views have no admitted constant contract",
            Span::default(),
        ));
    }
    let mut analysis_steps = 0;
    let mut tick = |span, current: &str| {
        if analysis_steps >= limits.max_analysis_steps {
            return Err(Diagnostic::new(
                "CE900",
                format!(
                    "constant purity analysis budget exhausted in `{current}` (constant entry `{function}`); raise ConstantLimits::max_analysis_steps"
                ),
                span,
            ));
        }
        analysis_steps += 1;
        Ok(())
    };
    let mut functions = BTreeMap::new();
    for f in &checked.typed_ir.program().functions {
        tick(Span::default(), function)?;
        functions.insert(f.name.as_str(), f);
    }
    let entry = functions.get(function).ok_or_else(|| {
        Diagnostic::new(
            "CE001",
            format!("unknown constant function {function}"),
            Span::default(),
        )
    })?;
    if let Some(effects) = checked.effects() {
        tick(Span::default(), function)?;
        let interface = effects
            .functions
            .get(function)
            .ok_or_else(|| {
                Diagnostic::new(
                    "CE003",
                    "constant effect interface is missing",
                    Span::default(),
                )
            })?
            .interface;
        if [
            crate::effects::Effect::HostIo,
            crate::effects::Effect::DeviceLaunch,
            crate::effects::Effect::UnsafeContract,
        ]
        .into_iter()
        .any(|effect| interface.contains(effect))
        {
            return Err(Diagnostic::new(
                "CE003",
                "constant evaluation forbids declared host, device or unsafe effects",
                Span::default(),
            ));
        }
    }
    if entry
        .inputs
        .iter()
        .chain(&entry.outputs)
        .any(|ty| !ty.is_scalar())
        || args.iter().any(|value| !value.ty().is_scalar())
    {
        return Err(Diagnostic::new(
            "CE002",
            "constant interfaces accept scalar values only",
            Span::default(),
        ));
    }
    let mut pending = vec![entry.name.as_str()];
    let mut visited = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        tick(Span::default(), name)?;
        let f = functions[name];
        for block in &f.blocks {
            tick(Span::default(), name)?;
            match &block.terminator {
                crate::kir::Terminator::CpuInvoke { operation, .. } => {
                    return Err(Diagnostic::new(
                        "CE002",
                        "CPU invocation edges have no admitted constant evaluation contract",
                        operation.span,
                    ));
                }
                crate::kir::Terminator::CpuFailure { .. } => {
                    return Err(Diagnostic::new(
                        "CE002",
                        "CPU failure edges have no admitted constant evaluation contract",
                        Span::default(),
                    ));
                }
                crate::kir::Terminator::TagSwitch { .. }
                | crate::kir::Terminator::Jump(_)
                | crate::kir::Terminator::Branch { .. }
                | crate::kir::Terminator::Return(_)
                | crate::kir::Terminator::Trap { .. } => {}
            }
            for instruction in &block.instructions {
                tick(instruction.span, name)?;
                // Exhaustive allow-list: a new IR operation must select its
                // constant-evaluation policy rather than becoming pure by default.
                match &instruction.kind {
                    InstructionKind::Cpu(_) => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "CPU operations have no admitted constant evaluation contract",
                            instruction.span,
                        ));
                    }
                    InstructionKind::SharedNew { .. }
                    | InstructionKind::SharedRetain { .. }
                    | InstructionKind::SharedDowngrade { .. }
                    | InstructionKind::SharedUpgrade { .. }
                    | InstructionKind::SharedUnwrap { .. }
                    | InstructionKind::WeakEmpty { .. }
                    | InstructionKind::WeakRetain { .. }
                    | InstructionKind::SharedPayloadBorrow { .. }
                    | InstructionKind::VariantPayloadBorrow { .. }
                    | InstructionKind::SharedDrop { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "shared binding primitives have no admitted constant evaluation contract",
                            instruction.span,
                        ));
                    }
                    InstructionKind::VariantConstruct { .. }
                    | InstructionKind::VariantTest { .. }
                    | InstructionKind::VariantPayload { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "active variants have no admitted constant evaluation contract",
                            instruction.span,
                        ));
                    }
                    InstructionKind::ViewBorrow { .. }
                    | InstructionKind::ViewMove { .. }
                    | InstructionKind::ViewAdopt { .. }
                    | InstructionKind::ViewEnd { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "constant evaluation cannot retain loan controls",
                            instruction.span,
                        ));
                    }
                    InstructionKind::OctetProjectBegin { .. }
                    | InstructionKind::OctetProjectEnd { .. }
                    | InstructionKind::OctetLiteral { .. }
                    | InstructionKind::OctetOperation { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "text/bytes have no admitted scalar constant contract",
                            instruction.span,
                        ));
                    }
                    InstructionKind::OwnerFieldTake { .. }
                    | InstructionKind::OwnerFieldInit { .. }
                    | InstructionKind::OwnerFieldReplace { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "constant evaluation does not admit partial records",
                            instruction.span,
                        ));
                    }
                    InstructionKind::OwnerRecordConstruct { .. }
                    | InstructionKind::OwnerMove { .. }
                    | InstructionKind::OwnerDrop { .. }
                    | InstructionKind::OwnerRecordField { .. }
                    | InstructionKind::FieldProjectBegin { .. }
                    | InstructionKind::FieldProjectEnd { .. } => {
                        return Err(Diagnostic::new(
                            "CE002",
                            "constant evaluation does not yet admit owning aggregates or projections",
                            instruction.span,
                        ));
                    }
                    InstructionKind::ForeignCall { .. } => {
                        return Err(Diagnostic::new(
                            "CE004",
                            "constant evaluation forbids foreign C effects",
                            instruction.span,
                        ));
                    }
                    InstructionKind::Print { .. } => {
                        return Err(Diagnostic::new(
                            "CE003",
                            format!("constant evaluation forbids output in {name}"),
                            instruction.span,
                        ));
                    }
                    InstructionKind::Call { callee, .. } => pending.push(callee.as_str()),
                    InstructionKind::Constant { .. }
                    | InstructionKind::Binary { .. }
                    | InstructionKind::Unary { .. }
                    | InstructionKind::Cast { .. }
                    | InstructionKind::BufferNew { .. }
                    | InstructionKind::BufferMove { .. }
                    | InstructionKind::BufferLen { .. }
                    | InstructionKind::BufferGet { .. }
                    | InstructionKind::BufferSet { .. }
                    | InstructionKind::BufferDrop { .. }
                    | InstructionKind::RecordConstruct { .. }
                    | InstructionKind::RecordField { .. } => {}
                }
            }
        }
    }
    let mut execution = limits.execution.clone();
    execution.max_output_bytes = 0;
    let result = eval::execute(checked, function, args, &execution)
        .map_err(|error| name_execution_budget(function, error))?;
    Ok(ConstantResult {
        values: result.values,
        steps: result.steps,
        analysis_steps,
    })
}

/// Runtime budget exits keep their code and span; the message additionally names
/// the constant entry and the `RunLimits` field a larger budget must raise.
fn name_execution_budget(function: &str, mut error: Diagnostic) -> Diagnostic {
    let fields = match error.code {
        "R100" => "max_steps",
        "R101" => "max_call_depth or max_control_frames",
        "R103" => "max_stack_values",
        "R105" => "max_heap_bytes",
        _ => return error,
    };
    error.message = format!(
        "{}; constant evaluation of `{function}` needs a larger ConstantLimits::execution {fields}",
        error.message
    );
    error
}
