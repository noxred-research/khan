use super::*;

pub(super) fn mask_count(plan: &Plan, row: usize) -> Result<usize, Diagnostic> {
    fn count(plan: &Plan, row: usize, depth: usize) -> Result<usize, Diagnostic> {
        if depth > 256 {
            return Err(error("ordinary ownership depth exhausted"));
        }
        let value = match &plan.definitions[row] {
            D::Primitive(Type::BufferI64)
            | D::OwnedText
            | D::OwnedBytes
            | D::LocalShared { .. }
            | D::LocalWeak { .. }
            | D::AtomicShared { .. }
            | D::AtomicWeak { .. } => 1,
            D::Record { fields, .. } => fields.iter().try_fold(0usize, |n, f| {
                n.checked_add(count(plan, f.ty, depth + 1)?)
                    .ok_or_else(|| error("ordinary ownership occurrence overflow"))
            })?,
            _ => plan.layouts[row]
                .arms
                .iter()
                .flatten()
                .try_fold(0usize, |n, (child, _)| {
                    n.checked_add(count(plan, *child, depth + 1)?)
                        .ok_or_else(|| error("ordinary ownership occurrence overflow"))
                })?,
        };
        if value > 262144 {
            return Err(error("ordinary ownership occurrence budget exhausted"));
        }
        Ok(value)
    }
    count(plan, row, 0)
}
pub(super) fn mask_path(plan: &Plan, ty: Type, path: &[usize]) -> Result<usize, Diagnostic> {
    let mut offset = 0usize;
    let mut row = plan.row(ty);
    for field in path {
        let D::Record { fields, .. } = &plan.definitions[row] else {
            return Err(error("ordinary mask path is not record"));
        };
        for f in &fields[..*field] {
            offset += mask_count(plan, f.ty)?;
        }
        row = fields[*field].ty;
    }
    Ok(offset)
}
pub(super) fn arm_mask(plan: &Plan, row: usize, arm: usize) -> Result<usize, Diagnostic> {
    plan.layouts[row].arms[..arm]
        .iter()
        .flatten()
        .try_fold(0usize, |n, (child, _)| Ok(n + mask_count(plan, *child)?))
}
#[derive(Clone)]
struct Leaf {
    row: usize,
    offset: u64,
    mask: usize,
    guards: Vec<(u64, usize)>,
}
fn leaves(
    plan: &Plan,
    row: usize,
    offset: u64,
    mask: usize,
    guards: &[(u64, usize)],
    out: &mut Vec<Leaf>,
) -> Result<(), Diagnostic> {
    match &plan.definitions[row] {
        D::Primitive(Type::BufferI64)
        | D::OwnedText
        | D::OwnedBytes
        | D::LocalShared { .. }
        | D::LocalWeak { .. }
        | D::AtomicShared { .. }
        | D::AtomicWeak { .. } => out.push(Leaf {
            row,
            offset,
            mask,
            guards: guards.to_vec(),
        }),
        D::Record { fields, .. } => {
            let mut m = mask;
            let mut children = Vec::new();
            for (i, f) in fields.iter().enumerate() {
                children.push((f.ty, offset + plan.layouts[row].fields[i], m));
                m += mask_count(plan, f.ty)?;
            }
            for (child, offset, mask) in children.into_iter().rev() {
                leaves(plan, child, offset, mask, guards, out)?;
            }
        }
        _ => {
            let mut m = mask;
            for (a, fields) in plan.layouts[row].arms.iter().enumerate() {
                let mut g = guards.to_vec();
                g.push((offset, a));
                let mut children = Vec::new();
                for (child, o) in fields {
                    children.push((*child, offset + o, m));
                    m += mask_count(plan, *child)?;
                }
                for (child, offset, mask) in children.into_iter().rev() {
                    leaves(plan, child, offset, mask, &g, out)?;
                }
            }
        }
    }
    if out.len() > 262144 {
        return Err(error("ordinary drop occurrence budget exhausted"));
    }
    Ok(())
}
pub(super) fn admit_drop(plan: &Plan) -> Result<(), Diagnostic> {
    for row in 0..plan.types.len() {
        leaves(plan, row, 0, 0, &[], &mut Vec::new())?;
    }
    Ok(())
}
pub(super) fn emit_ordinary_drop(
    plan: &Plan,
    text: &mut String,
    checked: bool,
) -> Result<(), Diagnostic> {
    let namespace = plan.checked_namespace();
    text.push_str("define private void @ks.ordinary.drop(ptr %ctx, i32 %row, ptr %data, ptr %mask, ptr %frame) {\nentry:\n  %value = alloca %ks.span\n  %scratch = alloca %ks.span\n  %scratchp = getelementptr %ks.span, ptr %scratch, i32 0, i32 0\n  store ptr %frame, ptr %scratchp\n  %scratchbytes = getelementptr %ks.span, ptr %scratch, i32 0, i32 1\n  store i64 8, ptr %scratchbytes\n  switch i32 %row, label %bad [\n");
    for row in 0..plan.types.len() {
        writeln!(text, "    i32 {row}, label %r{row}").unwrap();
    }
    text.push_str("  ]\n");
    for row in 0..plan.types.len() {
        let mut list = Vec::new();
        leaves(plan, row, 0, 0, &[], &mut list)?;
        writeln!(text, "r{row}:\n  br label %r{row}s0").unwrap();
        for (i, leaf) in list.iter().enumerate() {
            writeln!(text, "r{row}s{i}:").unwrap();
            if checked && text.len() > 64 * 1024 * 1024 {
                return Err(error("checked ordinary drop output budget exhausted"));
            }
            for (g, (offset, tag)) in leaf.guards.iter().enumerate() {
                writeln!(text,"  %r{row}g{i}_{g} = getelementptr i8, ptr %data, i64 {offset}\n  %r{row}t{i}_{g} = load i32, ptr %r{row}g{i}_{g}, align 4\n  %r{row}c{i}_{g} = icmp eq i32 %r{row}t{i}_{g}, {tag}\n  br i1 %r{row}c{i}_{g}, label %r{row}s{i}g{g}, label %r{row}s{}\nr{row}s{i}g{g}:",i+1).unwrap();
            }
            writeln!(text,"  %r{row}m{i} = getelementptr i8, ptr %mask, i64 {}\n  %r{row}live{i} = load i8, ptr %r{row}m{i}\n  %r{row}has{i} = icmp ne i8 %r{row}live{i}, 0\n  br i1 %r{row}has{i}, label %r{row}drop{i}, label %r{row}s{}\nr{row}drop{i}:\n  store i8 0, ptr %r{row}m{i}\n  %r{row}data{i} = getelementptr i8, ptr %data, i64 {}",leaf.mask,i+1,leaf.offset).unwrap();
            if matches!(plan.definitions[leaf.row], D::Primitive(Type::BufferI64)) {
                let callback = if checked {
                    format!("@{namespace}buffer_drop(ptr %ctx, ")
                } else {
                    "@khan_buffer_drop(".to_owned()
                };
                writeln!(text,"  %r{row}buffer{i} = load i64, ptr %r{row}data{i}, align {}\n  call void {callback}i64 %r{row}buffer{i}, i8 zeroext 0)",plan.layouts[leaf.row].align).unwrap();
                if checked {
                    writeln!(
                        text,
                        "  %r{row}status{i} = call i32 @{namespace}status(ptr %ctx)"
                    )
                    .unwrap();
                }
            } else {
                let callback = if checked {
                    format!("{namespace}shared_drop_value_v1")
                } else {
                    "khan_shared_drop_value_v1".to_owned()
                };
                writeln!(text,"  %r{row}vp{i} = getelementptr %ks.span, ptr %value, i32 0, i32 0\n  store ptr %r{row}data{i}, ptr %r{row}vp{i}\n  %r{row}vb{i} = getelementptr %ks.span, ptr %value, i32 0, i32 1\n  store i64 {}, ptr %r{row}vb{i}\n  store i64 0, ptr %frame, align 8\n  %r{row}status{i} = call i32 @{callback}(ptr %ctx, i32 {}, ptr %value, ptr %scratch)",plan.layouts[leaf.row].size,leaf.row).unwrap();
                if !checked {
                    writeln!(text, "  call void @ks.check(i32 %r{row}status{i})").unwrap();
                }
            }
            if checked {
                writeln!(text, "  %r{row}failed{i} = icmp ne i32 %r{row}status{i}, 0\n  br i1 %r{row}failed{i}, label %done, label %r{row}s{}", i + 1).unwrap();
                continue;
            }
            writeln!(text, "  br label %r{row}s{}", i + 1).unwrap();
        }
        writeln!(text, "r{row}s{}:\n  ret void", list.len()).unwrap();
    }
    if checked {
        writeln!(text, "bad:\n  call void @{namespace}fail(ptr %ctx, i32 125, i32 0, i32 0)\n  br label %done\ndone:\n  ret void\n}}").unwrap();
    } else {
        text.push_str("bad:\n  call void @khan_fail(i32 125)\n  unreachable\n}\n");
    }
    Ok(())
}
impl SourceEmitter<'_> {
    pub(super) fn set_view(
        &mut self,
        output: Value,
        data: &str,
        guard: &str,
        mask: &str,
        retain: bool,
    ) -> Result<(), Diagnostic> {
        self.set_view_flags(output, data, guard, mask, retain, ["false", "false"])
    }
    pub(super) fn set_view_flags(
        &mut self,
        output: Value,
        data: &str,
        guard: &str,
        mask: &str,
        retain: bool,
        local: [&str; 2],
    ) -> Result<(), Diagnostic> {
        if retain {
            self.view_retain(guard);
        }
        for (index, value) in [(0, data), (1, guard), (2, mask)] {
            let p = self.temp();
            self.e.line(format!(
                "{p} = getelementptr %ks.view, ptr %w{}, i32 0, i32 {index}",
                output.id.0
            ));
            self.e.line(format!("store ptr {value}, ptr {p}"));
        }
        for (index, value) in local.iter().enumerate() {
            let p = self.temp();
            self.e.line(format!(
                "{p} = getelementptr %ks.view, ptr %w{}, i32 0, i32 {}",
                output.id.0,
                index + 3
            ));
            self.e.line(format!("store i1 {value}, ptr {p}"));
        }
        self.active(output, true);
        Ok(())
    }
    pub(super) fn view_flags(&mut self, value: Value) -> [String; 2] {
        if !self.views.contains(&value.id.0) {
            return ["false".into(), "false".into()];
        }
        std::array::from_fn(|i| {
            let p = self.temp();
            self.e.line(format!(
                "{p} = getelementptr %ks.view, ptr %w{}, i32 0, i32 {}",
                value.id.0,
                i + 3
            ));
            self.load("i1", &p, 1)
        })
    }
    pub(super) fn copy_view(&mut self, dst: &str, src: &str) {
        let value = self.load("%ks.view", src, 1);
        self.e
            .line(format!("store %ks.view {value}, ptr {dst}, align 1"));
    }
    pub(super) fn return_view(&mut self, index: usize, value: Value) -> Result<(), Diagnostic> {
        let data = self.data(value);
        let mask = self.mask(value);
        let guard = self.guard(value);
        let local = self.view_flags(value);
        for (part, (flag, source, destination, bytes, align)) in [
            (
                &local[0],
                &data,
                format!("%outstorage{index}"),
                self.plan.layout(data_sort(value.ty)?).size,
                self.plan.layout(data_sort(value.ty)?).align,
            ),
            (
                &local[1],
                &mask,
                format!("%outmask{index}"),
                mask_count(self.plan, self.plan.row(data_sort(value.ty)?))? as u64,
                1,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let copy = self.e.label_id();
            let keep = self.e.label_id();
            let done = self.e.label_id();
            self.e
                .line(format!("br i1 {flag}, label %{copy}, label %{keep}"));
            self.e.at(copy.clone());
            self.copy(&destination, source, bytes, align);
            self.e.line(format!("br label %{done}"));
            self.e.at(keep.clone());
            self.e.line(format!("br label %{done}"));
            self.e.at(done);
            let pointer = self.temp();
            self.e.line(format!(
                "{pointer} = phi ptr [ {destination}, %{copy} ], [ {source}, %{keep} ]"
            ));
            let p = self.temp();
            self.e.line(format!(
                "{p} = getelementptr %ks.view, ptr %out{index}, i32 0, i32 {}",
                if part == 0 { 0 } else { 2 }
            ));
            self.e.line(format!("store ptr {pointer}, ptr {p}"));
        }
        let p = self.temp();
        self.e.line(format!(
            "{p} = getelementptr %ks.view, ptr %out{index}, i32 0, i32 1"
        ));
        self.e.line(format!("store ptr {guard}, ptr {p}"));
        for (part, flag) in local.iter().enumerate() {
            let p = self.temp();
            self.e.line(format!(
                "{p} = getelementptr %ks.view, ptr %out{index}, i32 0, i32 {}",
                part + 3
            ));
            self.e.line(format!("store i1 {flag}, ptr {p}"));
        }
        Ok(())
    }
    pub(super) fn borrow(
        &mut self,
        output: Value,
        input: Value,
        path: &[usize],
    ) -> Result<(), Diagnostic> {
        let (_, offset) = self.plan.path(data_sort(input.ty)?, path)?;
        let base = self.data(input);
        let data = self.gep(&base, offset);
        let mask = self.mask(input);
        let mask = self.gep(
            &mask,
            mask_path(self.plan, data_sort(input.ty)?, path)? as u64,
        );
        let guard = self.guard(input);
        let local = self.view_flags(input);
        self.set_view_flags(output, &data, &guard, &mask, true, [&local[0], &local[1]])
    }
    pub(super) fn transfer(&mut self, output: Value, input: Value) -> Result<(), Diagnostic> {
        if self.views.contains(&output.id.0) {
            self.copy_view(&format!("%w{}", output.id.0), &format!("%w{}", input.id.0));
            self.active(output, true);
        } else {
            let data = self.data(input);
            let mask = self.mask(input);
            let l = self.plan.layout(data_sort(output.ty)?);
            self.copy(&format!("%s{}", output.id.0), &data, l.size, l.align);
            self.copy(
                &format!("%m{}", output.id.0),
                &mask,
                mask_count(self.plan, self.plan.row(data_sort(output.ty)?))? as u64,
                1,
            );
            self.active(output, true);
        }
        self.consume(input)?;
        Ok(())
    }
    pub(super) fn drop_value(&mut self, input: Value, conditional: bool) -> Result<(), Diagnostic> {
        let end = self.e.label_id();
        if conditional {
            let active = self.load("i1", &format!("%a{}", input.id.0), 1);
            let drop = self.e.label_id();
            self.e
                .line(format!("br i1 {active}, label %{drop}, label %{end}"));
            self.e.at(drop);
        }
        if self.views.contains(&input.id.0) {
            let guard = self.guard(input);
            if self.e.checked {
                self.status(format!(
                    "call i32 @ks.view.end(ptr %ctx, ptr {guard}, i32 {}, i32 {})",
                    self.e.span.start, self.e.span.end
                ));
            } else {
                self.e
                    .line(format!("call void @ks.view.end(ptr %ctx, ptr {guard})"));
            }
        } else {
            let data = self.data(input);
            let mask = self.mask(input);
            self.e.line(format!(
                "call void @ks.ordinary.drop(ptr %ctx, i32 {}, ptr {data}, ptr {mask}, ptr %frame)",
                self.plan.row(data_sort(input.ty)?)
            ));
            self.e.check_status();
        }
        self.consume(input)?;
        if conditional {
            self.e.line(format!("br label %{end}"));
            self.e.at(end);
        }
        Ok(())
    }
    pub(super) fn construct_record(
        &mut self,
        output: Value,
        fields: &[Value],
    ) -> Result<(), Diagnostic> {
        let row = self.plan.row(data_sort(output.ty)?);
        let mut mask_offset = 0;
        for (i, field) in fields.iter().enumerate() {
            let data = self.data(*field);
            let destination = self.gep(
                &format!("%s{}", output.id.0),
                self.plan.layouts[row].fields[i],
            );
            let l = self.plan.layout(data_sort(field.ty)?);
            self.copy(&destination, &data, l.size, l.align);
            let src = self.mask(*field);
            let dst = self.gep(&format!("%m{}", output.id.0), mask_offset as u64);
            let n = mask_count(self.plan, self.plan.row(data_sort(field.ty)?))?;
            self.copy(&dst, &src, n as u64, 1);
            mask_offset += n;
            self.consume(*field)?;
        }
        self.active(output, true);
        Ok(())
    }
    pub(super) fn field_take(
        &mut self,
        parent: Value,
        next: Value,
        output: Value,
        path: &[usize],
    ) -> Result<(), Diagnostic> {
        self.transfer(next, parent)?;
        let (_, offset) = self.plan.path(data_sort(parent.ty)?, path)?;
        let base = self.data(next);
        let source = self.gep(&base, offset);
        let l = self.plan.layout(data_sort(output.ty)?);
        self.copy(&format!("%s{}", output.id.0), &source, l.size, l.align);
        let mask_offset = mask_path(self.plan, data_sort(parent.ty)?, path)?;
        let base = self.mask(next);
        let source = self.gep(&base, mask_offset as u64);
        let n = mask_count(self.plan, self.plan.row(data_sort(output.ty)?))?;
        self.copy(&format!("%m{}", output.id.0), &source, n as u64, 1);
        self.fill(&source, 0, n);
        self.active(output, true);
        Ok(())
    }
    pub(super) fn field_install(
        &mut self,
        parent: Value,
        next: Value,
        incoming: Value,
        path: &[usize],
        replace: bool,
    ) -> Result<(), Diagnostic> {
        self.transfer(next, parent)?;
        let (_, offset) = self.plan.path(data_sort(next.ty)?, path)?;
        let base = self.data(next);
        let dst = self.gep(&base, offset);
        let mask = self.mask(next);
        let mask = self.gep(
            &mask,
            mask_path(self.plan, data_sort(next.ty)?, path)? as u64,
        );
        if replace {
            self.e.line(format!(
                "call void @ks.ordinary.drop(ptr %ctx, i32 {}, ptr {dst}, ptr {mask}, ptr %frame)",
                self.plan.row(data_sort(incoming.ty)?)
            ));
        }
        let source = self.data(incoming);
        let l = self.plan.layout(data_sort(incoming.ty)?);
        self.copy(&dst, &source, l.size, l.align);
        let srcmask = self.mask(incoming);
        self.copy(
            &mask,
            &srcmask,
            mask_count(self.plan, self.plan.row(data_sort(incoming.ty)?))? as u64,
            1,
        );
        self.consume(incoming)?;
        Ok(())
    }
}
