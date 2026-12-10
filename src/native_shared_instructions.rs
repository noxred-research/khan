use super::*;
impl SourceEmitter<'_> {
    pub(super) fn instruction(&mut self, kind: &I, span: Span) -> Result<(), Diagnostic> {
        match kind {
            I::Cpu(_) => {
                return Err(error(
                    "CPU operations are unsupported by the shared native backend",
                ));
            }
            I::SharedNew { output, input } => {
                let source = self.data(*input);
                let source = self.span(&source, self.plan.layout(data_sort(input.ty)?).size, 0);
                let destination = format!("%s{}", output.id.0);
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr {source}, ptr {destination})",
                    self.shared_callback("new"),
                    self.plan.row(data_sort(output.ty)?)
                ));
                self.consume(*input)?;
                self.initialize(*output)?;
            }
            I::SharedRetain { output, input }
            | I::SharedDowngrade { output, input }
            | I::WeakRetain { output, input } => {
                let function = match kind {
                    I::SharedRetain { .. } => "retain",
                    I::SharedDowngrade { .. } => "downgrade",
                    _ => "weak_retain",
                };
                let source = self.data(*input);
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr {source}, ptr %s{})",
                    self.shared_callback(function),
                    self.plan.row(data_sort(input.ty)?),
                    output.id.0
                ));
                self.initialize(*output)?;
            }
            I::WeakEmpty { output } => {
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr %s{})",
                    self.shared_callback("weak_empty"),
                    self.plan.row(data_sort(output.ty)?),
                    output.id.0
                ));
                self.initialize(*output)?;
            }
            I::SharedUpgrade { output, input } | I::SharedUnwrap { output, input } => {
                let source = self.data(*input);
                let out = self.span(
                    &format!("%s{}", output.id.0),
                    self.plan.layout(data_sort(output.ty)?).size,
                    0,
                );
                let (function, scratch) = if matches!(kind, I::SharedUnwrap { .. }) {
                    let state = self.span("%move_state", 0, 1);
                    ("unwrap", format!(", ptr {state}"))
                } else {
                    ("upgrade", String::new())
                };
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr {source}, i32 {}, ptr {out}{scratch})",
                    self.shared_callback(function),
                    self.plan.row(data_sort(input.ty)?),
                    self.plan.row(data_sort(output.ty)?)
                ));
                if matches!(kind, I::SharedUnwrap { .. }) {
                    self.consume(*input)?;
                }
                self.initialize(*output)?;
            }
            I::SharedPayloadBorrow { output, input } => {
                let source = self.data(*input);
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr {source}, ptr %payload_out)",
                    self.shared_callback("payload"),
                    self.plan.row(data_sort(input.ty)?)
                ));
                let payload = self.load("ptr", "%payload_out", 1);
                if owning(self.plan, data_sort(output.ty)?) {
                    let guard = self.guard(*input);
                    let mask = format!("%m{}", output.id.0);
                    self.fill(
                        &mask,
                        1,
                        values::mask_count(self.plan, self.plan.row(data_sort(output.ty)?))?,
                    );
                    self.set_view_flags(*output, &payload, &guard, &mask, true, ["false", "true"])?;
                } else {
                    let l = self.plan.layout(data_sort(output.ty)?);
                    self.copy(&format!("%s{}", output.id.0), &payload, l.size, l.align);
                    self.initialize(*output)?;
                }
            }
            I::SharedDrop { input } => {
                let source = self.data(*input);
                self.status(format!(
                    "call i32 {}(ptr %ctx, i32 {}, ptr {source})",
                    self.shared_callback("release"),
                    self.plan.row(data_sort(input.ty)?)
                ));
                self.consume(*input)?;
                let mask = self.mask(*input);
                self.fill(&mask, 0, 1);
            }
            I::ViewBorrow {
                output,
                input,
                path,
                ..
            } => self.borrow(*output, *input, path)?,
            I::ViewMove { output, input, .. } => self.transfer(*output, *input)?,
            I::ViewEnd { input, conditional } => self.drop_value(*input, *conditional)?,
            // Children carry direct root pins. Hiding an ancestor discharges only
            // that ancestor's pin; each dependent child keeps the original owner.
            I::ViewAdopt { input } => self.drop_value(*input, false)?,
            I::VariantConstruct {
                output,
                payload,
                variant,
            } => {
                let row = self.plan.row(data_sort(output.ty)?);
                let offset = self.plan.layouts[row].arm_offset;
                let dst = self.gep(&format!("%s{}", output.id.0), offset);
                let src = self.data(*payload);
                let l = self.plan.layout(data_sort(payload.ty)?);
                self.copy(&dst, &src, l.size, l.align);
                let dst = self.gep(
                    &format!("%m{}", output.id.0),
                    values::arm_mask(self.plan, row, *variant)? as u64,
                );
                let src = self.mask(*payload);
                self.copy(
                    &dst,
                    &src,
                    values::mask_count(self.plan, self.plan.row(data_sort(payload.ty)?))? as u64,
                    1,
                );
                self.e.line(format!(
                    "store i32 {variant}, ptr %s{}, align 4",
                    output.id.0
                ));
                self.active(*output, true);
                self.consume(*payload)?;
            }
            I::VariantTest {
                output,
                input,
                variant,
            } => {
                let data = self.data(*input);
                let tag = self.load("i32", &data, 4);
                let value = self
                    .e
                    .reg(Type::Bool, format!("icmp eq i32 {tag}, {variant}"));
                self.scalar_store(*output, value)?;
            }
            I::VariantPayload {
                output,
                input,
                variant,
            }
            | I::VariantPayloadBorrow {
                output,
                input,
                variant,
            } => {
                let base = self.data(*input);
                let tag = self.load("i32", &base, 4);
                let invalid = self
                    .e
                    .reg(Type::Bool, format!("icmp ne i32 {tag}, {variant}"));
                self.e.guard(invalid, 126);
                let row = self.plan.row(data_sort(input.ty)?);
                let source = self.gep(&base, self.plan.layouts[row].arm_offset);
                let mask = self.mask(*input);
                let mask = self.gep(&mask, values::arm_mask(self.plan, row, *variant)? as u64);
                if self.views.contains(&output.id.0) {
                    let guard = self.guard(*input);
                    let local = self.view_flags(*input);
                    self.set_view_flags(
                        *output,
                        &source,
                        &guard,
                        &mask,
                        true,
                        [&local[0], &local[1]],
                    )?;
                } else {
                    let l = self.plan.layout(data_sort(output.ty)?);
                    self.copy(&format!("%s{}", output.id.0), &source, l.size, l.align);
                    self.copy(
                        &format!("%m{}", output.id.0),
                        &mask,
                        values::mask_count(self.plan, self.plan.row(data_sort(output.ty)?))? as u64,
                        1,
                    );
                    self.active(*output, true);
                }
                if matches!(kind, I::VariantPayload { .. }) {
                    self.consume(*input)?;
                }
            }
            I::OwnerRecordConstruct { output, fields } | I::RecordConstruct { output, fields } => {
                self.construct_record(*output, fields)?
            }
            I::OwnerMove { output, input } => self.transfer(*output, *input)?,
            I::OwnerDrop { owner, conditional } => self.drop_value(*owner, *conditional)?,
            I::OwnerFieldTake {
                parent_in,
                parent_out,
                output,
                path,
            } => self.field_take(*parent_in, *parent_out, *output, path)?,
            I::OwnerFieldInit {
                parent_in,
                parent_out,
                incoming,
                path,
            }
            | I::OwnerFieldReplace {
                parent_in,
                parent_out,
                incoming,
                path,
            } => self.field_install(
                *parent_in,
                *parent_out,
                *incoming,
                path,
                matches!(kind, I::OwnerFieldReplace { .. }),
            )?,
            I::OwnerRecordField {
                output,
                record,
                field,
            }
            | I::RecordField {
                output,
                record,
                field,
            } => {
                let (_, offset) = self.plan.path(data_sort(record.ty)?, &[*field])?;
                let source = self.data(*record);
                let source = self.gep(&source, offset);
                let l = self.plan.layout(data_sort(output.ty)?);
                self.copy(&format!("%s{}", output.id.0), &source, l.size, l.align);
                self.initialize(*output)?;
            }
            I::FieldProjectBegin {
                output,
                record,
                field,
                ..
            } => self.borrow(*output, *record, &[*field])?,
            I::FieldProjectEnd { projection, .. } => self.drop_value(*projection, false)?,
            I::OctetLiteral { output, data } => {
                let token = self.temp();
                let call = self.octet_call(
                    "i64",
                    "new",
                    format!(
                        "i32 {}, ptr @ks.literal.{}.{}, i64 {}",
                        if data.is_text() { 1 } else { 2 },
                        super::super::symbol(&self.function.name).trim_start_matches('@'),
                        output.id.0,
                        data.bytes().len()
                    ),
                );
                self.e.line(format!("{token} = {call}"));
                self.e.check_status();
                self.e.line(format!(
                    "store i64 {token}, ptr %s{}, align {}",
                    output.id.0,
                    self.plan.layout(data_sort(output.ty)?).align
                ));
                self.initialize(*output)?;
            }
            I::OctetOperation {
                operation,
                input,
                indices,
                output,
            } => {
                use crate::octets::Operation as O;
                let data = self.data(*input);
                let token = self.load("i64", &data, self.plan.layout(data_sort(input.ty)?).align);
                let mut index = Vec::new();
                for value in indices {
                    index.push(self.scalar(*value)?.value);
                }
                let kind = if operation.text_input() { 1 } else { 2 };
                let call = match operation {
                    O::TextLen | O::BytesLen => {
                        self.octet_call("i64", "view_len", format!("i64 {token}, i32 {kind}"))
                    }
                    O::TextByte | O::BytesByte => self.octet_call(
                        "i64",
                        "view_byte",
                        format!("i64 {token}, i32 {kind}, i64 {}", index[0]),
                    ),
                    O::TextScalars => {
                        self.octet_call("i64", "view_scalars", format!("i64 {token}"))
                    }
                    O::TextScalar => self.octet_call(
                        "i64",
                        "view_scalar",
                        format!("i64 {token}, i64 {}", index[0]),
                    ),
                    O::Decode | O::Encode => {
                        self.octet_call("i64", "convert", format!("i64 {token}, i32 {kind}"))
                    }
                    O::TextSlice | O::BytesSlice => self.octet_call(
                        "i64",
                        "view_copy",
                        format!(
                            "i64 {token}, i32 {kind}, i64 {}, i64 {}",
                            index[0], index[1]
                        ),
                    ),
                    O::TextCopy | O::BytesCopy => {
                        let n = self.temp();
                        let call =
                            self.octet_call("i64", "view_len", format!("i64 {token}, i32 {kind}"));
                        self.e.line(format!("{n} = {call}"));
                        self.e.check_status();
                        self.octet_call(
                            "i64",
                            "view_copy",
                            format!("i64 {token}, i32 {kind}, i64 0, i64 {n}"),
                        )
                    }
                    O::TextPrint => self.octet_call("void", "view_print", format!("i64 {token}")),
                };
                if let Some(output) = output {
                    let value = self.temp();
                    self.e.line(format!("{value} = {call}"));
                    self.e.check_status();
                    self.e.line(format!(
                        "store i64 {value}, ptr %s{}, align {}",
                        output.id.0,
                        self.plan.layout(data_sort(output.ty)?).align
                    ));
                    self.initialize(*output)?;
                } else {
                    self.e.line(call);
                    self.e.check_status();
                }
                if operation.consumes() {
                    self.consume(*input)?;
                }
            }
            I::OctetProjectBegin {
                output,
                input,
                start,
                end,
                ..
            } => {
                let data = self.data(*input);
                let token = self.load("i64", &data, self.plan.layout(data_sort(input.ty)?).align);
                let start = self.scalar(*start)?.value;
                let end = self.scalar(*end)?.value;
                let kind = if matches!(self.plan.definition(data_sort(input.ty)?), D::OwnedText) {
                    1
                } else {
                    2
                };
                let value = self.temp();
                let call = self.octet_call(
                    "i64",
                    "view_begin",
                    format!("i64 {token}, i32 {kind}, i64 {start}, i64 {end}"),
                );
                self.e.line(format!("{value} = {call}"));
                self.e.check_status();
                self.e.line(format!(
                    "store i64 {value}, ptr %s{}, align {}",
                    output.id.0,
                    self.plan.layout(data_sort(output.ty)?).align
                ));
                let guard = self.guard(*input);
                let mask = format!("%m{}", output.id.0);
                self.fill(&mask, 1, 1);
                self.set_view_flags(
                    *output,
                    &format!("%s{}", output.id.0),
                    &guard,
                    &mask,
                    true,
                    ["true", "true"],
                )?;
            }
            I::OctetProjectEnd { projection, .. } => {
                let data = self.data(*projection);
                let token = self.load(
                    "i64",
                    &data,
                    self.plan.layout(data_sort(projection.ty)?).align,
                );
                let call = self.octet_call("void", "view_end", format!("i64 {token}"));
                self.e.line(call);
                self.e.check_status();
                self.drop_value(*projection, false)?;
            }
            I::Constant { output, value } => {
                let expression = match value {
                    Literal::I64(v) => format!("add i64 0, {v}"),
                    Literal::I32(v) => format!("add i32 0, {v}"),
                    Literal::Bool(v) => format!("xor i1 false, {v}"),
                    Literal::F32(v) => format!("bitcast i32 {} to float", v.to_bits()),
                    Literal::F64(v) => format!("bitcast i64 {} to double", v.to_bits()),
                };
                let result = self.e.reg(data_sort(output.ty)?, expression);
                self.scalar_store(*output, result)?;
            }
            I::Binary {
                output,
                op,
                left,
                right,
            } => {
                let left = self.scalar(*left)?;
                let right = self.scalar(*right)?;
                let result = self.e.binary(left, right, op.word(), span)?;
                self.scalar_store(*output, result)?;
            }
            I::Unary { output, op, input } => {
                let input = self.scalar(*input)?;
                let expression = match op {
                    crate::kir::UnaryOp::Not => format!("xor i1 {}, true", input.value),
                    crate::kir::UnaryOp::Neg if input.ty.is_integer() => format!(
                        "sub {} 0, {}",
                        super::super::scalar_ty(input.ty),
                        input.value
                    ),
                    crate::kir::UnaryOp::Neg => {
                        format!("fneg {} {}", super::super::scalar_ty(input.ty), input.value)
                    }
                };
                let result = self.e.reg(data_sort(output.ty)?, expression);
                self.scalar_store(*output, result)?;
            }
            I::Cast { output, input } => {
                let input = self.scalar(*input)?;
                let result =
                    self.e
                        .cast(input, &format!("{}.cast", data_sort(output.ty)?), span)?;
                self.scalar_store(*output, result)?;
            }
            I::Call {
                callee,
                arguments,
                outputs,
            } => {
                let program = self.program;
                let target = program
                    .program()
                    .functions
                    .iter()
                    .find(|f| f.name == *callee)
                    .expect("verified callee");
                let mut args = vec!["ptr %ctx".to_owned()];
                for (i, input) in arguments.iter().enumerate() {
                    let data = self.data(*input);
                    let mask = self.mask(*input);
                    let guard = self.guard(*input);
                    if matches!(
                        target.input_modes[i],
                        ParameterMode::In | ParameterMode::InOut
                    ) {
                        self.view_retain(&guard);
                    } else {
                        self.consume(*input)?;
                    }
                    args.extend([
                        format!("ptr {data}"),
                        format!("ptr {mask}"),
                        format!("ptr {guard}"),
                    ]);
                }
                for output in outputs {
                    args.push(format!(
                        "ptr %{}{}",
                        if self.views.contains(&output.id.0) {
                            "w"
                        } else {
                            "s"
                        },
                        output.id.0
                    ));
                    args.push(format!("ptr %m{}", output.id.0));
                    args.push(format!("ptr %s{}", output.id.0));
                }
                if self.e.checked {
                    self.status(format!(
                        "call i32 {}({})",
                        super::super::symbol(callee),
                        args.join(", ")
                    ));
                } else {
                    self.e.line(format!(
                        "call void {}({})",
                        function_symbol(callee),
                        args.join(", ")
                    ));
                }
                for output in outputs {
                    self.active(*output, true);
                }
            }
            I::Print { value, newline } => {
                let value = self.scalar(*value)?;
                let (ty, raw) = if value.ty == Type::Bool {
                    let raw = self.temp();
                    self.e
                        .line(format!("{raw} = zext i1 {} to i8", value.value));
                    ("i8 zeroext", raw)
                } else {
                    (super::super::scalar_ty(value.ty), value.value)
                };
                let call = self.ordinary_call(
                    "void",
                    "print",
                    &value.ty.to_string(),
                    format!("{ty} {raw}, i8 zeroext {}", u8::from(*newline)),
                );
                self.e.line(call);
                self.e.check_status();
            }
            I::BufferNew { output, length } => {
                let length = self.scalar(*length)?.value;
                let token = self.e.reg(
                    Type::BufferI64,
                    self.ordinary_call("i64", "buffer", "new", format!("i64 {length}")),
                );
                self.e.check_status();
                self.scalar_store(*output, token)?;
            }
            I::BufferMove { output, input } => {
                let token = self.scalar(*input)?.value;
                let moved = self.e.reg(
                    Type::BufferI64,
                    self.ordinary_call("i64", "buffer", "move", format!("i64 {token}")),
                );
                self.e.check_status();
                self.consume(*input)?;
                self.scalar_store(*output, moved)?;
            }
            I::BufferLen { output, buffer } => {
                let token = self.scalar(*buffer)?.value;
                let call = self.ordinary_call("i64", "buffer", "len", format!("i64 {token}"));
                let length = self.e.reg(Type::I64, call);
                self.e.check_status();
                self.scalar_store(*output, length)?;
            }
            I::BufferGet {
                output,
                buffer,
                index,
            } => {
                let token = self.scalar(*buffer)?.value;
                let index = self.scalar(*index)?.value;
                let value = self.e.reg(
                    Type::I64,
                    self.ordinary_call("i64", "buffer", "get", format!("i64 {token}, i64 {index}")),
                );
                self.e.check_status();
                self.scalar_store(*output, value)?;
            }
            I::BufferSet {
                buffer,
                index,
                value,
            } => {
                let token = self.scalar(*buffer)?.value;
                let index = self.scalar(*index)?.value;
                let value = self.scalar(*value)?.value;
                let call = self.ordinary_call(
                    "void",
                    "buffer",
                    "set",
                    format!("i64 {token}, i64 {index}, i64 {value}"),
                );
                self.e.line(call);
                self.e.check_status();
            }
            I::BufferDrop {
                buffer,
                conditional,
            } => self.drop_value(*buffer, *conditional)?,
            I::ForeignCall { .. } => {
                return Err(error(
                    "foreign operations remain outside shared native contract",
                ));
            }
        }
        Ok(())
    }
}
