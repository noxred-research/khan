//! KIR-Core -> func/arith/cf/math MLIR and a fail-closed local tool driver.
use crate::ast::{InterfaceSort, Literal, Type};
use crate::kir::{BinaryOp, Edge, InstructionKind, Terminator, UnaryOp, VerifiedProgram};
use crate::native::data_sort;
use crate::source::{Diagnostic, Span};
use crate::tool_process::{ToolChild, file_limit_exhausted};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
fn ty(t: InterfaceSort) -> Result<&'static str, Diagnostic> {
    Ok(match data_sort(t)? {
        Type::I64 => "i64",
        Type::I32 => "i32",
        Type::Bool => "i1",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::BufferI64 => "i64",
        Type::Defined(_) => {
            return Err(fail(
                "B008",
                "nominal descriptors are unsupported by scalar MLIR rendering",
            ));
        }
    })
}
fn symbol(name: &str) -> String {
    format!(
        "khan_{}",
        name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
    )
}
fn results(types: &[InterfaceSort]) -> Result<String, Diagnostic> {
    Ok(match types {
        [t] => ty(*t)?.into(),
        _ => format!(
            "({})",
            types
                .iter()
                .map(|t| ty(*t))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        ),
    })
}
fn edge(e: &Edge) -> Result<String, Diagnostic> {
    Ok(if e.arguments.is_empty() {
        format!("^b{}", e.target.0)
    } else {
        format!(
            "^b{}({} : {})",
            e.target.0,
            e.arguments
                .iter()
                .map(|v| format!("%v{}", v.id.0))
                .collect::<Vec<_>>()
                .join(", "),
            e.arguments
                .iter()
                .map(|v| ty(v.ty))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        )
    })
}
fn literal(v: Literal) -> String {
    match v {
        Literal::I64(n) => n.to_string(),
        Literal::I32(n) => n.to_string(),
        Literal::Bool(n) => n.to_string(),
        Literal::F32(n) => format!("0x{:08X}", n.to_bits()),
        Literal::F64(n) => format!("0x{:016X}", n.to_bits()),
    }
}
fn fail(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}

pub fn emit(program: &VerifiedProgram) -> Result<String, Diagnostic> {
    emit_with_entry(program, None)
}
pub fn emit_with_entry(
    program: &VerifiedProgram,
    entry: Option<&str>,
) -> Result<String, Diagnostic> {
    crate::native::reject_cpu_verified(program)?;
    if program.program().profile.is_shared() {
        return emit_shared_with_driver(program, entry, &Driver::local());
    }
    if program.program().profile.is_returned_loans() {
        return emit_returned_with_driver(program, entry, &Driver::local());
    }
    if program.program().profile.is_text_bytes() {
        return Err(Diagnostic::new(
            "TX900",
            "text-bytes profile requires a new MLIR storage contract",
            Span::default(),
        ));
    }

    if program.program().profile.is_data()
        || program
            .program()
            .types
            .types
            .iter()
            .any(|ty| !matches!(ty, crate::type_context::TypeDefinition::Primitive(_)))
    {
        return Err(fail(
            "B008",
            "MLIR emission does not yet admit nominal data descriptors",
        ));
    }
    crate::kir::reject_foreign_calls(program, None, "MLIR emission")?;
    let mut out = String::from(
        "// Khan verified scalar/resource KIR-Core. Target validation requires actual MLIR tools.\nmodule {\n  func.func private @khan_fail(i32)\n  func.func private @khan_print_i64(i64, i8)\n  func.func private @khan_print_i32(i32, i8)\n  func.func private @khan_print_bool(i8, i8)\n  func.func private @khan_print_f32(f32, i8)\n  func.func private @khan_print_f64(f64, i8)\n",
    );
    out += "  func.func private @khan_buffer_new(i64) -> i64\n  func.func private @khan_buffer_move(i64) -> i64\n  func.func private @khan_buffer_len(i64) -> i64\n  func.func private @khan_buffer_get(i64, i64) -> i64\n  func.func private @khan_buffer_set(i64, i64, i64)\n  func.func private @khan_buffer_drop(i64, i8)\n";
    let mut needed = BTreeSet::new();
    for f in &program.program().functions {
        let args = f
            .inputs
            .iter()
            .enumerate()
            .map(|(i, t)| Ok(format!("%arg{i}: {}", ty(*t)?)))
            .collect::<Result<Vec<_>, Diagnostic>>()?
            .join(", ");
        out += &format!(
            "  func.func @{}({args}) -> {} {{\n",
            symbol(&f.name),
            results(&f.outputs)?
        );
        let entry = &f.blocks[f.entry.0];
        let e = if entry.parameters.is_empty() {
            format!("^b{}", f.entry.0)
        } else {
            format!(
                "^b{}({} : {})",
                f.entry.0,
                (0..f.inputs.len())
                    .map(|i| format!("%arg{i}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                f.inputs
                    .iter()
                    .map(|t| ty(*t))
                    .collect::<Result<Vec<_>, _>>()?
                    .join(", ")
            )
        };
        out += &format!("    cf.br {e}\n");
        let mut tmp = 0usize;
        for block in &f.blocks {
            let params = block
                .parameters
                .iter()
                .map(|v| Ok(format!("%v{}: {}", v.id.0, ty(v.ty)?)))
                .collect::<Result<Vec<_>, Diagnostic>>()?
                .join(", ");
            out += &format!(
                "  ^b{}{}:\n",
                block.id.0,
                if params.is_empty() {
                    String::new()
                } else {
                    format!("({params})")
                }
            );
            for i in &block.instructions {
                let expression = match &i.kind {
                    InstructionKind::Cpu(_) => {
                        return Err(fail(
                            "B008",
                            "CPU operations are unsupported by the MLIR backend",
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
                        return Err(fail(
                            "B008",
                            "shared binding primitives have no admitted MLIR storage contract",
                        ));
                    }
                    InstructionKind::ViewBorrow { .. }
                    | InstructionKind::ViewMove { .. }
                    | InstructionKind::ViewEnd { .. }
                    | InstructionKind::ViewAdopt { .. } => {
                        return Err(fail(
                            "RL028",
                            "retained controls require returned-loans-mlir-v2",
                        ));
                    }
                    InstructionKind::VariantConstruct { .. }
                    | InstructionKind::VariantTest { .. }
                    | InstructionKind::VariantPayload { .. } => {
                        return Err(fail(
                            "B008",
                            "active variants have no admitted MLIR storage contract",
                        ));
                    }
                    InstructionKind::OctetProjectBegin { .. }
                    | InstructionKind::OctetProjectEnd { .. }
                    | InstructionKind::OctetLiteral { .. }
                    | InstructionKind::OctetOperation { .. } => {
                        return Err(Diagnostic::new(
                            "TX900",
                            "text/bytes require a separately versioned MLIR storage contract",
                            i.span,
                        ));
                    }
                    InstructionKind::OwnerFieldTake { .. }
                    | InstructionKind::OwnerFieldInit { .. }
                    | InstructionKind::OwnerFieldReplace { .. } => {
                        return Err(fail(
                            "B008",
                            "partial record operations have no admitted MLIR contract",
                        ));
                    }
                    InstructionKind::OwnerRecordConstruct { .. }
                    | InstructionKind::OwnerMove { .. }
                    | InstructionKind::OwnerDrop { .. }
                    | InstructionKind::OwnerRecordField { .. }
                    | InstructionKind::FieldProjectBegin { .. }
                    | InstructionKind::FieldProjectEnd { .. } => {
                        return Err(fail(
                            "B008",
                            "MLIR emission does not yet support owning aggregates or projections",
                        ));
                    }
                    InstructionKind::RecordConstruct { .. }
                    | InstructionKind::RecordField { .. } => {
                        return Err(fail(
                            "B008",
                            "MLIR emission does not yet support nominal record operations",
                        ));
                    }
                    InstructionKind::ForeignCall { .. } => {
                        unreachable!("foreign effects rejected before MLIR emission")
                    }
                    InstructionKind::BufferNew { output, length } => format!(
                        "%v{} = func.call @khan_buffer_new(%v{}) : (i64) -> i64",
                        output.id.0, length.id.0
                    ),
                    InstructionKind::BufferMove { output, input } => format!(
                        "%v{} = func.call @khan_buffer_move(%v{}) : (i64) -> i64",
                        output.id.0, input.id.0
                    ),
                    InstructionKind::BufferLen { output, buffer } => format!(
                        "%v{} = func.call @khan_buffer_len(%v{}) : (i64) -> i64",
                        output.id.0, buffer.id.0
                    ),
                    InstructionKind::BufferGet {
                        output,
                        buffer,
                        index,
                    } => format!(
                        "%v{} = func.call @khan_buffer_get(%v{}, %v{}) : (i64, i64) -> i64",
                        output.id.0, buffer.id.0, index.id.0
                    ),
                    InstructionKind::BufferSet {
                        buffer,
                        index,
                        value,
                    } => format!(
                        "func.call @khan_buffer_set(%v{}, %v{}, %v{}) : (i64, i64, i64) -> ()",
                        buffer.id.0, index.id.0, value.id.0
                    ),
                    InstructionKind::BufferDrop {
                        buffer,
                        conditional,
                    } => {
                        let flag = format!("%m{tmp}");
                        tmp += 1;
                        out += &format!(
                            "    {flag} = arith.constant {} : i8\n",
                            u8::from(*conditional)
                        );
                        format!(
                            "func.call @khan_buffer_drop(%v{}, {flag}) : (i64, i8) -> ()",
                            buffer.id.0
                        )
                    }
                    InstructionKind::Constant { output, value } => {
                        // MLIR's i1 constant syntax is `arith.constant true`; a
                        // trailing `: i1` is rejected by the real parser.
                        if matches!(value, Literal::Bool(_)) {
                            format!("%v{} = arith.constant {}", output.id.0, literal(*value))
                        } else {
                            format!(
                                "%v{} = arith.constant {} : {}",
                                output.id.0,
                                literal(*value),
                                ty(output.ty)?
                            )
                        }
                    }
                    InstructionKind::Binary {
                        output,
                        op,
                        left,
                        right,
                    } => {
                        let t = ty(left.ty)?;
                        if matches!(
                            op,
                            BinaryOp::Div | BinaryOp::Rem | BinaryOp::Shl | BinaryOp::Shr
                        ) && data_sort(left.ty)?.is_integer()
                        {
                            let kind = match op {
                                BinaryOp::Div => "div",
                                BinaryOp::Rem => "rem",
                                BinaryOp::Shl => "shl",
                                _ => "shr",
                            };
                            let name = format!("khan_checked_{kind}_{t}");
                            needed.insert(name.clone());
                            format!(
                                "%v{} = func.call @{name}(%v{}, %v{}) : ({t}, {t}) -> {t}",
                                output.id.0, left.id.0, right.id.0
                            )
                        } else if matches!(
                            op,
                            BinaryOp::Eq
                                | BinaryOp::Ne
                                | BinaryOp::Lt
                                | BinaryOp::Le
                                | BinaryOp::Gt
                                | BinaryOp::Ge
                        ) {
                            let data_type = data_sort(left.ty)?;
                            let integer = data_type.is_integer() || data_type == Type::Bool;
                            let pred = if integer {
                                match op {
                                    BinaryOp::Eq => "eq",
                                    BinaryOp::Ne => "ne",
                                    BinaryOp::Lt => "slt",
                                    BinaryOp::Le => "sle",
                                    BinaryOp::Gt => "sgt",
                                    _ => "sge",
                                }
                            } else {
                                match op {
                                    BinaryOp::Eq => "oeq",
                                    BinaryOp::Ne => "une",
                                    BinaryOp::Lt => "olt",
                                    BinaryOp::Le => "ole",
                                    BinaryOp::Gt => "ogt",
                                    _ => "oge",
                                }
                            };
                            format!(
                                "%v{} = arith.{} {pred}, %v{}, %v{} : {t}",
                                output.id.0,
                                if integer { "cmpi" } else { "cmpf" },
                                left.id.0,
                                right.id.0
                            )
                        } else {
                            let data_type = data_sort(left.ty)?;
                            let integer = data_type.is_integer() || data_type == Type::Bool;
                            let opcode = match op {
                                BinaryOp::Add if integer => "addi",
                                BinaryOp::Sub if integer => "subi",
                                BinaryOp::Mul if integer => "muli",
                                BinaryOp::Add => "addf",
                                BinaryOp::Sub => "subf",
                                BinaryOp::Mul => "mulf",
                                BinaryOp::Div => "divf",
                                BinaryOp::And | BinaryOp::BitAnd => "andi",
                                BinaryOp::Or | BinaryOp::BitOr => "ori",
                                BinaryOp::BitXor => "xori",
                                _ => return Err(fail("B200", "unsupported MLIR operation")),
                            };
                            format!(
                                "%v{} = arith.{opcode} %v{}, %v{} : {t}",
                                output.id.0, left.id.0, right.id.0
                            )
                        }
                    }
                    InstructionKind::Unary { output, op, input } => match op {
                        UnaryOp::Neg if !data_sort(input.ty)?.is_integer() => format!(
                            "%v{} = arith.negf %v{} : {}",
                            output.id.0,
                            input.id.0,
                            ty(input.ty)?
                        ),
                        _ => {
                            let c = format!("%m{tmp}");
                            tmp += 1;
                            out += &if *op == UnaryOp::Not {
                                format!("    {c} = arith.constant true\n")
                            } else {
                                format!("    {c} = arith.constant 0 : {}\n", ty(input.ty)?)
                            };
                            format!(
                                "%v{} = arith.{} {c}, %v{} : {}",
                                output.id.0,
                                if *op == UnaryOp::Not { "xori" } else { "subi" },
                                input.id.0,
                                ty(input.ty)?
                            )
                        }
                    },
                    InstructionKind::Cast { output, input } => {
                        let s = ty(input.ty)?;
                        let d = ty(output.ty)?;
                        let input_type = data_sort(input.ty)?;
                        let output_type = data_sort(output.ty)?;
                        if output.ty == input.ty {
                            format!(
                                "%v{} = arith.bitcast %v{} : {s} to {d}",
                                output.id.0, input.id.0
                            )
                        } else if input_type == Type::I32 && output_type == Type::I64 {
                            format!(
                                "%v{} = arith.extsi %v{} : {s} to {d}",
                                output.id.0, input.id.0
                            )
                        } else if input_type.is_integer() && !output_type.is_integer() {
                            format!(
                                "%v{} = arith.sitofp %v{} : {s} to {d}",
                                output.id.0, input.id.0
                            )
                        } else if input_type == Type::F32 && output_type == Type::F64 {
                            format!(
                                "%v{} = arith.extf %v{} : {s} to {d}",
                                output.id.0, input.id.0
                            )
                        } else {
                            let name = format!("khan_cast_{s}_{d}");
                            needed.insert(name.clone());
                            format!(
                                "%v{} = func.call @{name}(%v{}) : ({s}) -> {d}",
                                output.id.0, input.id.0
                            )
                        }
                    }
                    InstructionKind::Call {
                        callee,
                        arguments,
                        outputs,
                    } => {
                        let prefix = if outputs.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "{} = ",
                                outputs
                                    .iter()
                                    .map(|v| format!("%v{}", v.id.0))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        };
                        format!(
                            "{prefix}func.call @{}({}) : ({}) -> {}",
                            symbol(callee),
                            arguments
                                .iter()
                                .map(|v| format!("%v{}", v.id.0))
                                .collect::<Vec<_>>()
                                .join(", "),
                            arguments
                                .iter()
                                .map(|v| ty(v.ty))
                                .collect::<Result<Vec<_>, _>>()?
                                .join(", "),
                            results(&outputs.iter().map(|v| v.ty).collect::<Vec<_>>())?
                        )
                    }
                    InstructionKind::Print { value, newline } => {
                        let flag = format!("%m{tmp}");
                        tmp += 1;
                        out +=
                            &format!("    {flag} = arith.constant {} : i8\n", u8::from(*newline));
                        let (argument, t) = if data_sort(value.ty)? == Type::Bool {
                            let b = format!("%m{tmp}");
                            tmp += 1;
                            out += &format!("    {b} = arith.extui %v{} : i1 to i8\n", value.id.0);
                            (b, "i8")
                        } else {
                            (format!("%v{}", value.id.0), ty(value.ty)?)
                        };
                        format!(
                            "func.call @khan_print_{}({argument}, {flag}) : ({t}, i8) -> ()",
                            value.ty
                        )
                    }
                };
                out += &format!("    {expression}\n");
                if out.len() > 67_108_864 {
                    return Err(fail("B900", "MLIR text budget exhausted"));
                }
            }
            let term = match &block.terminator {
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. } => {
                    return Err(fail(
                        "B008",
                        "CPU failure edges have no admitted MLIR contract",
                    ));
                }
                Terminator::TagSwitch { .. } => {
                    return Err(fail("B008", "tag switch MLIR contract is closed"));
                }
                Terminator::Trap { .. } => format!(
                    "%trap_code_b{} = arith.constant 12 : i32\n    func.call @khan_fail(%trap_code_b{}) : (i32) -> ()\n    llvm.unreachable",
                    block.id.0, block.id.0
                ),
                Terminator::Jump(e) => format!("cf.br {}", edge(e)?),
                Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } => format!(
                    "cf.cond_br %v{}, {}, {}",
                    condition.id.0,
                    edge(then_edge)?,
                    edge(else_edge)?
                ),
                Terminator::Return(v) => {
                    if v.is_empty() {
                        "func.return".into()
                    } else {
                        format!(
                            "func.return {} : {}",
                            v.iter()
                                .map(|v| format!("%v{}", v.id.0))
                                .collect::<Vec<_>>()
                                .join(", "),
                            v.iter()
                                .map(|v| ty(v.ty))
                                .collect::<Result<Vec<_>, _>>()?
                                .join(", ")
                        )
                    }
                }
            };
            out += &format!("    {term}\n");
        }
        out += "  }\n";
    }
    for name in needed {
        out += &helper(&name)?;
    }
    if let Some(name) = entry {
        let f = program
            .program()
            .functions
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| fail("B001", "unknown MLIR entry function"))?;
        if !f.inputs.is_empty() {
            return Err(fail(
                "B001",
                "MLIR entry function requires an empty input signature",
            ));
        }
        let prefix = if f.outputs.is_empty() {
            String::new()
        } else {
            format!(
                "{} = ",
                (0..f.outputs.len())
                    .map(|i| format!("%main{i}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        out += &format!(
            "  func.func @main() -> i32 {{\n    {prefix}func.call @{}() : () -> {}\n    %exit = arith.constant 0 : i32\n    func.return %exit : i32\n  }}\n",
            symbol(name),
            results(&f.outputs)?
        );
    }
    out += "}\n";
    if out.len() > 67_108_864 {
        return Err(fail("B900", "MLIR text budget exhausted"));
    }
    Ok(out)
}
fn trap(label: &str, code: u32) -> String {
    format!(
        "  ^{label}:\n    %error_{label} = arith.constant {code} : i32\n    func.call @khan_fail(%error_{label}) : (i32) -> ()\n    cf.br ^{label}\n"
    )
}
fn helper(name: &str) -> Result<String, Diagnostic> {
    if let Some(rest) = name.strip_prefix("khan_checked_") {
        let (op, t) = rest
            .rsplit_once('_')
            .ok_or_else(|| fail("B200", "invalid checked helper"))?;
        let width = if t == "i64" { 64 } else { 32 };
        let mut s = format!("  func.func private @{name}(%a: {t}, %b: {t}) -> {t} {{\n");
        if op == "div" || op == "rem" {
            let min = if t == "i64" {
                i64::MIN.to_string()
            } else {
                i32::MIN.to_string()
            };
            s += &format!(
                "    %zero = arith.constant 0 : {t}\n    %is_zero = arith.cmpi eq, %b, %zero : {t}\n    cf.cond_br %is_zero, ^zero, ^check_overflow\n"
            );
            s += &trap("zero", 1);
            s += &format!(
                "  ^check_overflow:\n    %minimum = arith.constant {min} : {t}\n    %minus_one = arith.constant -1 : {t}\n    %left = arith.cmpi eq, %a, %minimum : {t}\n    %right = arith.cmpi eq, %b, %minus_one : {t}\n    %bad = arith.andi %left, %right : i1\n    cf.cond_br %bad, ^overflow, ^valid\n"
            );
            s += &trap("overflow", 2);
            s += &format!(
                "  ^valid:\n    %result = arith.{} %a, %b : {t}\n    func.return %result : {t}\n  }}\n",
                if op == "div" { "divsi" } else { "remsi" }
            );
        } else {
            s += &format!(
                "    %width = arith.constant {width} : {t}\n    %bad = arith.cmpi uge, %b, %width : {t}\n    cf.cond_br %bad, ^bad_shift, ^valid\n"
            );
            s += &trap("bad_shift", 3);
            s += &format!(
                "  ^valid:\n    %result = arith.{} %a, %b : {t}\n    func.return %result : {t}\n  }}\n",
                if op == "shl" { "shli" } else { "shrsi" }
            );
        }
        return Ok(s);
    }
    let rest = name
        .strip_prefix("khan_cast_")
        .ok_or_else(|| fail("B200", "invalid cast helper"))?;
    let (source, target) = rest
        .split_once('_')
        .ok_or_else(|| fail("B200", "invalid cast kinds"))?;
    let mut s = format!("  func.func private @{name}(%input: {source}) -> {target} {{\n");
    let result: String = if source == "i64" && target == "i32" {
        s += "    %low = arith.constant -2147483648 : i64\n    %high = arith.constant 2147483647 : i64\n    %below = arith.cmpi slt, %input, %low : i64\n    %above = arith.cmpi sgt, %input, %high : i64\n    %bad = arith.ori %below, %above : i1\n";
        "%result = arith.trunci %input : i64 to i32".into()
    } else if (source == "f32" || source == "f64") && (target == "i32" || target == "i64") {
        let bound = if target == "i32" {
            2147483648.0f64
        } else {
            9223372036854775808.0f64
        };
        let (low, high) = if source == "f32" {
            (
                format!("0x{:08X}", (-bound as f32).to_bits()),
                format!("0x{:08X}", (bound as f32).to_bits()),
            )
        } else {
            (
                format!("0x{:016X}", (-bound).to_bits()),
                format!("0x{:016X}", bound.to_bits()),
            )
        };
        s += &format!(
            "    %rounded = math.trunc %input : {source}\n    %low = arith.constant {low} : {source}\n    %high = arith.constant {high} : {source}\n    %within_low = arith.cmpf oge, %rounded, %low : {source}\n    %within_high = arith.cmpf olt, %rounded, %high : {source}\n    %valid_range = arith.andi %within_low, %within_high : i1\n    %true = arith.constant true\n    %bad = arith.xori %valid_range, %true : i1\n"
        );
        format!("%result = arith.fptosi %rounded : {source} to {target}")
    } else if source == "f64" && target == "f32" {
        s += &format!(
            "    %absolute = math.absf %input : f64\n    %maximum = arith.constant 0x{:016X} : f64\n    %infinity = arith.constant 0x7FF0000000000000 : f64\n    %too_large = arith.cmpf ogt, %absolute, %maximum : f64\n    %finite = arith.cmpf olt, %absolute, %infinity : f64\n    %bad = arith.andi %too_large, %finite : i1\n",
            (f32::MAX as f64).to_bits()
        );
        "%result = arith.truncf %input : f64 to f32".into()
    } else {
        return Err(fail("B200", "unsupported checked conversion"));
    };
    s += "    cf.cond_br %bad, ^bad_cast, ^valid\n";
    s += &trap("bad_cast", 4);
    s += &format!("  ^valid:\n    {result}\n    func.return %result : {target}\n  }}\n");
    Ok(s)
}
/// Consume the same private shared row plan, generated glue and runtime ABI as
/// native LLVM. Import produces real LLVM-dialect storage and control operations;
/// subsequent verification, conversion and translation use the pinned driver.
pub fn emit_shared_with_driver(
    program: &VerifiedProgram,
    entry: Option<&str>,
    driver: &Driver,
) -> Result<String, Diagnostic> {
    crate::native::reject_cpu_verified(program)?;
    if !program.program().profile.is_shared() {
        return Err(fail(
            "B008",
            "shared native lowering requires the original source-sharing profile",
        ));
    }
    let llvm = crate::native::emit_verified_llvm(program, entry)?;
    let mut text = driver.import_llvm(&llvm)?;
    preserve_shared_target_identity(&llvm, &mut text)?;
    text.insert_str(
        0,
        "// shared native target-layout rows and generated active-arm glue\n",
    );
    Ok(text)
}

/// Keep the producer's exact, runtime-authenticated DataLayout spelling while
/// retaining the genuine importer's DLTI specification for MLIR layout queries.
/// LLVM 22 export honors llvm.data_layout before reconstructing defaults from
/// dlti.dl_spec; reconstruction alone changes spelling and breaks ABI identity.
fn preserve_shared_target_identity(llvm: &str, mlir: &mut String) -> Result<(), Diagnostic> {
    let directive = |name: &str| -> Result<&str, Diagnostic> {
        let prefix = format!("{name} = \"");
        let mut values = llvm.lines().filter_map(|line| {
            line.strip_prefix(&prefix)
                .and_then(|value| value.strip_suffix('"'))
        });
        let value = values
            .next()
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 4096
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
            })
            .ok_or_else(|| fail("B008", format!("shared LLVM lacks exact {name}")))?;
        if values.next().is_some() {
            return Err(fail("B008", format!("shared LLVM repeats {name}")));
        }
        Ok(value)
    };
    let triple = directive("target triple")?;
    let layout = directive("target datalayout")?;
    // The pinned importer emits this canonical top-level header. Refuse unknown
    // syntax rather than changing a nested module, global string or body.
    let prefix = "module attributes {";
    let start = mlir.len() - mlir.trim_start().len();
    let imported = &mlir[start..];
    if !imported.starts_with(prefix) {
        return Err(fail(
            "B008",
            "shared MLIR import lacks a module attribute header",
        ));
    }
    let header = imported.lines().next().unwrap_or_default();
    if !header.contains("dlti.dl_spec = #dlti.dl_spec<")
        || header.matches("llvm.target_triple = ").count() != 1
        || !header.contains(&format!("llvm.target_triple = \"{triple}\""))
    {
        return Err(fail("B008", "shared MLIR import changed target identity"));
    }
    if header.contains("llvm.data_layout") {
        let existing = header
            .split_once("llvm.data_layout = \"")
            .and_then(|(_, tail)| tail.split_once('"'))
            .map(|(value, _)| value);
        if header.matches("llvm.data_layout").count() != 1 || existing != Some(layout) {
            return Err(fail(
                "B008",
                "shared MLIR import changed explicit DataLayout",
            ));
        }
    } else {
        mlir.insert_str(
            start + prefix.len(),
            &format!("llvm.data_layout = \"{layout}\", "),
        );
    }
    Ok(())
}

/// The returned-loans contract uses real LLVM-dialect MLIR for nominal storage.
/// Both import and later translation use the exact pinned toolchain; no fallback runs.
pub fn emit_returned_with_driver(
    program: &VerifiedProgram,
    entry: Option<&str>,
    driver: &Driver,
) -> Result<String, Diagnostic> {
    crate::native::reject_cpu_verified(program)?;
    if program.program().profile.is_shared() || !program.program().profile.is_returned_loans() {
        return Err(fail(
            "RL028",
            "returned-loans-mlir-v2 requires its exact source profile",
        ));
    }
    let llvm = crate::native::emit_verified_llvm(program, entry)?;
    let mut text = driver.import_llvm(&llvm)?;
    text.insert_str(
        0,
        "// returned-loans-mlir-v2; returned-loans-records-v1; private checked control ABI\n",
    );
    Ok(text)
}

const FILE_LIMIT: u64 = 67_108_864;
const DIAGNOSTIC_LIMIT: u64 = 65_536;
/// Concurrent callers can read the same clock tick; the counter keeps work
/// directories distinct within a process.
static NEXT_WORK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct Driver {
    pub opt: PathBuf,
    pub translate: PathBuf,
}
struct Work(PathBuf);
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Driver {
    pub fn local() -> Self {
        Self {
            opt: "mlir-opt".into(),
            translate: "mlir-translate".into(),
        }
    }
    pub fn import_llvm(&self, llvm: &str) -> Result<String, Diagnostic> {
        if llvm.len() as u64 > FILE_LIMIT {
            return Err(fail("B900", "LLVM import input budget exhausted"));
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| fail("B101", e.to_string()))?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "khan-mlir-import-{}-{nonce}-{}",
            std::process::id(),
            NEXT_WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|e| fail("B101", e.to_string()))?;
        let work = Work(dir);
        validate_version(&self.translate, &work.0, "translate-version.txt")?;
        let input = work.0.join("input.ll");
        let output = work.0.join("lowered.mlir");
        fs::write(&input, llvm).map_err(|e| fail("B101", e.to_string()))?;
        process(
            &self.translate,
            &[
                std::ffi::OsStr::new("--import-llvm"),
                input.as_os_str(),
                std::ffi::OsStr::new("-o"),
                output.as_os_str(),
            ],
            &work.0,
            None,
        )?;
        let mut bytes = Vec::new();
        regular_file(&output)?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| fail("B102", e.to_string()))?;
        if bytes.is_empty() || bytes.len() as u64 > FILE_LIMIT {
            return Err(fail(
                "B900",
                "MLIR import produced empty or oversized artifact",
            ));
        }
        String::from_utf8(bytes).map_err(|e| fail("B102", e.to_string()))
    }
    pub fn validate_and_translate(&self, text: &str) -> Result<String, Diagnostic> {
        if text.len() > 67_108_864 {
            return Err(fail("B900", "MLIR input budget exhausted"));
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| fail("B101", e.to_string()))?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "khan-mlir-{}-{nonce}-{}",
            std::process::id(),
            NEXT_WORK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|e| fail("B101", e.to_string()))?;
        let work = Work(dir);
        validate_version(&self.opt, &work.0, "opt-version.txt")?;
        validate_version(&self.translate, &work.0, "translate-version.txt")?;
        let input = work.0.join("input.mlir");
        let lowered = work.0.join("lowered.mlir");
        let llvm = work.0.join("module.ll");
        fs::write(&input, text).map_err(|e| fail("B101", e.to_string()))?;
        process(
            &self.opt,
            &[
                input.as_os_str(),
                std::ffi::OsStr::new("--verify-each"),
                std::ffi::OsStr::new(
                    "--pass-pipeline=builtin.module(convert-math-to-llvm,convert-arith-to-llvm,convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts)",
                ),
                std::ffi::OsStr::new("-o"),
                lowered.as_os_str(),
            ],
            &work.0,
            None,
        )?;
        process(
            &self.translate,
            &[
                std::ffi::OsStr::new("--mlir-to-llvmir"),
                lowered.as_os_str(),
                std::ffi::OsStr::new("-o"),
                llvm.as_os_str(),
            ],
            &work.0,
            None,
        )?;
        let mut bytes = Vec::new();
        regular_file(&llvm)?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| fail("B102", e.to_string()))?;
        if bytes.len() > 67_108_864 {
            return Err(fail("B900", "translated LLVM budget exhausted"));
        }
        if bytes.is_empty() {
            return Err(fail("B102", "MLIR driver produced an empty LLVM artifact"));
        }
        String::from_utf8(bytes).map_err(|e| fail("B102", e.to_string()))
    }
}
fn validate_version(tool: &Path, directory: &Path, log_name: &str) -> Result<(), Diagnostic> {
    let mut output = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(directory.join(log_name))
        .map_err(|e| fail("B101", e.to_string()))?;
    process(
        tool,
        &[std::ffi::OsStr::new("--version")],
        directory,
        Some(&output),
    )?;
    output.rewind().map_err(|e| fail("B101", e.to_string()))?;
    let mut bytes = Vec::new();
    output
        .take(DIAGNOSTIC_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| fail("B101", e.to_string()))?;
    if bytes.len() as u64 > DIAGNOSTIC_LIMIT {
        return Err(fail("B900", "MLIR version output byte budget exhausted"));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| fail("B105", "MLIR version output must be UTF-8"))?;
    let mut versions = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("LLVM version "));
    if versions.next() != Some("23.1.7") || versions.next().is_some() {
        return Err(fail("B105", "MLIR tools require exact LLVM version 23.1.7"));
    }
    Ok(())
}

fn regular_file(path: &Path) -> Result<fs::File, Diagnostic> {
    let metadata = fs::symlink_metadata(path).map_err(|e| {
        fail(
            "B102",
            format!("MLIR driver produced no regular artifact: {e}"),
        )
    })?;
    if !metadata.is_file() {
        return Err(fail("B102", "MLIR driver artifact must be a regular file"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|e| fail("B102", e.to_string()))?;
    let metadata = file.metadata().map_err(|e| fail("B102", e.to_string()))?;
    if !metadata.is_file() {
        return Err(fail("B102", "MLIR driver artifact must be a regular file"));
    }
    if metadata.len() > FILE_LIMIT {
        return Err(fail("B900", "MLIR artifact byte budget exhausted"));
    }
    Ok(file)
}

fn artifact_budget(directory: &Path) -> Result<(), Diagnostic> {
    for name in ["lowered.mlir", "module.ll"] {
        let metadata = match fs::symlink_metadata(directory.join(name)) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(fail("B102", e.to_string())),
        };
        if !metadata.is_file() {
            return Err(fail("B102", "MLIR driver artifact must be a regular file"));
        }
        if metadata.len() > FILE_LIMIT {
            return Err(fail("B900", "MLIR artifact byte budget exhausted"));
        }
    }
    Ok(())
}

fn process(
    tool: &Path,
    args: &[&std::ffi::OsStr],
    directory: &Path,
    output: Option<&fs::File>,
) -> Result<(), Diagnostic> {
    let stderr = directory.join("diagnostics.txt");
    let file = fs::File::create(&stderr).map_err(|e| fail("B101", e.to_string()))?;
    let diagnostic = fs::File::open(&stderr).map_err(|e| fail("B101", e.to_string()))?;
    let mut command = Command::new(tool);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(file);
    if let Some(output) = output {
        command.stdout(
            output
                .try_clone()
                .map_err(|e| fail("B101", e.to_string()))?,
        );
    }
    let mut child = ToolChild::spawn(&mut command, FILE_LIMIT).map_err(|e| {
        fail(
            "B100",
            format!("MLIR tool {} unavailable: {e}", tool.display()),
        )
    })?;
    let start = Instant::now();
    let status = loop {
        let status = child.try_wait().map_err(|e| fail("B101", e.to_string()))?;
        for observed in std::iter::once(&diagnostic).chain(output) {
            if observed
                .metadata()
                .map_err(|e| fail("B101", e.to_string()))?
                .len()
                > DIAGNOSTIC_LIMIT
            {
                return Err(fail("B900", "MLIR tool output byte budget exhausted"));
            }
        }
        artifact_budget(directory)?;
        if let Some(status) = status {
            break status;
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.terminate();
            return Err(fail("B104", "MLIR process time budget exhausted"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if file_limit_exhausted(status) {
        return Err(fail("B900", "MLIR tool file byte budget exhausted"));
    }
    if status.success() {
        Ok(())
    } else {
        let mut bytes = Vec::new();
        diagnostic
            .take(DIAGNOSTIC_LIMIT)
            .read_to_end(&mut bytes)
            .map_err(|e| fail("B101", e.to_string()))?;
        let error = String::from_utf8_lossy(&bytes);
        Err(fail("B103", format!("MLIR tool failed: {error}")))
    }
}

#[cfg(test)]
mod shared_target_identity_tests {
    use super::preserve_shared_target_identity;

    const LLVM: &str =
        "target triple = \"x86_64-unknown-linux-gnu\"\ntarget datalayout = \"e-m:e-i64:64-S128\"\n";
    const IMPORTED: &str = "module attributes {dlti.dl_spec = #dlti.dl_spec<i64 = dense<64> : vector<2xi64>>, llvm.target_triple = \"x86_64-unknown-linux-gnu\"} {\n}\n";

    #[test]
    fn explicit_export_identity_keeps_imported_dlti_unchanged() {
        let mut text = IMPORTED.to_owned();
        preserve_shared_target_identity(LLVM, &mut text).unwrap();
        let expected = IMPORTED.replacen(
            "module attributes {",
            "module attributes {llvm.data_layout = \"e-m:e-i64:64-S128\", ",
            1,
        );
        assert_eq!(text, expected);
        preserve_shared_target_identity(LLVM, &mut text).unwrap();
        assert_eq!(text, expected);
    }

    #[test]
    fn mismatched_or_missing_import_identity_stays_closed() {
        for mut text in [
            IMPORTED.replace("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"),
            IMPORTED.replace("dlti.dl_spec", "other.spec"),
            IMPORTED.replacen(
                "module attributes {",
                "module attributes {llvm.data_layout = \"e-p:32:32\", ",
                1,
            ),
        ] {
            let original = text.clone();
            assert!(preserve_shared_target_identity(LLVM, &mut text).is_err());
            assert_eq!(text, original);
        }
    }
}
