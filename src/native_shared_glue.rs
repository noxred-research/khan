use super::*;
use std::fmt::Write;

pub(super) const TYPES: &str = r#"
%ks.span = type { ptr, i64 }
%ks.row = type { i64, i64, i64, i64, i64, i64, i32, i32, ptr, ptr, ptr, ptr, i64 }
%ks.group = type { i32, i32, i32, i32, i32, i32 }
%ks.artifact = type { i32, i32, i32, i32, ptr, i64, ptr, i64, ptr, i64, ptr, i64, ptr, i64, i64, i64, i64 }
%ks.view = type { ptr, ptr, ptr, i1, i1 }
%ks.guard = type { i64 }
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
declare float @llvm.trunc.f32(float)
declare double @llvm.trunc.f64(double)
declare double @llvm.fabs.f64(double)
"#;
pub(super) const NATIVE_DECLARATIONS: &str = r#"
declare void @khan_fail(i32) noreturn
declare i32 @khan_shared_invocation_open_v1(ptr, ptr, ptr)
declare i32 @khan_shared_invocation_close_v1(ptr)
declare i32 @khan_shared_new_v1(ptr, i32, ptr, ptr)
declare i32 @khan_shared_retain_v1(ptr, i32, ptr, ptr)
declare i32 @khan_shared_downgrade_v1(ptr, i32, ptr, ptr)
declare i32 @khan_shared_weak_empty_v1(ptr, i32, ptr)
declare i32 @khan_shared_weak_retain_v1(ptr, i32, ptr, ptr)
declare i32 @khan_shared_upgrade_v1(ptr, i32, ptr, i32, ptr)
declare i32 @khan_shared_unwrap_v1(ptr, i32, ptr, i32, ptr, ptr)
declare i32 @khan_shared_payload_v1(ptr, i32, ptr, ptr)
declare i32 @khan_shared_release_v1(ptr, i32, ptr)
declare i32 @khan_shared_drop_value_v1(ptr, i32, ptr, ptr)
declare i64 @khan_octets_new_v1(i32, ptr, i64)
declare i64 @khan_octets_view_len_v1(i64, i32)
declare i64 @khan_octets_view_byte_v1(i64, i32, i64)
declare i64 @khan_octets_view_scalars_v1(i64)
declare i64 @khan_octets_view_scalar_v1(i64, i64)
declare i64 @khan_octets_convert_v1(i64, i32)
declare i64 @khan_octets_view_copy_v1(i64, i32, i64, i64)
declare void @khan_octets_view_print_v1(i64)
declare i64 @khan_octets_view_begin_v1(i64, i32, i64, i64)
declare void @khan_octets_view_end_v1(i64)
declare void @khan_print_i64(i64, i8 zeroext)
declare void @khan_print_i32(i32, i8 zeroext)
declare void @khan_print_bool(i8 zeroext, i8 zeroext)
declare void @khan_print_f32(float, i8 zeroext)
declare void @khan_print_f64(double, i8 zeroext)
declare i64 @khan_buffer_new(i64)
declare i64 @khan_buffer_move(i64)
declare i64 @khan_buffer_len(i64)
declare i64 @khan_buffer_get(i64, i64)
declare void @khan_buffer_set(i64, i64, i64)
declare void @khan_buffer_drop(i64, i8 zeroext)
"#;

pub(super) fn bytes(text: &mut String, name: &str, value: &[u8]) {
    write!(
        text,
        "@{name} = private constant [{} x i8] c\"",
        value.len()
    )
    .unwrap();
    for b in value {
        write!(text, "\\{b:02X}").unwrap();
    }
    text.push_str("\"\n");
}
#[derive(Clone)]
struct Visit {
    row: usize,
    offset: u64,
    guards: Vec<(u64, usize)>,
}
fn walk(
    plan: &Plan,
    row: usize,
    offset: u64,
    guards: &[(u64, usize)],
    out: &mut Vec<Visit>,
    depth: usize,
) -> Result<(), Diagnostic> {
    if depth > 256 || out.len() > 262144 {
        return Err(error("shared physical occurrence budget exhausted"));
    }
    match &plan.definitions[row] {
        D::Record { fields, .. } => {
            for (i, f) in fields.iter().enumerate().rev() {
                walk(
                    plan,
                    f.ty,
                    offset + plan.layouts[row].fields[i],
                    guards,
                    out,
                    depth + 1,
                )?;
            }
        }
        _ if !plan.layouts[row].arms.is_empty() => {
            out.push(Visit {
                row,
                offset,
                guards: guards.to_vec(),
            });
            for (a, fields) in plan.layouts[row].arms.iter().enumerate() {
                let mut guards = guards.to_vec();
                guards.push((offset, a));
                for (child, field_offset) in fields.iter().rev() {
                    walk(plan, *child, offset + field_offset, &guards, out, depth + 1)?;
                }
            }
        }
        D::Primitive(Type::Bool)
        | D::Primitive(Type::BufferI64)
        | D::OwnedText
        | D::OwnedBytes
        | D::LocalShared { .. }
        | D::LocalWeak { .. }
        | D::AtomicShared { .. }
        | D::AtomicWeak { .. } => out.push(Visit {
            row,
            offset,
            guards: guards.to_vec(),
        }),
        _ => {}
    }
    Ok(())
}
pub(super) fn admit(plan: &Plan) -> Result<(), Diagnostic> {
    for row in 0..plan.types.len() {
        walk(plan, row, 0, &[], &mut Vec::new(), 0)?;
    }
    Ok(())
}
fn row_identity(plan: &Plan, row: usize, checked: bool) -> Result<Vec<u8>, Diagnostic> {
    if checked {
        return super::checked::physical_row(plan, row);
    }
    Ok(format!(
        "row={row}\n{:?}\n{:?}",
        plan.definitions[row],
        plan.context
            .hash_of(plan.types[row])
            .map_err(|e| error(format!("row identity: {e:?}")))?
    )
    .into_bytes())
}
pub(super) fn emit(plan: &Plan, text: &mut String, checked: bool) -> Result<(), Diagnostic> {
    text.push_str(TYPES);
    if checked {
        super::super::emit_checked_declarations(text, plan.checked_namespace())?;
    } else {
        text.push_str(NATIVE_DECLARATIONS);
    }
    bytes(text, "ks.triple", plan.triple.as_bytes());
    bytes(text, "ks.layout", plan.data_layout.as_bytes());
    let artifact_identity = if plan.wasm_target.is_some() {
        super::checked::wasm_physical_identity(plan)?
    } else if checked {
        super::checked::physical_identity(plan)?
    } else {
        plan.identity.clone()
    };
    bytes(text, "ks.identity", &artifact_identity);
    for row in 0..plan.types.len() {
        let identity = row_identity(plan, row, checked)?;
        bytes(text, &format!("ks.identity.{row}"), &identity);
        let l = &plan.layouts[row];
        writeln!(text,"define private i32 @ks.move.{row}(i32 %row, ptr %src, ptr %dst, ptr %state) {{\nentry:\n  %ok = icmp eq i32 %row, {row}\n  br i1 %ok, label %move, label %bad\nmove:\n  call void @llvm.memcpy.p0.p0.i64(ptr align {} %dst, ptr align {} %src, i64 {}, i1 false)\n  ret i32 0\nbad:\n  ret i32 126\n}}",l.align,l.align,l.size).unwrap();
        writeln!(text,"define private i32 @ks.outcome.{row}(i32 %row, i32 %tag, ptr %strong, ptr %payload, ptr %dst, ptr %state) {{\nentry:").unwrap();
        if plan.kinds[row] >= 3 {
            writeln!(text,"  %rowok = icmp eq i32 %row, {row}\n  %tagok = icmp ult i32 %tag, 2\n  %ok = and i1 %rowok, %tagok\n  br i1 %ok, label %dispatch, label %bad\ndispatch:\n  %arm = getelementptr i8, ptr %dst, i64 {}\n  switch i32 %tag, label %bad [ i32 0, label %a0 i32 1, label %a1 ]\na0:",l.arm_offset).unwrap();
            if plan.kinds[row] == 3 {
                text.push_str("  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %arm, ptr align 8 %strong, i64 24, i1 false)\n");
            } else {
                let payload = plan.groups[plan.row_groups[row] as usize][0] as usize;
                writeln!(text,"  %moved = call i32 @ks.move.{payload}(i32 {payload}, ptr %payload, ptr %arm, ptr %state)\n  %moveok = icmp eq i32 %moved, 0\n  br i1 %moveok, label %publish, label %bad").unwrap();
            }
            if plan.kinds[row] == 3 {
                text.push_str("  br label %publish\n");
            }
            text.push_str("a1:\n");
            if plan.kinds[row] == 4 {
                text.push_str("  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %arm, ptr align 8 %strong, i64 24, i1 false)\n");
            }
            text.push_str(
                "  br label %publish\npublish:\n  store i32 %tag, ptr %dst, align 4\n  ret i32 0\n",
            );
        } else {
            text.push_str("  br label %bad\n");
        }
        text.push_str("bad:\n  ret i32 126\n}\n");
        let mut visits = Vec::new();
        walk(plan, row, 0, &[], &mut visits, 0)?;
        writeln!(text,"define private i32 @ks.drop.{row}(i32 %row, ptr %payload, ptr %frame, ptr %action) {{\nentry:\n  %rowok = icmp eq i32 %row, {row}\n  br i1 %rowok, label %dispatch, label %bad\ndispatch:\n  %cursor = load i64, ptr %frame, align 8\n  switch i64 %cursor, label %bad [").unwrap();
        for i in 0..=visits.len() {
            writeln!(text, "    i64 {i}, label %s{i}").unwrap();
        }
        text.push_str("  ]\n");
        for (i, v) in visits.iter().enumerate() {
            writeln!(text, "s{i}:").unwrap();
            for (j, (offset, arm)) in v.guards.iter().enumerate() {
                writeln!(text,"  %g{i}_{j} = getelementptr i8, ptr %payload, i64 {offset}\n  %t{i}_{j} = load i32, ptr %g{i}_{j}, align 4\n  %c{i}_{j} = icmp eq i32 %t{i}_{j}, {arm}\n  br i1 %c{i}_{j}, label %s{i}g{j}, label %s{}\ns{i}g{j}:",i+1).unwrap();
            }
            writeln!(
                text,
                "  %p{i} = getelementptr i8, ptr %payload, i64 {}",
                v.offset
            )
            .unwrap();
            match &plan.definitions[v.row] {
                D::Primitive(Type::Bool) => {
                    writeln!(text,"  %b{i} = load i8, ptr %p{i}, align 1\n  %valid{i} = icmp ult i8 %b{i}, 2\n  br i1 %valid{i}, label %s{}, label %bad",i+1).unwrap();
                }
                _ if !plan.layouts[v.row].arms.is_empty() => {
                    writeln!(text,"  %tag{i} = load i32, ptr %p{i}, align 4\n  %valid{i} = icmp ult i32 %tag{i}, {}\n  br i1 %valid{i}, label %s{}, label %bad",plan.layouts[v.row].arms.len(),i+1).unwrap();
                }
                d => {
                    writeln!(text,"  call void @llvm.memset.p0.i64(ptr align 8 %action, i8 0, i64 48, i1 false)\n  store i64 {}, ptr %frame, align 8",i+1).unwrap();
                    if matches!(
                        d,
                        D::Primitive(Type::BufferI64) | D::OwnedText | D::OwnedBytes
                    ) {
                        let (opcode, kind) = match d {
                            D::Primitive(Type::BufferI64) => (3, 0),
                            D::OwnedText => (2, 1),
                            _ => (2, 2),
                        };
                        writeln!(text,"  store i32 {opcode}, ptr %action, align 4\n  %token{i} = load i64, ptr %p{i}, align {}\n  %octet{i} = getelementptr i8, ptr %action, i64 32\n  store i64 %token{i}, ptr %octet{i}, align 8\n  %kind{i} = getelementptr i8, ptr %action, i64 40\n  store i32 {kind}, ptr %kind{i}, align 4",plan.layouts[v.row].align).unwrap();
                    } else {
                        writeln!(text,"  store i32 1, ptr %action, align 4\n  %row{i} = getelementptr i8, ptr %action, i64 4\n  store i32 {}, ptr %row{i}, align 4\n  %handle{i} = getelementptr i8, ptr %action, i64 8\n  call void @llvm.memcpy.p0.p0.i64(ptr align 8 %handle{i}, ptr align 8 %p{i}, i64 24, i1 false)",v.row).unwrap();
                    }
                    text.push_str("  ret i32 0\n");
                }
            }
            if checked && text.len() > 64 * 1024 * 1024 {
                return Err(error("checked shared glue output budget exhausted"));
            }
        }
        writeln!(
            text,
            "s{}:\n  store i32 0, ptr %action, align 4\n  ret i32 0\nbad:\n  ret i32 126\n}}",
            visits.len()
        )
        .unwrap();
        if checked && text.len() > 64 * 1024 * 1024 {
            return Err(error("checked shared glue output budget exhausted"));
        }
    }
    writeln!(
        text,
        "@ks.rows = private constant [{} x %ks.row] [",
        plan.types.len()
    )
    .unwrap();
    for (row, l) in plan.layouts.iter().enumerate() {
        let identity = row_identity(plan, row, checked)?;
        writeln!(text,"  %ks.row {{ i64 {}, i64 {}, i64 0, i64 1, i64 8, i64 8, i32 {}, i32 {}, ptr @ks.move.{row}, ptr @ks.outcome.{row}, ptr @ks.drop.{row}, ptr @ks.identity.{row}, i64 {} }}{}",l.size,l.align,plan.kinds[row],plan.row_groups[row],identity.len(),if row+1==plan.types.len(){""}else{","}).unwrap();
    }
    text.push_str("]\n");
    writeln!(
        text,
        "@ks.groups = private constant [{} x %ks.group] [",
        plan.groups.len()
    )
    .unwrap();
    for (i, g) in plan.groups.iter().enumerate() {
        writeln!(
            text,
            "  %ks.group {{ {} }}{}",
            g.iter()
                .map(|v| format!("i32 {v}"))
                .collect::<Vec<_>>()
                .join(", "),
            if i + 1 == plan.groups.len() { "" } else { "," }
        )
        .unwrap();
    }
    text.push_str("]\n");
    writeln!(text,"@ks.artifact = private constant %ks.artifact {{ i32 {}, i32 {}, i32 {}, i32 {}, ptr @ks.triple, i64 {}, ptr @ks.layout, i64 {}, ptr @ks.identity, i64 {}, ptr @ks.rows, i64 {}, ptr @ks.groups, i64 {}, i64 1, i64 1, i64 1 }}\n@ks.limits = private constant [4 x i64] [i64 65536, i64 268435456, i64 67108864, i64 16777216]",super::super::SHARED_ARTIFACT_VERSION,plan.pointer_bits,u32::from(plan.little),plan.pointer_bits,plan.triple.len(),plan.data_layout.len(),artifact_identity.len(),plan.types.len(),plan.groups.len()).unwrap();
    if checked {
        // This is a closed compiler-owned helper template, never source text.
        text.push_str(
            &super::checked::VIEW_HELPERS.replace("CHECKED_NAMESPACE", plan.checked_namespace()),
        );
    } else {
        text.push_str(VIEW_HELPERS);
    }
    if checked && text.len() > 64 * 1024 * 1024 {
        return Err(error("checked shared glue output budget exhausted"));
    }
    Ok(())
}
const VIEW_HELPERS: &str = r#"
define private void @ks.check(i32 %status) {
entry:
  %bad = icmp ne i32 %status, 0
  br i1 %bad, label %fail, label %done
fail:
  call void @khan_fail(i32 %status)
  unreachable
done:
  ret void
}
define private void @ks.view.retain(ptr %guard) {
entry:
  %n = load i64, ptr %guard, align 8
  %bad = icmp eq i64 %n, 9223372036854775807
  br i1 %bad, label %fail, label %done
fail:
  call void @khan_fail(i32 125)
  unreachable
done:
  %next = add i64 %n, 1
  store i64 %next, ptr %guard, align 8
  ret void
}
define private void @ks.view.end(ptr %ctx, ptr %guard) {
entry:
  %n = load i64, ptr %guard, align 8
  %bad = icmp eq i64 %n, 0
  br i1 %bad, label %fail, label %release
fail:
  call void @khan_fail(i32 125)
  unreachable
release:
  %next = sub i64 %n, 1
  store i64 %next, ptr %guard, align 8
  ret void
}
"#;
