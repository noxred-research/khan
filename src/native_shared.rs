//! Original-source sharing backend with standalone and recoverable checked routes.
use super::{Emitter, Operand, SHARED_NATIVE_ABI_ID};
use crate::ast::{Literal, ParameterMode, Type};
use crate::kir::{Function, InstructionKind as I, Terminator, Value, VerifiedProgram};
use crate::native::data_sort;
use crate::source::{Diagnostic, Span};
use crate::type_context::TypeDefinition as D;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
#[path = "native_shared_glue.rs"]
mod glue;
#[path = "native_shared_instructions.rs"]
mod instructions;
#[path = "native_shared_layout.rs"]
mod layout;
#[path = "native_shared_values.rs"]
mod values;
use layout::Plan;
#[path = "native_shared_checked.rs"]
mod checked;
#[path = "native_shared_wasm.rs"]
pub(super) mod wasm;
pub(super) use checked::{admit_checked, checked_contract, emit_checked};

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("B008", message, Span::default())
}
fn owning(plan: &Plan, ty: Type) -> bool {
    !plan
        .context
        .capabilities_of(ty)
        .expect("verified ground type")
        .copy
}
fn function_symbol(name: &str) -> String {
    format!("{}s", super::symbol(name))
}
fn engine() -> Emitter {
    Emitter {
        text: String::new(),
        next: 0,
        label: "entry".into(),
        checked: false,
        checked_namespace: "khan_jit_",
        failure_target: None,
        result: "void".into(),
        span: Span::default(),
        debug_location: None,
    }
}

pub(super) fn emit(program: &VerifiedProgram, entry: Option<&str>) -> Result<String, Diagnostic> {
    super::reject_cpu_verified(program)?;
    if !program.program().profile.is_shared() {
        return Err(error(
            "shared emitter requires original shared source profile",
        ));
    }
    crate::kir::reject_foreign_calls(program, None, "private shared native")?;
    let entry = entry.ok_or_else(|| {
        error("source sharing requires standalone entry; public/library emission remains closed")
    })?;
    let main = program
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .ok_or_else(|| error("unknown shared source entry"))?;
    if !main.inputs.is_empty() || main.result_loans.iter().any(Option::is_some) {
        return Err(error(
            "shared source entry requires no arguments and no borrowed results",
        ));
    }
    let plan = Plan::build(program)?;
    let mut text = format!(
        "; private {SHARED_NATIVE_ABI_ID}; target qualification remains separate\ntarget triple = \"{}\"\ntarget datalayout = \"{}\"\n",
        plan.triple, plan.data_layout
    );
    glue::emit(&plan, &mut text, false)?;
    values::emit_ordinary_drop(&plan, &mut text, false)?;
    for function in &program.program().functions {
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let I::OctetLiteral { output, data } = &instruction.kind {
                    glue::bytes(
                        &mut text,
                        &format!(
                            "ks.literal.{}.{}",
                            super::symbol(&function.name).trim_start_matches('@'),
                            output.id.0
                        ),
                        data.bytes(),
                    );
                }
            }
        }
        let mut emitter = SourceEmitter::new(program, &plan, function)?;
        emitter.emit()?;
        text.push_str(&emitter.e.text);
        if text.len() > 64 * 1024 * 1024 {
            return Err(error("shared native LLVM output budget exhausted"));
        }
    }
    let mut e = engine();
    e.text.push_str("define i32 @main() {\nentry:\n");
    e.line("%context = alloca ptr");
    for (i, ty) in main.outputs.iter().enumerate() {
        let ty = data_sort(*ty)?;
        let l = plan.layout(ty);
        let count = values::mask_count(&plan, plan.row(ty))?;
        e.line(format!(
            "%result{i} = alloca [{} x i8], align {}",
            l.size.max(1),
            l.align
        ));
        e.line(format!(
            "%mask{i} = alloca [{} x i8], align 1",
            count.max(1)
        ));
    }
    e.line("%frame = alloca i64, align 8");
    e.line("%opened = call i32 @khan_shared_invocation_open_v1(ptr @ks.artifact, ptr @ks.limits, ptr %context)");
    e.line("call void @ks.check(i32 %opened)");
    e.line("%ctx = load ptr, ptr %context");
    let mut args = vec!["ptr %ctx".to_owned()];
    for i in 0..main.outputs.len() {
        args.push(format!("ptr %result{i}"));
        args.push(format!("ptr %mask{i}"));
        args.push(format!("ptr %result{i}"));
    }
    e.line(format!(
        "call void {}({})",
        function_symbol(entry),
        args.join(", ")
    ));
    for (i, ty) in main.outputs.iter().enumerate().rev() {
        let ty = data_sort(*ty)?;
        if owning(&plan, ty) {
            e.line(format!("call void @ks.ordinary.drop(ptr %ctx, i32 {}, ptr %result{i}, ptr %mask{i}, ptr %frame)",plan.row(ty)));
        }
    }
    e.line("%closed = call i32 @khan_shared_invocation_close_v1(ptr %ctx)");
    e.line("call void @ks.check(i32 %closed)");
    e.line("ret i32 0");
    e.text.push_str("}\n");
    text.push_str(&e.text);
    Ok(text)
}

// Checked workers have an 8 MiB stack and admit at most 16 source calls.
// Charge at most 128 KiB of explicit storage and pointer-call ABI scratch per
// source frame, then reserve another 128 KiB per frame for backend spills,
// copy lowering and glue. This leaves 4 MiB for the scalar entry wrapper,
// runtime callbacks and host unwinding. This is conservative admission, not
// a measurement or proof of LLVM's final machine stack usage. Aggregate calls
// and copy glue pass pointers; they never pass aggregate payloads by value.
const CHECKED_FRAME_STORAGE_BYTES: u64 = 128 * 1024;

enum FrameName {
    Fixed(&'static str),
    Indexed(&'static str, usize),
    Edge(&'static str, usize, usize, usize),
}

impl std::fmt::Display for FrameName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fixed(name) => f.write_str(name),
            Self::Indexed(prefix, index) => write!(f, "{prefix}{index}"),
            Self::Edge(prefix, from, to, index) => write!(f, "{prefix}{from}_{to}_{index}"),
        }
    }
}

struct FrameSlot {
    name: FrameName,
    llvm: Option<&'static str>,
    size: u64,
    align: u64,
    checked_only: bool,
}

#[derive(Default)]
struct FrameStorage {
    slots: Vec<FrameSlot>,
    abi_bytes: u64,
}

impl FrameStorage {
    fn slot(&mut self, name: FrameName, llvm: Option<&'static str>, size: u64, align: u64) {
        self.slots.push(FrameSlot {
            name,
            llvm,
            size,
            align,
            checked_only: false,
        });
    }

    fn bytes(&mut self, name: FrameName, size: u64, align: u64) {
        self.slot(name, None, size.max(1), align);
    }

    fn admit_checked(&self) -> Result<(), Diagnostic> {
        // Charge each slot's worst-case padding independently, including
        // zero-sized values, empty masks, guards, views and edge temporaries.
        let bytes = self.slots.iter().try_fold(self.abi_bytes, |bytes, slot| {
            bytes.checked_add(slot.size)?.checked_add(slot.align - 1)
        });
        if bytes.is_none_or(|bytes| bytes > CHECKED_FRAME_STORAGE_BYTES) {
            return Err(error(
                "checked shared physical frame storage budget exhausted",
            ));
        }
        Ok(())
    }

    fn emit(&self, text: &mut String, checked: bool) {
        for slot in &self.slots {
            if !slot.checked_only || checked {
                write!(text, "  {} = alloca ", slot.name).unwrap();
                match slot.llvm {
                    Some(llvm) => write!(text, "{llvm}").unwrap(),
                    None => write!(text, "[{} x i8]", slot.size).unwrap(),
                }
                writeln!(text, ", align {}", slot.align).unwrap();
            }
        }
    }

    fn pointer_call_bytes(function: &Function, plan: &Plan) -> Result<u64, Diagnostic> {
        // Each source input and output uses three pointer arguments. Count
        // even register arguments as stack scratch, plus the context pointer.
        function
            .inputs
            .len()
            .checked_add(function.outputs.len())
            .and_then(|count| count.checked_mul(3))
            .and_then(|count| count.checked_add(1))
            .and_then(|count| u64::try_from(count).ok())
            .and_then(|count| count.checked_mul(plan.abi("abi_pointer_size")))
            .ok_or_else(|| error("checked shared physical frame storage budget exhausted"))
    }
}

struct SourceEmitter<'a> {
    program: &'a VerifiedProgram,
    plan: &'a Plan,
    function: &'a Function,
    e: Emitter,
    values: BTreeMap<usize, Type>,
    views: BTreeSet<usize>,
    frame: FrameStorage,
}
impl<'a> SourceEmitter<'a> {
    fn new(
        program: &'a VerifiedProgram,
        plan: &'a Plan,
        function: &'a Function,
    ) -> Result<Self, Diagnostic> {
        let mut all = BTreeMap::new();
        let mut views = BTreeSet::new();
        let entry = function
            .blocks
            .iter()
            .find(|b| b.id == function.entry)
            .ok_or_else(|| error("missing verified entry block"))?;
        for (parameter, mode) in entry.parameters.iter().zip(&function.input_modes) {
            if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                views.insert(parameter.id.0);
            }
        }
        for block in &function.blocks {
            for v in &block.parameters {
                all.insert(v.id.0, data_sort(v.ty)?);
            }
            for instruction in &block.instructions {
                for v in instruction
                    .kind
                    .outputs()
                    .into_iter()
                    .chain(instruction.kind.operands())
                {
                    all.insert(v.id.0, data_sort(v.ty)?);
                }
                match &instruction.kind {
                    I::ViewBorrow { output, .. }
                    | I::ViewMove { output, .. }
                    | I::FieldProjectBegin { output, .. }
                    | I::SharedPayloadBorrow { output, .. }
                    | I::VariantPayloadBorrow { output, .. }
                    | I::OctetProjectBegin { output, .. }
                        if owning(plan, data_sort(output.ty)?) =>
                    {
                        views.insert(output.id.0);
                    }
                    I::Call {
                        callee, outputs, ..
                    } => {
                        let target = program
                            .program()
                            .functions
                            .iter()
                            .find(|f| f.name == *callee)
                            .ok_or_else(|| error("unknown verified callee"))?;
                        for (output, loan) in outputs.iter().zip(&target.result_loans) {
                            if loan.is_some() {
                                views.insert(output.id.0);
                            }
                        }
                    }
                    I::ForeignCall { .. } => {
                        return Err(error(
                            "foreign operations remain outside shared native contract",
                        ));
                    }
                    _ => {}
                }
            }
            for v in block.terminator.operands() {
                all.insert(v.id.0, data_sort(v.ty)?);
            }
        }
        loop {
            let mut changed = false;
            for block in &function.blocks {
                for instruction in &block.instructions {
                    if let I::OwnerFieldTake {
                        parent_in,
                        parent_out,
                        ..
                    }
                    | I::OwnerFieldInit {
                        parent_in,
                        parent_out,
                        ..
                    }
                    | I::OwnerFieldReplace {
                        parent_in,
                        parent_out,
                        ..
                    } = &instruction.kind
                        && views.contains(&parent_in.id.0)
                    {
                        changed |= views.insert(parent_out.id.0);
                    }
                }
                for edge in block.terminator.edges() {
                    let target = function
                        .blocks
                        .iter()
                        .find(|b| b.id == edge.target)
                        .expect("verified edge target");
                    for (src, dst) in edge.arguments.iter().zip(&target.parameters) {
                        if views.contains(&src.id.0) {
                            changed |= views.insert(dst.id.0);
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let bytes = all
            .values()
            .try_fold(0u64, |n, ty| {
                n.checked_add(plan.layout(*ty).size).and_then(|n| {
                    n.checked_add(values::mask_count(plan, plan.row(*ty)).ok()? as u64)
                })
            })
            .ok_or_else(|| error("shared ordinary storage budget exhausted"))?;
        if bytes > 64 * 1024 * 1024 {
            return Err(error("shared ordinary storage budget exhausted"));
        }
        let mut frame = FrameStorage::default();
        frame.slot(FrameName::Fixed("%frame"), Some("i64"), 8, 8);
        frame.slot(FrameName::Fixed("%move_state"), Some("i8"), 1, 8);
        frame.slot(
            FrameName::Fixed("%payload_out"),
            Some("ptr"),
            plan.abi("abi_pointer_size"),
            plan.abi("abi_pointer_align"),
        );
        for i in 0..2 {
            frame.slot(
                FrameName::Indexed("%span", i),
                Some("%ks.span"),
                plan.abi("abi_span_size"),
                plan.abi("abi_span_align"),
            );
        }
        for (id, ty) in &all {
            let layout = plan.layout(*ty);
            frame.bytes(FrameName::Indexed("%s", *id), layout.size, layout.align);
            frame.bytes(
                FrameName::Indexed("%m", *id),
                values::mask_count(plan, plan.row(*ty))? as u64,
                1,
            );
            frame.slot(FrameName::Indexed("%a", *id), Some("i1"), 1, 1);
            frame.slot(FrameName::Indexed("%g", *id), Some("%ks.guard"), 8, 8);
            if views.contains(id) {
                frame.slot(
                    FrameName::Indexed("%w", *id),
                    Some("%ks.view"),
                    plan.abi("abi_view_size"),
                    plan.abi("abi_view_align"),
                );
            }
        }
        // Edge temporaries make simultaneous SSA transfers safe even on loop backedges.
        let mut edge_slots = BTreeSet::new();
        let mut outgoing = 0;
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let I::Call { callee, .. } = &instruction.kind {
                    let target = program
                        .program()
                        .functions
                        .iter()
                        .find(|target| target.name == *callee)
                        .ok_or_else(|| error("unknown verified callee"))?;
                    outgoing = outgoing.max(FrameStorage::pointer_call_bytes(target, plan)?);
                }
            }
            for edge in block.terminator.edges() {
                for (i, value) in edge.arguments.iter().enumerate() {
                    let key = (block.id.0, edge.target.0, i);
                    if !edge_slots.insert(key) {
                        continue;
                    }
                    let layout = plan.layout(data_sort(value.ty)?);
                    frame.bytes(
                        FrameName::Edge("%ed", key.0, key.1, key.2),
                        layout.size,
                        layout.align,
                    );
                    frame.bytes(
                        FrameName::Edge("%em", key.0, key.1, key.2),
                        values::mask_count(plan, plan.row(data_sort(value.ty)?))? as u64,
                        1,
                    );
                    frame.slot(
                        FrameName::Edge("%ew", key.0, key.1, key.2),
                        Some("%ks.view"),
                        plan.abi("abi_view_size"),
                        plan.abi("abi_view_align"),
                    );
                }
            }
        }
        frame.slot(FrameName::Fixed("%child_entered"), Some("i1"), 1, 1);
        frame
            .slots
            .last_mut()
            .expect("child flag slot")
            .checked_only = true;
        // Runtime hooks have fixed scalar signatures. Reserve at least 256
        // bytes for their argument area, even when no source call is present.
        frame.abi_bytes = FrameStorage::pointer_call_bytes(function, plan)?
            .checked_add(outgoing.max(256))
            .ok_or_else(|| error("checked shared physical frame storage budget exhausted"))?;
        Ok(Self {
            program,
            plan,
            function,
            e: Emitter {
                checked_namespace: plan.checked_namespace(),
                ..engine()
            },
            values: all,
            views,
            frame,
        })
    }
    fn temp(&mut self) -> String {
        format!("%v{}", self.e.id())
    }
    fn gep(&mut self, base: &str, offset: u64) -> String {
        if offset == 0 {
            return base.to_owned();
        }
        let p = self.temp();
        self.e
            .line(format!("{p} = getelementptr i8, ptr {base}, i64 {offset}"));
        p
    }
    fn load(&mut self, ty: &str, pointer: &str, align: u64) -> String {
        let v = self.temp();
        self.e
            .line(format!("{v} = load {ty}, ptr {pointer}, align {align}"));
        v
    }
    fn view_component(&mut self, value: Value, index: usize) -> String {
        let p = self.temp();
        self.e.line(format!(
            "{p} = getelementptr %ks.view, ptr %w{}, i32 0, i32 {index}",
            value.id.0
        ));
        self.load("ptr", &p, 1)
    }
    fn data(&mut self, value: Value) -> String {
        if self.views.contains(&value.id.0) {
            self.view_component(value, 0)
        } else {
            format!("%s{}", value.id.0)
        }
    }
    fn mask(&mut self, value: Value) -> String {
        if self.views.contains(&value.id.0) {
            self.view_component(value, 2)
        } else {
            format!("%m{}", value.id.0)
        }
    }
    fn guard(&mut self, value: Value) -> String {
        if self.views.contains(&value.id.0) {
            self.view_component(value, 1)
        } else {
            format!("%g{}", value.id.0)
        }
    }
    fn copy(&mut self, dst: &str, src: &str, bytes: u64, align: u64) {
        if bytes != 0 {
            self.e.line(format!("call void @llvm.memcpy.p0.p0.i64(ptr align {align} {dst}, ptr align {align} {src}, i64 {bytes}, i1 false)"));
        }
    }
    fn fill(&mut self, dst: &str, byte: u8, bytes: usize) {
        if bytes != 0 {
            self.e.line(format!(
                "call void @llvm.memset.p0.i64(ptr {dst}, i8 {byte}, i64 {bytes}, i1 false)"
            ));
        }
    }
    fn active(&mut self, value: Value, active: bool) {
        self.e
            .line(format!("store i1 {active}, ptr %a{}", value.id.0));
    }
    fn initialize(&mut self, value: Value) -> Result<(), Diagnostic> {
        let n = values::mask_count(self.plan, self.plan.row(data_sort(value.ty)?))?;
        self.fill(&format!("%m{}", value.id.0), 1, n);
        self.active(value, true);
        Ok(())
    }
    fn consume(&mut self, value: Value) -> Result<(), Diagnostic> {
        if owning(self.plan, data_sort(value.ty)?) || self.views.contains(&value.id.0) {
            self.active(value, false);
        }
        Ok(())
    }
    fn callback(&self, family: &str, operation: &str) -> String {
        if self.e.checked {
            format!("@{}{family}_{operation}", self.e.checked_namespace)
        } else {
            format!("@khan_{family}_{operation}")
        }
    }
    fn callback_args(&self, arguments: String) -> String {
        if self.e.checked {
            format!("ptr %ctx, {arguments}")
        } else {
            arguments
        }
    }
    fn shared_callback(&self, operation: &str) -> String {
        self.callback("shared", &format!("{operation}_v1"))
    }
    fn octet_call(&self, result: &str, operation: &str, arguments: String) -> String {
        format!(
            "call {result} {}({})",
            self.callback("octets", &format!("{operation}_v1")),
            self.callback_args(arguments)
        )
    }
    fn ordinary_call(
        &self,
        result: &str,
        family: &str,
        operation: &str,
        arguments: String,
    ) -> String {
        format!(
            "call {result} {}({})",
            self.callback(family, operation),
            self.callback_args(arguments)
        )
    }
    fn view_retain(&mut self, guard: &str) {
        if self.e.checked {
            self.status(format!(
                "call i32 @ks.view.retain(ptr %ctx, ptr {guard}, i32 {}, i32 {})",
                self.e.span.start, self.e.span.end
            ));
        } else {
            self.e
                .line(format!("call void @ks.view.retain(ptr {guard})"));
        }
    }
    fn status(&mut self, call: String) {
        if self.e.checked {
            let status = self.temp();
            self.e.line(format!("{status} = {call}"));
            self.e.return_if_status(status);
            return;
        }
        let status = self.temp();
        self.e.line(format!("{status} = {call}"));
        self.e.line(format!("call void @ks.check(i32 {status})"));
    }
    fn span(&mut self, data: &str, bytes: u64, index: usize) -> String {
        let name = format!("%span{index}");
        let p = self.temp();
        self.e.line(format!(
            "{p} = getelementptr %ks.span, ptr {name}, i32 0, i32 0"
        ));
        self.e.line(format!("store ptr {data}, ptr {p}"));
        let p = self.temp();
        self.e.line(format!(
            "{p} = getelementptr %ks.span, ptr {name}, i32 0, i32 1"
        ));
        self.e.line(format!("store i64 {bytes}, ptr {p}"));
        name
    }
    fn scalar(&mut self, value: Value) -> Result<Operand, Diagnostic> {
        let data_type = data_sort(value.ty)?;
        let data = self.data(value);
        let ty = if data_type == Type::Bool {
            "i8"
        } else {
            super::scalar_ty(data_type)
        };
        let raw = self.load(ty, &data, self.plan.layout(data_type).align);
        Ok(if data_type == Type::Bool {
            let valid = self.e.reg(Type::Bool, format!("icmp ugt i8 {raw}, 1"));
            self.e.guard(valid, 126);
            self.e.reg(Type::Bool, format!("trunc i8 {raw} to i1"))
        } else {
            Operand {
                value: raw,
                ty: data_type,
            }
        })
    }
    fn scalar_store(&mut self, output: Value, value: Operand) -> Result<(), Diagnostic> {
        let output_type = data_sort(output.ty)?;
        let (ty, value) = if output_type == Type::Bool {
            let v = self.temp();
            self.e.line(format!("{v} = zext i1 {} to i8", value.value));
            ("i8", v)
        } else {
            (super::scalar_ty(output_type), value.value)
        };
        self.e.line(format!(
            "store {ty} {value}, ptr %s{}, align {}",
            output.id.0,
            self.plan.layout(output_type).align
        ));
        self.initialize(output)
    }
    fn emit(&mut self) -> Result<(), Diagnostic> {
        let function = self.function;
        let mut args = vec!["ptr %ctx".to_owned()];
        for i in 0..self.function.inputs.len() {
            args.extend([
                format!("ptr %arg{i}"),
                format!("ptr %argmask{i}"),
                format!("ptr %argguard{i}"),
            ]);
        }
        for i in 0..self.function.outputs.len() {
            args.extend([
                format!("ptr %out{i}"),
                format!("ptr %outmask{i}"),
                format!("ptr %outstorage{i}"),
            ]);
        }
        writeln!(
            self.e.text,
            "define {}{} {}({}) {{\nentry:",
            if self.e.checked { "" } else { "private " },
            if self.e.checked { "i32" } else { "void" },
            if self.e.checked {
                super::symbol(&self.function.name)
            } else {
                function_symbol(&self.function.name)
            },
            args.join(", ")
        )
        .unwrap();
        if self.e.checked {
            self.frame.admit_checked()?;
        }
        self.frame.emit(&mut self.e.text, self.e.checked);
        for id in self.values.keys() {
            self.e.line(format!("store i1 false, ptr %a{id}"));
            self.e.line(format!("store i64 0, ptr %g{id}, align 8"));
        }
        if self.e.checked {
            // Callers own depth reservations, including the external entry wrapper.
            // Track only an outstanding child so failed argument setup and failed
            // callees release that child once, without releasing a denied entry.
            self.e.line("store i1 false, ptr %child_entered");
        }
        let entry = function
            .blocks
            .iter()
            .find(|b| b.id == function.entry)
            .expect("verified entry");
        for (i, value) in entry.parameters.iter().enumerate() {
            if self.views.contains(&value.id.0) {
                self.set_view(
                    *value,
                    &format!("%arg{i}"),
                    &format!("%argguard{i}"),
                    &format!("%argmask{i}"),
                    false,
                )?;
            } else {
                self.copy(
                    &format!("%s{}", value.id.0),
                    &format!("%arg{i}"),
                    self.plan.layout(data_sort(value.ty)?).size,
                    self.plan.layout(data_sort(value.ty)?).align,
                );
                let n = values::mask_count(self.plan, self.plan.row(data_sort(value.ty)?))?;
                self.copy(
                    &format!("%m{}", value.id.0),
                    &format!("%argmask{i}"),
                    n as u64,
                    1,
                );
                self.active(*value, true);
            }
        }
        self.e.line(format!("br label %b{}", self.function.entry.0));
        for block in &function.blocks {
            self.e.at(format!("b{}", block.id.0));
            for instruction in &block.instructions {
                self.e.span = instruction.span;
                self.e.tick();
                let reserves_child = self.e.checked && matches!(&instruction.kind, I::Call { .. });
                if reserves_child {
                    self.e.enter();
                    self.e.line("store i1 true, ptr %child_entered");
                }
                self.instruction(&instruction.kind, instruction.span)?;
                if reserves_child {
                    self.e.line("store i1 false, ptr %child_entered");
                    self.e.leave_and_check();
                }
                if self.e.checked && self.e.text.len() > 64 * 1024 * 1024 {
                    return Err(error("checked shared function output budget exhausted"));
                }
            }
            match &block.terminator {
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. } => {
                    return Err(error(
                        "CPU failure edges have no admitted shared native contract",
                    ));
                }
                Terminator::Return(values) => {
                    for (i, value) in values.iter().enumerate() {
                        if function.result_loans[i].is_some() {
                            self.return_view(i, *value)?;
                        } else {
                            let src = self.data(*value);
                            let mask = self.mask(*value);
                            self.copy(
                                &format!("%out{i}"),
                                &src,
                                self.plan.layout(data_sort(value.ty)?).size,
                                self.plan.layout(data_sort(value.ty)?).align,
                            );
                            let n =
                                values::mask_count(self.plan, self.plan.row(data_sort(value.ty)?))?;
                            self.copy(&format!("%outmask{i}"), &mask, n as u64, 1);
                        }
                        self.consume(*value)?;
                    }
                    if self.e.checked {
                        self.e.line("ret i32 0");
                    } else {
                        self.e.line("ret void");
                    }
                }
                Terminator::Trap { span } => {
                    self.e.span = *span;
                    self.e.fail_return(12);
                }
                Terminator::Jump(edge) => {
                    self.edge(block.id.0, edge)?;
                }
                Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } => {
                    let condition = self.scalar(*condition)?;
                    let a = self.e.label_id();
                    let b = self.e.label_id();
                    self.e
                        .line(format!("br i1 {}, label %{a}, label %{b}", condition.value));
                    self.e.at(a);
                    self.edge(block.id.0, then_edge)?;
                    self.e.at(b);
                    self.edge(block.id.0, else_edge)?;
                }
                Terminator::TagSwitch { input, cases } => {
                    let p = self.data(*input);
                    let tag = self.load("i32", &p, 4);
                    let bad = self.e.label_id();
                    let labels = cases.iter().map(|_| self.e.label_id()).collect::<Vec<_>>();
                    self.e.line(format!(
                        "switch i32 {tag}, label %{bad} [ {} ]",
                        cases
                            .iter()
                            .zip(&labels)
                            .map(|((tag, _), label)| format!("i32 {tag}, label %{label}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    ));
                    self.e.at(bad);
                    self.e.fail_return(126);
                    for ((_, edge), label) in cases.iter().zip(labels) {
                        self.e.at(label);
                        self.edge(block.id.0, edge)?;
                    }
                }
            }
        }
        if self.e.checked {
            self.e.at("cleanup".to_owned());
            // The invocation owns all resource allocations. Unwinding transfers
            // their destruction to finish_cleanup, before code can be released.
            let child_entered = self.load("i1", "%child_entered", 1);
            self.e.line(format!(
                "br i1 {child_entered}, label %leave, label %failed"
            ));
            self.e.at("leave".to_owned());
            self.e.line(format!(
                "call void @{}leave(ptr %ctx)",
                self.e.checked_namespace
            ));
            self.e.line("br label %failed");
            self.e.at("failed".to_owned());
            self.e.line(format!(
                "%failure = call i32 @{}status(ptr %ctx)",
                self.e.checked_namespace
            ));
            self.e.line("ret i32 %failure");
        }
        self.e.text.push_str("}\n");
        Ok(())
    }
    fn edge(&mut self, block: usize, edge: &crate::kir::Edge) -> Result<(), Diagnostic> {
        let function = self.function;
        let target = function
            .blocks
            .iter()
            .find(|b| b.id == edge.target)
            .expect("verified edge");
        for (i, src) in edge.arguments.iter().enumerate() {
            let key = format!("{block}_{}_{}", edge.target.0, i);
            if self.views.contains(&src.id.0) {
                self.copy_view(&format!("%ew{key}"), &format!("%w{}", src.id.0));
            } else {
                let data = self.data(*src);
                let mask = self.mask(*src);
                self.copy(
                    &format!("%ed{key}"),
                    &data,
                    self.plan.layout(data_sort(src.ty)?).size,
                    self.plan.layout(data_sort(src.ty)?).align,
                );
                self.copy(
                    &format!("%em{key}"),
                    &mask,
                    values::mask_count(self.plan, self.plan.row(data_sort(src.ty)?))? as u64,
                    1,
                );
            }
            self.consume(*src)?;
        }
        for (i, dst) in target.parameters.iter().enumerate() {
            let key = format!("{block}_{}_{}", edge.target.0, i);
            if self.views.contains(&dst.id.0) {
                self.copy_view(&format!("%w{}", dst.id.0), &format!("%ew{key}"));
            } else {
                self.copy(
                    &format!("%s{}", dst.id.0),
                    &format!("%ed{key}"),
                    self.plan.layout(data_sort(dst.ty)?).size,
                    self.plan.layout(data_sort(dst.ty)?).align,
                );
                self.copy(
                    &format!("%m{}", dst.id.0),
                    &format!("%em{key}"),
                    values::mask_count(self.plan, self.plan.row(data_sort(dst.ty)?))? as u64,
                    1,
                );
            }
            self.active(*dst, true);
        }
        self.e.line(format!("br label %b{}", edge.target.0));
        Ok(())
    }
}
