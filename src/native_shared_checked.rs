use super::*;

fn append(bytes: &mut Vec<u8>, value: &[u8]) -> Result<(), Diagnostic> {
    if bytes
        .len()
        .checked_add(value.len())
        .is_none_or(|n| n > 16 * 1024 * 1024)
    {
        return Err(error("checked shared identity budget exhausted"));
    }
    bytes
        .try_reserve(value.len())
        .map_err(|_| error("checked shared identity allocation failed"))?;
    bytes.extend_from_slice(value);
    Ok(())
}
fn number(bytes: &mut Vec<u8>, value: u64) -> Result<(), Diagnostic> {
    append(bytes, &value.to_le_bytes())
}
pub(super) fn physical_row(plan: &Plan, row: usize) -> Result<Vec<u8>, Diagnostic> {
    let mut bytes = Vec::new();
    append(&mut bytes, b"khan-shared-physical-row-v1")?;
    number(&mut bytes, row as u64)?;
    let tag = match &plan.definitions[row] {
        D::Primitive(Type::I64) => 1,
        D::Primitive(Type::I32) => 2,
        D::Primitive(Type::Bool) => 3,
        D::Primitive(Type::F32) => 4,
        D::Primitive(Type::F64) => 5,
        D::Primitive(Type::BufferI64) => 6,
        D::Record { .. } => 7,
        D::TaggedUnion { .. } => 8,
        D::OwnedText => 9,
        D::OwnedBytes => 10,
        D::LocalShared { .. } => 11,
        D::LocalWeak { .. } => 12,
        D::LocalUpgrade { .. } => 13,
        D::LocalUnwrap { .. } => 14,
        D::AtomicShared { .. } => 15,
        D::AtomicWeak { .. } => 16,
        D::AtomicUpgrade { .. } => 17,
        D::AtomicUnwrap { .. } => 18,
        _ => return Err(error("unqualified checked shared physical row")),
    };
    number(&mut bytes, tag)?;
    for value in [
        plan.layouts[row].size,
        plan.layouts[row].align,
        plan.layouts[row].arm_offset,
        plan.kinds[row] as u64,
        plan.row_groups[row] as u64,
    ] {
        number(&mut bytes, value)?;
    }
    number(&mut bytes, plan.layouts[row].fields.len() as u64)?;
    for offset in &plan.layouts[row].fields {
        number(&mut bytes, *offset)?;
    }
    if let D::Record { fields, .. } = &plan.definitions[row] {
        for field in fields {
            number(&mut bytes, field.ty as u64)?;
        }
    }
    number(&mut bytes, plan.layouts[row].arms.len() as u64)?;
    for arm in &plan.layouts[row].arms {
        number(&mut bytes, arm.len() as u64)?;
        for (child, offset) in arm {
            number(&mut bytes, *child as u64)?;
            number(&mut bytes, *offset)?;
        }
    }
    Ok(bytes)
}
pub(super) fn physical_identity(plan: &Plan) -> Result<Vec<u8>, Diagnostic> {
    let mut bytes = Vec::new();
    append(
        &mut bytes,
        plan.wasm_target
            .map_or(super::super::SHARED_CHECKED_JIT_ABI_ID, |target| {
                target.abi_id()
            })
            .as_bytes(),
    )?;
    for text in [&plan.triple, &plan.data_layout] {
        number(&mut bytes, text.len() as u64)?;
        append(&mut bytes, text.as_bytes())?;
    }
    number(&mut bytes, plan.pointer_bits as u64)?;
    number(&mut bytes, u64::from(plan.little))?;
    number(&mut bytes, plan.types.len() as u64)?;
    for row in 0..plan.types.len() {
        let identity = physical_row(plan, row)?;
        number(&mut bytes, identity.len() as u64)?;
        append(&mut bytes, &identity)?;
    }
    number(&mut bytes, plan.groups.len() as u64)?;
    for group in &plan.groups {
        for value in group {
            number(&mut bytes, *value as u64)?;
        }
    }
    Ok(bytes)
}

pub(super) fn wasm_physical_identity(plan: &Plan) -> Result<Vec<u8>, Diagnostic> {
    let mut bytes = physical_identity(plan)?;
    append(&mut bytes, b"wasm32-checked-layout-v1/handle24-align8/count32-limit2147483647/move-bytes-v1/drop-steps-v2/source-loans-v1/khan_wasm_checked_sources_v1:i32(ptr,ptr,i32)/source-range-u32x2-v1")?;
    number(&mut bytes, plan.abi_layout.len() as u64)?;
    for value in &plan.abi_layout {
        number(&mut bytes, *value)?;
    }
    Ok(bytes)
}

pub(crate) fn admit_checked(checked: &crate::check::CheckedProgram) -> Result<(), Diagnostic> {
    admit_source(checked)?;
    crate::kir::reject_foreign_calls(&checked.typed_ir, None, "checked shared JIT")?;
    let plan = Plan::build(&checked.typed_ir)?;
    admit_plan(&checked.typed_ir, &plan)
}

pub(super) fn admit_source(checked: &crate::check::CheckedProgram) -> Result<(), Diagnostic> {
    super::super::reject_cpu_checked(checked)?;
    if !checked.profile().is_shared() || checked.source_witness().is_none() {
        return Err(error(
            "checked sharing requires original verified shared source",
        ));
    }
    for source in &checked.program().functions {
        if source.kind == crate::ast::FunctionKind::ExternC {
            return Err(error("checked JIT foreign declarations are unsupported"));
        }
        if source.name.len() > 128
            || source.span.start > u32::MAX as usize
            || source.span.end > u32::MAX as usize
        {
            return Err(error(
                "checked JIT original source metadata allowance exhausted",
            ));
        }
    }
    Ok(())
}

pub(super) fn admit_plan(program: &VerifiedProgram, plan: &Plan) -> Result<(), Diagnostic> {
    glue::admit(plan)?;
    values::admit_drop(plan)?;
    for row in 0..plan.types.len() {
        values::mask_count(plan, row)?;
    }
    for function in &program.program().functions {
        SourceEmitter::new(program, plan, function)?
            .frame
            .admit_checked()?;
        if function
            .inputs
            .iter()
            .chain(&function.outputs)
            .all(|ty| ty.is_scalar())
        {
            wrapper_frame(plan, function)?.admit_checked()?;
        }
    }
    Ok(())
}

pub(crate) fn checked_contract(
    checked: &crate::check::CheckedProgram,
) -> Result<Vec<u8>, Diagnostic> {
    let program = &checked.typed_ir;
    super::super::reject_cpu_checked(checked)?;
    if !program.program().profile.is_shared() || checked.source_witness().is_none() {
        return Err(error(
            "shared contract requires original verified shared source",
        ));
    }
    let plan = Plan::build(program)?;
    admit_plan(program, &plan)?;
    let mut contract = format!(
        "{}\n{}\nRuntimeContext-first-v1/bit-cell-entry-v1/status-return-v1/invocation-drain-before-code-release-v1/source-loans-v1\n",
        super::super::SHARED_NATIVE_ABI_ID,
        super::super::SHARED_CHECKED_JIT_ABI_ID
    );
    glue::emit(&plan, &mut contract, true)?;
    values::emit_ordinary_drop(&plan, &mut contract, true)?;
    let mut bytes = super::super::shared_source_contract(checked)?;
    bytes.extend_from_slice(&(contract.len() as u64).to_le_bytes());
    bytes.extend_from_slice(contract.as_bytes());
    Ok(bytes)
}

pub(crate) fn emit_checked(
    checked: &crate::check::CheckedProgram,
    entries: &[(String, Span)],
    generation: bool,
    emit_without_entries: bool,
) -> Result<String, Diagnostic> {
    let program = &checked.typed_ir;
    admit_source(checked)?;
    crate::kir::reject_foreign_calls(program, None, "checked shared JIT")?;
    let plan = Plan::build(program)?;
    admit_plan(program, &plan)?;
    let mut seen = BTreeSet::new();
    for (name, span) in entries {
        if !seen.insert(name.as_str()) {
            return Err(Diagnostic::new(
                "B008",
                "duplicate checked JIT entry",
                *span,
            ));
        }
        let function = program
            .program()
            .functions
            .iter()
            .find(|f| f.name == *name)
            .ok_or_else(|| error("missing checked JIT physical entry"))?;
        if function
            .inputs
            .iter()
            .chain(&function.outputs)
            .any(|ty| !ty.is_scalar())
        {
            return Err(Diagnostic::new(
                "B008",
                "checked JIT entry requires scalar parameters and results",
                *span,
            ));
        }
    }
    if entries.is_empty() && !emit_without_entries {
        return Ok(String::new());
    }
    let mut text = emit_bodies(checked, &plan, entries)?;
    for (name, span) in entries {
        let wrapper = if generation {
            super::super::checked_wrapper_symbol(name)
        } else {
            "khan_jit_entry".into()
        };
        emit_wrapper(&mut text, program, &plan, name, *span, &wrapper, None)?;
    }
    if text.len() > 64 * 1024 * 1024 {
        return Err(error("checked shared LLVM output budget exhausted"));
    }
    Ok(text)
}

pub(super) fn emit_bodies(
    checked: &crate::check::CheckedProgram,
    plan: &Plan,
    entries: &[(String, Span)],
) -> Result<String, Diagnostic> {
    let program = &checked.typed_ir;
    let mut text = format!(
        "; {}\ntarget triple = \"{}\"\ntarget datalayout = \"{}\"\n",
        plan.wasm_target
            .map_or(super::super::SHARED_CHECKED_JIT_ABI_ID, |target| target
                .abi_id()),
        plan.triple,
        plan.data_layout
    );
    if plan.wasm_target.is_some() {
        super::wasm::emit_sources(checked, &mut text)?;
    }
    glue::emit(plan, &mut text, true)?;
    values::emit_ordinary_drop(plan, &mut text, true)?;
    for function in &program.program().functions {
        for instruction in function.blocks.iter().flat_map(|b| &b.instructions) {
            if let I::OctetLiteral { output, data } = &instruction.kind {
                glue::bytes(
                    &mut text,
                    &format!(
                        "ks.literal.{}.{}",
                        super::super::symbol(&function.name).trim_start_matches('@'),
                        output.id.0
                    ),
                    data.bytes(),
                );
            }
        }
        let mut emitter = SourceEmitter::new(program, plan, function)?;
        emitter.e.checked = true;
        emitter.e.failure_target = Some("cleanup");
        emitter.e.result = "i32".into();
        emitter.e.span = entries
            .iter()
            .find(|(name, _)| *name == function.name)
            .map(|(_, span)| *span)
            .or_else(|| {
                checked
                    .program()
                    .functions
                    .iter()
                    .find(|f| f.name == function.name)
                    .map(|f| f.span)
            })
            .unwrap_or_default();
        emitter.emit()?;
        text.push_str(&emitter.e.text);
        if text.len() > 64 * 1024 * 1024 {
            return Err(error("checked shared LLVM output budget exhausted"));
        }
    }
    Ok(text)
}

fn wrapper_frame(plan: &Plan, function: &Function) -> Result<FrameStorage, Diagnostic> {
    let mut frame = FrameStorage::default();
    for (i, ty) in function.inputs.iter().enumerate() {
        let layout = plan.layout(data_sort(*ty)?);
        frame.bytes(FrameName::Indexed("%arg", i), layout.size, layout.align);
        frame.slot(FrameName::Indexed("%argmask", i), Some("i8"), 1, 1);
        frame.slot(FrameName::Indexed("%argguard", i), Some("%ks.guard"), 8, 8);
    }
    for (i, ty) in function.outputs.iter().enumerate() {
        let layout = plan.layout(data_sort(*ty)?);
        frame.bytes(FrameName::Indexed("%result", i), layout.size, layout.align);
        frame.slot(FrameName::Indexed("%resultmask", i), Some("i8"), 1, 1);
    }
    frame.abi_bytes = FrameStorage::pointer_call_bytes(function, plan)?
        .checked_add(256)
        .ok_or_else(|| error("checked shared physical frame storage budget exhausted"))?;
    Ok(frame)
}

pub(super) fn emit_wrapper(
    text: &mut String,
    program: &VerifiedProgram,
    plan: &Plan,
    entry: &str,
    span: Span,
    wrapper: &str,
    source_count: Option<usize>,
) -> Result<(), Diagnostic> {
    let function = program
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .ok_or_else(|| error("missing checked shared entry"))?;
    let frame = wrapper_frame(plan, function)?;
    frame.admit_checked()?;
    let namespace = plan.checked_namespace();
    writeln!(
        text,
        "define i32 @{wrapper}(ptr %ctx, ptr %inputs, ptr %outputs) {{\nentry:"
    )
    .unwrap();
    frame.emit(text, true);
    for i in 0..function.inputs.len() {
        writeln!(
            text,
            "  store i8 0, ptr %argmask{i}\n  store i64 0, ptr %argguard{i}"
        )
        .unwrap();
    }
    for i in 0..function.outputs.len() {
        writeln!(text, "  store i8 0, ptr %resultmask{i}").unwrap();
    }
    if let Some(count) = source_count {
        writeln!(text, "  %sources = call i32 @khan_wasm_checked_sources_v1(ptr %ctx, ptr @ks.sources, i32 {count})\n  %sourcesbad = icmp ne i32 %sources, 0\n  br i1 %sourcesbad, label %failed, label %initialcheck\ninitialcheck:").unwrap();
    }
    writeln!(text, "  %initial = call i32 @{namespace}status(ptr %ctx)\n  %initialbad = icmp ne i32 %initial, 0\n  br i1 %initialbad, label %failed, label %reserve\nreserve:\n  %reserved = call i32 @{namespace}enter(ptr %ctx, i32 {}, i32 {})\n  %reservebad = icmp ne i32 %reserved, 0\n  br i1 %reservebad, label %failed, label %open\nopen:\n  %opened = call i32 @{namespace}shared_open_v1(ptr %ctx, ptr @ks.artifact)\n  %openbad = icmp ne i32 %opened, 0\n  br i1 %openbad, label %openfailed, label %invoke\nopenfailed:\n  call void @{namespace}leave(ptr %ctx)\n  br label %failed\ninvoke:", span.start, span.end).unwrap();
    let mut arguments = vec!["ptr %ctx".to_owned()];
    for (i, ty) in function.inputs.iter().enumerate() {
        let ty = data_sort(*ty)?;
        writeln!(text, "  %inptr{i} = getelementptr i64, ptr %inputs, i64 {i}\n  %bits{i} = load i64, ptr %inptr{i}").unwrap();
        let (physical, value) = match ty {
            Type::I64 => ("i64", format!("%bits{i}")),
            Type::I32 => {
                writeln!(text, "  %in{i} = trunc i64 %bits{i} to i32").unwrap();
                ("i32", format!("%in{i}"))
            }
            Type::Bool => {
                writeln!(
                    text,
                    "  %bool{i} = trunc i64 %bits{i} to i1\n  %in{i} = zext i1 %bool{i} to i8"
                )
                .unwrap();
                ("i8", format!("%in{i}"))
            }
            Type::F32 => {
                writeln!(text, "  %short{i} = trunc i64 %bits{i} to i32\n  %in{i} = bitcast i32 %short{i} to float").unwrap();
                ("float", format!("%in{i}"))
            }
            Type::F64 => {
                writeln!(text, "  %in{i} = bitcast i64 %bits{i} to double").unwrap();
                ("double", format!("%in{i}"))
            }
            _ => return Err(error("checked shared wrapper cannot expose resources")),
        };
        writeln!(
            text,
            "  store {physical} {value}, ptr %arg{i}, align {}",
            plan.layout(ty).align
        )
        .unwrap();
        arguments.extend([
            format!("ptr %arg{i}"),
            format!("ptr %argmask{i}"),
            format!("ptr %argguard{i}"),
        ]);
    }
    for i in 0..function.outputs.len() {
        arguments.extend([
            format!("ptr %result{i}"),
            format!("ptr %resultmask{i}"),
            format!("ptr %result{i}"),
        ]);
    }
    writeln!(text, "  %status = call i32 {}({})\n  call void @{namespace}leave(ptr %ctx)\n  %bad = icmp ne i32 %status, 0\n  br i1 %bad, label %failed, label %publish\npublish:", super::super::symbol(entry), arguments.join(", ")).unwrap();
    for (i, ty) in function.outputs.iter().enumerate() {
        let ty = data_sort(*ty)?;
        let physical = if ty == Type::Bool {
            "i8"
        } else {
            super::super::scalar_ty(ty)
        };
        writeln!(
            text,
            "  %out{i} = load {physical}, ptr %result{i}, align {}",
            plan.layout(ty).align
        )
        .unwrap();
        let bits = match ty {
            Type::I64 => format!("%out{i}"),
            Type::I32 | Type::Bool => {
                writeln!(text, "  %outbits{i} = zext {physical} %out{i} to i64").unwrap();
                format!("%outbits{i}")
            }
            Type::F32 => {
                writeln!(text, "  %outshort{i} = bitcast float %out{i} to i32\n  %outbits{i} = zext i32 %outshort{i} to i64").unwrap();
                format!("%outbits{i}")
            }
            Type::F64 => {
                writeln!(text, "  %outbits{i} = bitcast double %out{i} to i64").unwrap();
                format!("%outbits{i}")
            }
            _ => return Err(error("checked shared wrapper cannot expose resources")),
        };
        writeln!(text, "  %outptr{i} = getelementptr i64, ptr %outputs, i64 {i}\n  store i64 {bits}, ptr %outptr{i}").unwrap();
    }
    writeln!(text, "  ret i32 0\nfailed:\n  %failure = call i32 @{namespace}status(ptr %ctx)\n  ret i32 %failure\n}}").unwrap();
    Ok(())
}

pub(super) const VIEW_HELPERS: &str = r#"
define private i32 @ks.view.retain(ptr %ctx, ptr %guard, i32 %start, i32 %end) {
entry:
  %n = load i64, ptr %guard, align 8
  %bad = icmp eq i64 %n, 9223372036854775807
  br i1 %bad, label %fail, label %done
fail:
  call void @CHECKED_NAMESPACEfail(ptr %ctx, i32 125, i32 %start, i32 %end)
  ret i32 125
done:
  %next = add i64 %n, 1
  store i64 %next, ptr %guard, align 8
  ret i32 0
}
define private i32 @ks.view.end(ptr %ctx, ptr %guard, i32 %start, i32 %end) {
entry:
  %n = load i64, ptr %guard, align 8
  %bad = icmp eq i64 %n, 0
  br i1 %bad, label %fail, label %release
fail:
  call void @CHECKED_NAMESPACEfail(ptr %ctx, i32 125, i32 %start, i32 %end)
  ret i32 125
release:
  %next = sub i64 %n, 1
  store i64 %next, ptr %guard, align 8
  ret i32 0
}
"#;
