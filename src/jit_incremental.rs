//! Private, bounded dependency planning for actual checked native candidates.
//! Digests index records; exact canonical bytes decide reuse. These records
//! describe checked AST/provenance, not an invented raw-source SHA for AST APIs.
//! Shared records bind the complete authenticated source, descriptor, region,
//! runtime and emitted glue contract; persistent shared batches are indivisible.
use crate::{CheckedProgram, Diagnostic, Span, ast, kir, ownership};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_FUNCTIONS: usize = 128;
const MAX_KEY_BYTES: usize = 4 * 1024 * 1024;
const MAX_GRAPH_BYTES: usize = 512 * 1024;
const MAX_WORK: usize = 262_144;

pub(crate) struct FunctionRecord {
    pub(crate) hash: [u8; 32],
    pub(crate) bytes: Vec<u8>,
    pub(crate) callees: BTreeSet<String>,
    pub(crate) entry_eligible: bool,
    pub(crate) source_span: Span,
}

pub(crate) struct PlannerCatalog {
    pub(crate) records: BTreeMap<String, FunctionRecord>,
    pub(crate) work: usize,
    pub(crate) key_bytes: usize,
}

pub(crate) struct UpdatePlan {
    pub(crate) dirty: BTreeSet<String>,
    pub(crate) reused: BTreeSet<String>,
    pub(crate) removed: BTreeSet<String>,
    pub(crate) sccs: Vec<BTreeSet<String>>,
    pub(crate) work: usize,
}

#[derive(Default)]
struct Budget {
    bytes: usize,
    graph: usize,
    work: usize,
}
impl Budget {
    fn work(&mut self) -> Result<(), Diagnostic> {
        self.work = self
            .work
            .checked_add(1)
            .filter(|work| *work <= MAX_WORK)
            .ok_or_else(|| failure("incremental planning work allowance exhausted"))?;
        Ok(())
    }
    fn bytes(&mut self, bytes: usize) -> Result<(), Diagnostic> {
        self.work()?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|total| *total <= MAX_KEY_BYTES)
            .ok_or_else(|| failure("incremental canonical key allowance exhausted"))?;
        Ok(())
    }
    fn graph(&mut self, bytes: usize) -> Result<(), Diagnostic> {
        self.work()?;
        self.graph = self
            .graph
            .checked_add(bytes)
            .filter(|total| *total <= MAX_GRAPH_BYTES)
            .ok_or_else(|| failure("incremental graph allowance exhausted"))?;
        Ok(())
    }
    fn name(&mut self, name: &str) -> Result<String, Diagnostic> {
        self.graph(name.len().saturating_add(32))?;
        Ok(name.to_owned())
    }
}

struct Encoder<'a> {
    bytes: Vec<u8>,
    budget: &'a mut Budget,
    context: &'a crate::type_context::TypeContext,
}
impl Encoder<'_> {
    fn raw(&mut self, bytes: &[u8]) -> Result<(), Diagnostic> {
        self.budget.bytes(bytes.len())?;
        self.bytes
            .try_reserve(bytes.len())
            .map_err(|_| failure("incremental canonical allocation failed"))?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    fn tag(&mut self, tag: u8) -> Result<(), Diagnostic> {
        self.raw(&[tag])
    }
    fn number(&mut self, value: usize) -> Result<(), Diagnostic> {
        self.raw(&(value as u64).to_be_bytes())
    }
    fn text(&mut self, text: &str) -> Result<(), Diagnostic> {
        self.number(text.len())?;
        self.raw(text.as_bytes())
    }
    fn span(&mut self, span: Span) -> Result<(), Diagnostic> {
        self.number(span.start)?;
        self.number(span.end)
    }
    fn types(&mut self, types: &[ast::Type]) -> Result<(), Diagnostic> {
        self.number(types.len())?;
        for ty in types {
            self.ground_type(*ty)?;
        }
        Ok(())
    }
    fn interface_types(&mut self, types: &[ast::InterfaceSort]) -> Result<(), Diagnostic> {
        self.number(types.len())?;
        for ty in types {
            self.ground_type(crate::native::data_sort(*ty)?)?;
        }
        Ok(())
    }
    fn ground_type(&mut self, ty: ast::Type) -> Result<(), Diagnostic> {
        if let Some(tag) = crate::type_context::primitive_tag(ty) {
            self.tag(tag)
        } else {
            self.tag(6)?;
            let ast::Type::Defined(index) = ty else {
                return Err(failure("unknown ground type descriptor"));
            };
            self.number(index)?;
            self.raw(
                &self
                    .context
                    .hash_of(ty)
                    .map_err(|_| failure("incremental nominal type lacks sealed context"))?,
            )
        }
    }
    fn type_expression(&mut self, ty: ast::TypeExpr) -> Result<(), Diagnostic> {
        match ty {
            ast::TypeExpr::Ground(ty) => {
                self.tag(0)?;
                self.ground_type(ty)
            }
            ast::TypeExpr::Parameter(id) => {
                self.tag(1)?;
                self.tag(id)
            }
            // Application identity also binds its exact source/template witness.
            ast::TypeExpr::Application(id) => {
                self.tag(2)?;
                self.number(id)
            }
        }
    }
    fn indices(&mut self, indices: &[usize]) -> Result<(), Diagnostic> {
        self.number(indices.len())?;
        for index in indices {
            self.number(*index)?;
        }
        Ok(())
    }
    fn result_loans(&mut self, loans: &[Option<ast::ResultLoan>]) -> Result<(), Diagnostic> {
        self.number(loans.len())?;
        for loan in loans {
            self.tag(u8::from(loan.is_some()))?;
            if let Some(loan) = loan {
                self.number(loan.input)?;
                self.tag(loan.mode as u8)?;
                self.loan_path(&loan.path)?;
            }
        }
        Ok(())
    }
    fn loan_path(&mut self, path: &[ast::LoanPathStep]) -> Result<(), Diagnostic> {
        self.number(path.len())?;
        for step in path {
            match step {
                ast::LoanPathStep::RecordField(field) => {
                    self.tag(0)?;
                    self.number(*field)?;
                }
                ast::LoanPathStep::SharedPayload { family } => {
                    self.tag(1)?;
                    self.tag(*family as u8)?;
                }
            }
        }
        Ok(())
    }
    fn modes(&mut self, modes: &[ast::ParameterMode]) -> Result<(), Diagnostic> {
        self.number(modes.len())?;
        for mode in modes {
            self.tag(*mode as u8)?;
        }
        Ok(())
    }
    fn literal(&mut self, literal: ast::Literal) -> Result<(), Diagnostic> {
        use ast::Literal::*;
        match literal {
            I64(v) => {
                self.tag(0)?;
                self.raw(&v.to_be_bytes())
            }
            I32(v) => {
                self.tag(1)?;
                self.raw(&v.to_be_bytes())
            }
            Bool(v) => {
                self.tag(2)?;
                self.tag(u8::from(v))
            }
            F32(v) => {
                self.tag(3)?;
                self.raw(&v.to_bits().to_be_bytes())
            }
            F64(v) => {
                self.tag(4)?;
                self.raw(&v.to_bits().to_be_bytes())
            }
        }
    }
    fn effects(&mut self, effects: Option<crate::effects::EffectSet>) -> Result<(), Diagnostic> {
        self.tag(u8::from(effects.is_some()))?;
        if let Some(effects) = effects {
            for effect in crate::effects::Effect::ALL {
                self.tag(u8::from(effects.contains(effect)))?;
            }
        }
        Ok(())
    }
    fn value(&mut self, value: kir::Value) -> Result<(), Diagnostic> {
        self.number(value.id.0)?;
        self.ground_type(crate::native::data_sort(value.ty)?)
    }
    fn values(&mut self, values: &[kir::Value]) -> Result<(), Diagnostic> {
        self.number(values.len())?;
        for value in values {
            self.value(*value)?;
        }
        Ok(())
    }
    fn edge(&mut self, edge: &kir::Edge) -> Result<(), Diagnostic> {
        self.number(edge.target.0)?;
        self.values(&edge.arguments)
    }
    fn source(&mut self, source: &ast::Function) -> Result<(), Diagnostic> {
        self.text(&source.name)?;
        self.tag(source.kind as u8)?;
        self.span(source.span)?;
        self.tag(source.signature_origin as u8)?;
        self.effects(source.declared_effects)?;
        self.interface_types(&source.inputs)?;
        self.interface_types(&source.outputs)?;
        self.modes(&source.input_modes)?;
        self.result_loans(&source.result_loans)?;
        self.number(source.params.len())?;
        for parameter in &source.params {
            self.text(&parameter.name)?;
            self.ground_type(crate::native::data_sort(parameter.ty)?)?;
            self.tag(parameter.mode as u8)?;
            self.span(parameter.span)?;
        }
        self.source_block(&source.body)
    }
    fn source_block(&mut self, block: &ast::Block) -> Result<(), Diagnostic> {
        // A charged iterator frontier makes deep source traversal iterative.
        self.number(block.len())?;
        self.budget.graph(32)?;
        let mut pending = vec![block.iter()];
        while let Some(frame) = pending.last_mut() {
            let Some(node) = frame.next() else {
                pending.pop();
                continue;
            };
            self.span(node.span)?;
            use ast::NodeKind::*;
            match &node.kind {
                Cpu(_) => {
                    return Err(failure(
                        "CPU operations have no admitted incremental JIT contract",
                    ));
                }
                SharedOperation {
                    operation,
                    family,
                    payload,
                } => {
                    self.tag(10)?;
                    self.tag(*operation as u8)?;
                    self.tag(*family as u8)?;
                    self.type_expression(*payload)?;
                }
                SharedMatch {
                    operation,
                    family,
                    payload,
                    success_body,
                    failure_body,
                } => {
                    self.tag(11)?;
                    self.tag(*operation as u8)?;
                    self.tag(*family as u8)?;
                    self.type_expression(*payload)?;
                    self.number(success_body.len())?;
                    self.number(failure_body.len())?;
                    self.budget.graph(64)?;
                    pending.push(failure_body.iter());
                    pending.push(success_body.iter());
                }
                FieldBorrow {
                    record_type,
                    field,
                    mode,
                } => {
                    self.tag(8)?;
                    self.ground_type(*record_type)?;
                    self.number(*field)?;
                    self.tag(*mode as u8)?;
                }
                FieldBorrowExpr {
                    record_type,
                    field,
                    mode,
                } => {
                    self.tag(9)?;
                    self.type_expression(*record_type)?;
                    self.number(*field)?;
                    self.tag(*mode as u8)?;
                }
                VariantMatch { union_type, arms } => {
                    self.tag(12)?;
                    self.ground_type(*union_type)?;
                    self.source_arms(arms)?;
                    for (_, body) in arms.iter().rev() {
                        pending.push(body.iter());
                    }
                }
                VariantMatchExpr { union_type, arms } => {
                    self.tag(13)?;
                    self.type_expression(*union_type)?;
                    self.source_arms(arms)?;
                    for (_, body) in arms.iter().rev() {
                        pending.push(body.iter());
                    }
                }
                VariantNew {
                    union_type,
                    variant,
                }
                | VariantTest {
                    union_type,
                    variant,
                }
                | VariantPayload {
                    union_type,
                    variant,
                } => {
                    self.tag(match &node.kind {
                        VariantNew { .. } => 14,
                        VariantTest { .. } => 15,
                        _ => 16,
                    })?;
                    self.ground_type(*union_type)?;
                    self.number(*variant)?;
                }
                VariantNewExpr {
                    union_type,
                    variant,
                } => {
                    self.tag(17)?;
                    self.type_expression(*union_type)?;
                    self.number(*variant)?;
                }
                OctetLiteral { ty, data } => {
                    self.tag(18)?;
                    self.ground_type(*ty)?;
                    self.octet_data(data)?;
                }
                OctetOperation(operation) => {
                    self.tag(19)?;
                    self.tag(*operation as u8)?;
                }
                OctetWith { text, body } => {
                    self.tag(20)?;
                    self.tag(u8::from(*text))?;
                    self.number(body.len())?;
                    self.budget.graph(32)?;
                    pending.push(body.iter());
                }
                FieldAction {
                    record_type,
                    field,
                    action,
                } => {
                    self.tag(21)?;
                    self.ground_type(*record_type)?;
                    self.number(*field)?;
                    self.tag(*action as u8)?;
                }
                FieldActionExpr {
                    record_type,
                    field,
                    action,
                } => {
                    self.tag(22)?;
                    self.type_expression(*record_type)?;
                    self.number(*field)?;
                    self.tag(*action as u8)?;
                }
                FieldWith {
                    record_type,
                    field,
                    mode,
                    body,
                } => {
                    self.tag(23)?;
                    self.ground_type(*record_type)?;
                    self.number(*field)?;
                    self.tag(*mode as u8)?;
                    self.number(body.len())?;
                    self.budget.graph(32)?;
                    pending.push(body.iter());
                }
                FieldWithExpr {
                    record_type,
                    field,
                    mode,
                    body,
                } => {
                    self.tag(24)?;
                    self.type_expression(*record_type)?;
                    self.number(*field)?;
                    self.tag(*mode as u8)?;
                    self.number(body.len())?;
                    self.budget.graph(32)?;
                    pending.push(body.iter());
                }
                RecordNew(ty) => {
                    self.tag(25)?;
                    self.ground_type(*ty)?;
                }
                RecordNewExpr(ty) => {
                    self.tag(26)?;
                    self.type_expression(*ty)?;
                }
                RecordGet { record_type, field } => {
                    self.tag(27)?;
                    self.ground_type(*record_type)?;
                    self.number(*field)?;
                }
                RecordGetExpr { record_type, field } => {
                    self.tag(28)?;
                    self.type_expression(*record_type)?;
                    self.number(*field)?;
                }
                Push(value) => {
                    self.tag(0)?;
                    self.literal(*value)?;
                }
                Word(name) => {
                    self.tag(1)?;
                    self.text(name)?;
                }
                ForeignCall(name) => {
                    self.tag(2)?;
                    self.text(name)?;
                }
                Let(name) => {
                    self.tag(3)?;
                    self.text(name)?;
                }
                Trap => self.tag(4)?,
                GenericCall {
                    callee,
                    type_arguments,
                } => {
                    self.tag(5)?;
                    self.text(callee)?;
                    self.number(type_arguments.len())?;
                    for argument in type_arguments {
                        self.type_expression(*argument)?;
                    }
                }
                If {
                    then_body,
                    else_body,
                } => {
                    self.tag(6)?;
                    self.number(then_body.len())?;
                    self.number(else_body.len())?;
                    self.budget.graph(64)?;
                    pending.push(else_body.iter());
                    pending.push(then_body.iter());
                }
                While { condition, body } => {
                    self.tag(7)?;
                    self.number(condition.len())?;
                    self.number(body.len())?;
                    self.budget.graph(64)?;
                    pending.push(body.iter());
                    pending.push(condition.iter());
                }
            }
        }
        Ok(())
    }
    fn source_arms(&mut self, arms: &[(usize, ast::Block)]) -> Result<(), Diagnostic> {
        self.number(arms.len())?;
        for (variant, body) in arms {
            self.number(*variant)?;
            self.number(body.len())?;
            self.budget.graph(32)?;
        }
        Ok(())
    }
    fn octet_data(&mut self, data: &crate::octets::Data) -> Result<(), Diagnostic> {
        self.tag(u8::from(data.is_text()))?;
        self.number(data.bytes().len())?;
        self.raw(data.bytes())
    }
    fn instruction(&mut self, kind: &kir::InstructionKind) -> Result<(), Diagnostic> {
        use kir::InstructionKind::*;
        match kind {
            Cpu(_) => Err(failure(
                "CPU operations have no admitted incremental JIT contract",
            )),
            SharedNew { output, input }
            | SharedRetain { output, input }
            | SharedDowngrade { output, input }
            | SharedUpgrade { output, input }
            | SharedUnwrap { output, input }
            | WeakRetain { output, input }
            | SharedPayloadBorrow { output, input } => {
                self.tag(match kind {
                    SharedNew { .. } => 17,
                    SharedRetain { .. } => 18,
                    SharedDowngrade { .. } => 19,
                    SharedUpgrade { .. } => 20,
                    SharedUnwrap { .. } => 21,
                    WeakRetain { .. } => 22,
                    _ => 23,
                })?;
                self.value(*output)?;
                self.value(*input)
            }
            WeakEmpty { output } => {
                self.tag(24)?;
                self.value(*output)
            }
            SharedDrop { input } => {
                self.tag(25)?;
                self.value(*input)
            }
            ViewBorrow {
                output,
                input,
                path,
                mode,
            } => {
                self.tag(13)?;
                self.value(*output)?;
                self.value(*input)?;
                self.indices(path)?;
                self.tag(*mode as u8)
            }
            ViewMove {
                output,
                input,
                mode,
            } => {
                self.tag(14)?;
                self.value(*output)?;
                self.value(*input)?;
                self.tag(*mode as u8)
            }
            ViewAdopt { input } => {
                self.tag(16)?;
                self.value(*input)
            }
            ViewEnd { input, conditional } => {
                self.tag(15)?;
                self.value(*input)?;
                self.tag(u8::from(*conditional))
            }
            VariantConstruct {
                output,
                payload,
                variant,
            } => {
                self.tag(26)?;
                self.value(*output)?;
                self.value(*payload)?;
                self.number(*variant)
            }
            VariantTest {
                output,
                input,
                variant,
            }
            | VariantPayload {
                output,
                input,
                variant,
            }
            | VariantPayloadBorrow {
                output,
                input,
                variant,
            } => {
                self.tag(match kind {
                    VariantTest { .. } => 27,
                    VariantPayload { .. } => 28,
                    _ => 29,
                })?;
                self.value(*output)?;
                self.value(*input)?;
                self.number(*variant)
            }
            OctetLiteral { output, data } => {
                self.tag(30)?;
                self.value(*output)?;
                self.octet_data(data)
            }
            OctetOperation {
                operation,
                input,
                indices,
                output,
            } => {
                self.tag(31)?;
                self.tag(*operation as u8)?;
                self.value(*input)?;
                self.values(indices)?;
                self.tag(u8::from(output.is_some()))?;
                if let Some(output) = output {
                    self.value(*output)?;
                }
                Ok(())
            }
            OctetProjectBegin {
                output,
                input,
                start,
                end,
                region,
            } => {
                self.tag(32)?;
                self.value(*output)?;
                self.value(*input)?;
                self.value(*start)?;
                self.value(*end)?;
                self.number(*region as usize)
            }
            OctetProjectEnd { projection, region } | FieldProjectEnd { projection, region } => {
                self.tag(if matches!(kind, OctetProjectEnd { .. }) {
                    33
                } else {
                    34
                })?;
                self.value(*projection)?;
                self.number(*region as usize)
            }
            OwnerFieldTake {
                parent_in,
                parent_out,
                output,
                path,
            } => {
                self.tag(35)?;
                self.value(*parent_in)?;
                self.value(*parent_out)?;
                self.value(*output)?;
                self.indices(path)
            }
            OwnerFieldInit {
                parent_in,
                parent_out,
                incoming,
                path,
            }
            | OwnerFieldReplace {
                parent_in,
                parent_out,
                incoming,
                path,
            } => {
                self.tag(if matches!(kind, OwnerFieldInit { .. }) {
                    36
                } else {
                    37
                })?;
                self.value(*parent_in)?;
                self.value(*parent_out)?;
                self.value(*incoming)?;
                self.indices(path)
            }
            OwnerRecordConstruct { output, fields } | RecordConstruct { output, fields } => {
                self.tag(if matches!(kind, OwnerRecordConstruct { .. }) {
                    38
                } else {
                    39
                })?;
                self.value(*output)?;
                self.values(fields)
            }
            OwnerMove { output, input } => {
                self.tag(40)?;
                self.value(*output)?;
                self.value(*input)
            }
            OwnerDrop { owner, conditional } => {
                self.tag(41)?;
                self.value(*owner)?;
                self.tag(u8::from(*conditional))
            }
            OwnerRecordField {
                output,
                record,
                field,
            }
            | RecordField {
                output,
                record,
                field,
            } => {
                self.tag(if matches!(kind, OwnerRecordField { .. }) {
                    42
                } else {
                    43
                })?;
                self.value(*output)?;
                self.value(*record)?;
                self.number(*field)
            }
            FieldProjectBegin {
                output,
                record,
                field,
                mode,
                region,
            } => {
                self.tag(44)?;
                self.value(*output)?;
                self.value(*record)?;
                self.number(*field)?;
                self.tag(*mode as u8)?;
                self.number(*region as usize)
            }
            Constant { output, value } => {
                self.tag(0)?;
                self.value(*output)?;
                self.literal(*value)
            }
            Binary {
                output,
                op,
                left,
                right,
            } => {
                self.tag(1)?;
                self.value(*output)?;
                self.tag(*op as u8)?;
                self.value(*left)?;
                self.value(*right)
            }
            Unary { output, op, input } => {
                self.tag(2)?;
                self.value(*output)?;
                self.tag(*op as u8)?;
                self.value(*input)
            }
            Cast { output, input } => {
                self.tag(3)?;
                self.value(*output)?;
                self.value(*input)
            }
            Call {
                callee,
                arguments,
                outputs,
            } => {
                self.tag(4)?;
                self.text(callee)?;
                self.values(arguments)?;
                self.values(outputs)
            }
            ForeignCall {
                callee,
                arguments,
                outputs,
            } => {
                self.tag(5)?;
                self.text(callee)?;
                self.values(arguments)?;
                self.values(outputs)
            }
            Print { value, newline } => {
                self.tag(6)?;
                self.value(*value)?;
                self.tag(u8::from(*newline))
            }
            BufferNew { output, length } => {
                self.tag(7)?;
                self.value(*output)?;
                self.value(*length)
            }
            BufferMove { output, input } => {
                self.tag(8)?;
                self.value(*output)?;
                self.value(*input)
            }
            BufferLen { output, buffer } => {
                self.tag(9)?;
                self.value(*output)?;
                self.value(*buffer)
            }
            BufferGet {
                output,
                buffer,
                index,
            } => {
                self.tag(10)?;
                self.value(*output)?;
                self.value(*buffer)?;
                self.value(*index)
            }
            BufferSet {
                buffer,
                index,
                value,
            } => {
                self.tag(11)?;
                self.value(*buffer)?;
                self.value(*index)?;
                self.value(*value)
            }
            BufferDrop {
                buffer,
                conditional,
            } => {
                self.tag(12)?;
                self.value(*buffer)?;
                self.tag(u8::from(*conditional))
            }
        }
    }
    fn body(&mut self, function: &kir::Function) -> Result<(), Diagnostic> {
        self.text(&function.name)?;
        self.interface_types(&function.inputs)?;
        self.modes(&function.input_modes)?;
        self.interface_types(&function.outputs)?;
        self.result_loans(&function.result_loans)?;
        self.number(function.entry.0)?;
        self.number(function.source_names.len())?;
        for (value, names) in &function.source_names {
            self.number(value.0)?;
            self.number(names.len())?;
            for name in names {
                self.text(name)?;
            }
        }
        self.number(function.blocks.len())?;
        for block in &function.blocks {
            self.number(block.id.0)?;
            self.values(&block.parameters)?;
            self.number(block.instructions.len())?;
            for instruction in &block.instructions {
                self.span(instruction.span)?;
                self.instruction(&instruction.kind)?;
            }
            match &block.terminator {
                kir::Terminator::CpuInvoke { .. } | kir::Terminator::CpuFailure { .. } => {
                    return Err(failure(
                        "CPU failure edges have no admitted incremental JIT contract",
                    ));
                }
                kir::Terminator::TagSwitch { input, cases } => {
                    self.tag(4)?;
                    self.value(*input)?;
                    self.number(cases.len())?;
                    for (variant, edge) in cases {
                        self.number(*variant)?;
                        self.edge(edge)?;
                    }
                }
                kir::Terminator::Jump(edge) => {
                    self.tag(0)?;
                    self.edge(edge)?;
                }
                kir::Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } => {
                    self.tag(1)?;
                    self.value(*condition)?;
                    self.edge(then_edge)?;
                    self.edge(else_edge)?;
                }
                kir::Terminator::Return(values) => {
                    self.tag(2)?;
                    self.values(values)?;
                }
                kir::Terminator::Trap { span } => {
                    self.tag(3)?;
                    self.span(*span)?;
                }
            }
        }
        Ok(())
    }
    fn places(&mut self, places: &[ownership::Place]) -> Result<(), Diagnostic> {
        self.number(places.len())?;
        for place in places {
            self.number(place.0 as usize)?;
        }
        Ok(())
    }
    fn capabilities(&mut self, capabilities: ownership::Capabilities) -> Result<(), Diagnostic> {
        self.tag(u8::from(capabilities.transfer))?;
        self.tag(u8::from(capabilities.share))
    }
    fn operation(&mut self, operation: &ownership::Op) -> Result<(), Diagnostic> {
        use ownership::Op::*;
        match operation {
            SourceCpu { .. } => Err(failure(
                "CPU source markers have no admitted incremental JIT contract",
            )),
            SourceBindErrorEdges { .. } => Err(failure(
                "CPU source error-edge bindings have no admitted incremental JIT contract",
            )),
            SourceOctetConvert { contract } => {
                self.tag(25)?;
                self.number(contract.from().0 as usize)?;
                self.number(contract.to().0 as usize)?;
                self.shape(contract.input())?;
                self.shape(contract.output())
            }
            ReturnSourceOwnedResults { contract } => {
                self.tag(26)?;
                self.owned_source_results(contract.results())
            }
            ReturnSourceBorrowedResults { contract } => {
                self.tag(27)?;
                self.indices(contract.result_ordinals())?;
                self.number(contract.results().len())?;
                for (result, ordinal, input, projection, kind) in contract.results() {
                    self.number(result.0 as usize)?;
                    self.number(*ordinal)?;
                    self.number(input.0 as usize)?;
                    self.loan_projection(projection)?;
                    self.tag(*kind as u8)?;
                }
                Ok(())
            }
            SharedPayloadBorrow {
                from,
                to,
                projection,
                loan,
                region,
            } => {
                self.tag(28)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.payload_projection(projection)?;
                self.number(loan.0 as usize)?;
                self.number(region.0 as usize)
            }
            SourceAffineCall { contract } => {
                self.tag(29)?;
                self.number(contract.callee())?;
                self.tag(u8::from(contract.site().is_some()))?;
                if let Some((caller, block, instruction)) = contract.site() {
                    self.number(caller)?;
                    self.number(block)?;
                    self.number(instruction)?;
                }
                self.number(contract.arguments().len())?;
                for (ordinal, place, kind, shape, loan, region) in contract.arguments() {
                    self.number(*ordinal)?;
                    self.number(place.0 as usize)?;
                    self.tag(*kind as u8)?;
                    self.alternatives(shape)?;
                    self.number(loan.0 as usize)?;
                    self.number(region.0 as usize)?;
                }
                self.owned_source_results(contract.owned_results())?;
                self.indices(contract.source_result_ordinals())?;
                self.number(contract.source_results().len())?;
                for (ordinal, place, projection, loan, kind, region) in contract.source_results() {
                    self.number(*ordinal)?;
                    self.number(place.0 as usize)?;
                    self.loan_projection(projection)?;
                    self.number(loan.0 as usize)?;
                    self.tag(*kind as u8)?;
                    self.number(region.0 as usize)?;
                }
                Ok(())
            }
            PackProducts {
                place,
                region,
                shape,
                fields,
            } => {
                self.tag(30)?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.alternatives(shape)?;
                self.owner_fields(fields)
            }
            SharedNew {
                from,
                to,
                region,
                shape,
                payload,
            } => {
                self.tag(31)?;
                self.optional_place(*from)?;
                self.number(to.0 as usize)?;
                self.number(region.0 as usize)?;
                self.shape(shape)?;
                self.alternatives(payload)
            }
            SharedUpgrade { from, to, outcome } | SharedUnwrap { from, to, outcome } => {
                self.tag(if matches!(operation, SharedUpgrade { .. }) {
                    32
                } else {
                    33
                })?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.union_shape(outcome)
            }
            SharedRetain { from, to, shape }
            | SharedDowngrade { from, to, shape }
            | WeakRetain { from, to, shape } => {
                self.tag(match operation {
                    SharedRetain { .. } => 34,
                    SharedDowngrade { .. } => 35,
                    _ => 36,
                })?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.shape(shape)
            }
            WeakEmpty {
                place,
                region,
                shape,
            } => {
                self.tag(37)?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.shape(shape)
            }
            SharedDrop { place } => {
                self.tag(38)?;
                self.number(place.0 as usize)
            }
            ViewBorrow {
                from,
                to,
                path,
                loan,
                kind,
                region,
            } => {
                self.tag(18)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.indices(path)?;
                self.number(loan.0 as usize)?;
                self.tag(*kind as u8)?;
                self.number(region.0 as usize)
            }
            ViewMove { from, to, kind } => {
                self.tag(19)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.tag(*kind as u8)
            }
            HideView { place } => {
                self.tag(24)?;
                self.number(place.0 as usize)
            }
            EndView { place, conditional } => {
                self.tag(20)?;
                self.number(place.0 as usize)?;
                self.tag(u8::from(*conditional))
            }
            CallReturnedLoans { contract } => {
                self.tag(21)?;
                self.number(contract.arguments().len())?;
                for (ordinal, place, loan, kind, region) in contract.arguments() {
                    self.number(*ordinal)?;
                    self.number(place.0 as usize)?;
                    self.number(loan.0 as usize)?;
                    self.tag(*kind as u8)?;
                    self.number(region.0 as usize)?;
                }
                self.number(contract.results().len())?;
                for (ordinal, place, path, loan, kind, region) in contract.results() {
                    self.number(*ordinal)?;
                    self.number(place.0 as usize)?;
                    self.indices(path)?;
                    self.number(loan.0 as usize)?;
                    self.tag(*kind as u8)?;
                    self.number(region.0 as usize)?;
                }
                self.places(contract.takes())?;
                self.number(contract.owned_results().len())?;
                for (place, shape) in contract.owned_results() {
                    self.number(place.0 as usize)?;
                    self.shape(shape)?;
                }
                Ok(())
            }
            ReturnBorrowedResults { contract } => {
                self.tag(22)?;
                self.number(contract.results().len())?;
                for (result, input, path, kind) in contract.results() {
                    self.number(result.0 as usize)?;
                    self.number(input.0 as usize)?;
                    self.indices(path)?;
                    self.tag(*kind as u8)?;
                }
                Ok(())
            }
            BindReturnedEdges { contract } => {
                self.tag(23)?;
                self.number(contract.target().0 as usize)?;
                self.number(contract.bindings().len())?;
                for (source, destination, loan) in contract.bindings() {
                    self.number(source.0 as usize)?;
                    self.number(destination.0 as usize)?;
                    self.number(loan.0 as usize)?;
                }
                Ok(())
            }
            VariantConsume {
                parent,
                output,
                variant,
            } => {
                self.tag(39)?;
                self.number(parent.0 as usize)?;
                self.optional_place(*output)?;
                self.number(*variant)
            }
            CallBoundaryVariants {
                callee,
                takes,
                ordinary_results,
                results,
            } => {
                self.tag(40)?;
                self.text(callee)?;
                self.places(takes)?;
                self.typed_results(ordinary_results)?;
                self.number(results.len())?;
                for (place, shape) in results {
                    self.number(place.0 as usize)?;
                    self.union_shape(shape)?;
                }
                Ok(())
            }
            Pack {
                place,
                region,
                shape,
                fields,
            }
            | VariantPack {
                place,
                region,
                shape,
                fields,
            } => {
                self.tag(if matches!(operation, Pack { .. }) {
                    41
                } else {
                    42
                })?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.shape(shape)?;
                self.owner_fields(fields)
            }
            VariantPackAlternatives {
                place,
                region,
                shape,
                variant,
                fields,
            } => {
                self.tag(43)?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.union_shape(shape)?;
                self.number(*variant)?;
                self.owner_fields(fields)
            }
            CheckActiveVariant { place, variant } => {
                self.tag(44)?;
                self.number(place.0 as usize)?;
                self.number(*variant)
            }
            VariantRefine {
                place,
                variant,
                guard,
            } => {
                self.tag(45)?;
                self.number(place.0 as usize)?;
                self.number(*variant)?;
                self.number(guard.0 as usize)
            }
            VariantEnd { guard } => {
                self.tag(46)?;
                self.number(guard.0 as usize)
            }
            VariantPath {
                parent,
                guard,
                path,
                action,
            } => {
                self.tag(47)?;
                self.number(parent.0 as usize)?;
                self.number(guard.0 as usize)?;
                self.indices(path)?;
                match action {
                    ownership::VariantPathAction::Access(kind) => {
                        self.tag(0)?;
                        self.tag(*kind as u8)
                    }
                    ownership::VariantPathAction::Take {
                        parent_out,
                        field_out,
                    } => {
                        self.tag(1)?;
                        self.number(parent_out.0 as usize)?;
                        self.optional_place(*field_out)
                    }
                    ownership::VariantPathAction::Init {
                        parent_out,
                        incoming,
                    }
                    | ownership::VariantPathAction::Replace {
                        parent_out,
                        incoming,
                    } => {
                        self.tag(
                            if matches!(action, ownership::VariantPathAction::Init { .. }) {
                                2
                            } else {
                                3
                            },
                        )?;
                        self.number(parent_out.0 as usize)?;
                        self.optional_place(*incoming)
                    }
                }
            }
            AllocateTyped {
                place,
                region,
                shape,
            } => {
                self.tag(48)?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.shape(shape)
            }
            ProjectOctets {
                from,
                to,
                loan,
                region,
            } => {
                self.tag(49)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.number(loan.0 as usize)?;
                self.number(region.0 as usize)
            }
            Project {
                from,
                to,
                field,
                loan,
                kind,
                region,
            } => {
                self.tag(50)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)?;
                self.number(*field)?;
                self.number(loan.0 as usize)?;
                self.tag(*kind as u8)?;
                self.number(region.0 as usize)
            }
            EndProjection { place } | CheckLive { place } => {
                self.tag(if matches!(operation, EndProjection { .. }) {
                    51
                } else {
                    52
                })?;
                self.number(place.0 as usize)
            }
            AccessPath { place, path, kind } => {
                self.tag(53)?;
                self.number(place.0 as usize)?;
                self.indices(path)?;
                self.tag(*kind as u8)
            }
            PathTake {
                parent_in,
                parent_out,
                field_out,
                path,
            } => {
                self.tag(54)?;
                self.number(parent_in.0 as usize)?;
                self.number(parent_out.0 as usize)?;
                self.optional_place(*field_out)?;
                self.indices(path)
            }
            PathInit {
                parent_in,
                parent_out,
                incoming,
                path,
            }
            | PathReplace {
                parent_in,
                parent_out,
                incoming,
                path,
            } => {
                self.tag(if matches!(operation, PathInit { .. }) {
                    55
                } else {
                    56
                })?;
                self.number(parent_in.0 as usize)?;
                self.number(parent_out.0 as usize)?;
                self.optional_place(*incoming)?;
                self.indices(path)
            }
            BindEdges { bindings } => {
                self.tag(57)?;
                self.number(bindings.len())?;
                for (source, destination) in bindings {
                    self.number(source.0 as usize)?;
                    self.number(destination.0 as usize)?;
                }
                Ok(())
            }
            CallBoundaryTyped {
                callee,
                takes,
                results,
            } => {
                self.tag(58)?;
                self.text(callee)?;
                self.places(takes)?;
                self.typed_results(results)
            }
            Allocate {
                place,
                region,
                capabilities,
            } => {
                self.tag(0)?;
                self.number(place.0 as usize)?;
                self.number(region.0 as usize)?;
                self.capabilities(*capabilities)
            }
            Move { from, to } => {
                self.tag(1)?;
                self.number(from.0 as usize)?;
                self.number(to.0 as usize)
            }
            Access { place, kind } => {
                self.tag(2)?;
                self.number(place.0 as usize)?;
                self.tag(*kind as u8)
            }
            Drop { place } => {
                self.tag(3)?;
                self.number(place.0 as usize)
            }
            DropIfLive { place } => {
                self.tag(4)?;
                self.number(place.0 as usize)
            }
            TransferOut { place } => {
                self.tag(5)?;
                self.number(place.0 as usize)
            }
            CallBoundary {
                callee,
                takes,
                results,
            } => {
                self.tag(6)?;
                self.text(callee)?;
                self.places(takes)?;
                self.places(results)
            }
            BeginRegion { region } => {
                self.tag(7)?;
                self.number(region.0 as usize)
            }
            EndRegion { region } => {
                self.tag(8)?;
                self.number(region.0 as usize)
            }
            Borrow {
                loan,
                place,
                kind,
                region,
            } => {
                self.tag(9)?;
                self.number(loan.0 as usize)?;
                self.number(place.0 as usize)?;
                self.tag(*kind as u8)?;
                self.number(region.0 as usize)
            }
            AccessLoan { loan, kind } => {
                self.tag(10)?;
                self.number(loan.0 as usize)?;
                self.tag(*kind as u8)
            }
            EndLoan { loan } => {
                self.tag(11)?;
                self.number(loan.0 as usize)
            }
            Reinitialize { place } => {
                self.tag(12)?;
                self.number(place.0 as usize)
            }
            Submit { job, reads, writes } => {
                self.tag(13)?;
                self.number(job.0 as usize)?;
                self.places(reads)?;
                self.places(writes)
            }
            Spawn { job, reads, writes } => {
                self.tag(14)?;
                self.number(job.0 as usize)?;
                self.places(reads)?;
                self.places(writes)
            }
            Complete { job } => {
                self.tag(15)?;
                self.number(job.0 as usize)
            }
            Fail {
                job,
                completion_known,
            } => {
                self.tag(16)?;
                self.number(job.0 as usize)?;
                self.tag(u8::from(*completion_known))
            }
            Abandon { job } => {
                self.tag(17)?;
                self.number(job.0 as usize)
            }
        }
    }
    fn optional_place(&mut self, place: Option<ownership::Place>) -> Result<(), Diagnostic> {
        self.tag(u8::from(place.is_some()))?;
        if let Some(place) = place {
            self.number(place.0 as usize)?;
        }
        Ok(())
    }
    fn owner_fields(&mut self, fields: &[(usize, ownership::Place)]) -> Result<(), Diagnostic> {
        self.number(fields.len())?;
        for (field, place) in fields {
            self.number(*field)?;
            self.number(place.0 as usize)?;
        }
        Ok(())
    }
    fn typed_results(
        &mut self,
        results: &[(ownership::Place, crate::type_context::OwnershipShape)],
    ) -> Result<(), Diagnostic> {
        self.number(results.len())?;
        for (place, shape) in results {
            self.number(place.0 as usize)?;
            self.shape(shape)?;
        }
        Ok(())
    }
    fn owned_source_results(
        &mut self,
        results: &[(
            usize,
            ownership::Place,
            crate::type_context::OwnershipAlternatives,
        )],
    ) -> Result<(), Diagnostic> {
        self.number(results.len())?;
        for (ordinal, place, shape) in results {
            self.number(*ordinal)?;
            self.number(place.0 as usize)?;
            self.alternatives(shape)?;
        }
        Ok(())
    }
    fn shape(&mut self, shape: &crate::type_context::OwnershipShape) -> Result<(), Diagnostic> {
        // Traverse only explicit selections. Ordinary product structure belongs to
        // the sealed type table, avoiding exponential expansion of repeated fields.
        self.budget
            .graph(std::mem::size_of::<crate::type_context::OwnershipShape>())?;
        let mut pending = vec![shape.clone()];
        while let Some(shape) = pending.pop() {
            if !shape.belongs_to(self.context) {
                return Err(failure("ownership shape belongs to foreign type context"));
            }
            self.ground_type(shape.ground_type())?;
            self.tag(u8::from(shape.requires_shared_outcome_operations()))?;
            self.tag(u8::from(shape.active_variant().is_some()))?;
            if let Some(variant) = shape.active_variant() {
                self.number(variant)?;
            }
            self.tag(u8::from(shape.has_nested_selection()))?;
            if shape.has_nested_selection() {
                self.number(shape.field_count())?;
                for index in (0..shape.field_count()).rev() {
                    self.budget
                        .graph(std::mem::size_of::<crate::type_context::OwnershipShape>())?;
                    pending
                        .try_reserve(1)
                        .map_err(|_| failure("incremental shape frontier allocation failed"))?;
                    pending.push(
                        shape
                            .field(index)
                            .ok_or_else(|| failure("selected ownership shape field missing"))?,
                    );
                }
            }
        }
        Ok(())
    }
    fn alternatives(
        &mut self,
        shape: &crate::type_context::OwnershipAlternatives,
    ) -> Result<(), Diagnostic> {
        self.tag(u8::from(shape.requires_shared_outcome_operations()))?;
        self.number(shape.alternatives().len())?;
        for case in shape.alternatives() {
            self.shape(case)?;
        }
        Ok(())
    }
    fn union_shape(
        &mut self,
        shape: &crate::type_context::UnionOwnershipShape,
    ) -> Result<(), Diagnostic> {
        self.tag(u8::from(shape.requires_shared_outcome_operations()))?;
        self.number(shape.alternatives().len())?;
        for case in shape.alternatives() {
            self.shape(case)?;
        }
        Ok(())
    }
    fn payload_projection(
        &mut self,
        projection: &crate::type_context::SharedPayloadProjection,
    ) -> Result<(), Diagnostic> {
        self.shape(projection.handle())?;
        self.alternatives(projection.payload())
    }
    fn loan_projection(
        &mut self,
        projection: &crate::type_context::SourceLoanProjection,
    ) -> Result<(), Diagnostic> {
        self.alternatives(projection.input())?;
        self.alternatives(projection.target())?;
        self.loan_path(projection.path())?;
        self.tag(u8::from(projection.crosses_payload()))?;
        self.number(projection.steps().len())?;
        for step in projection.steps() {
            match step {
                crate::type_context::SourceLoanProjectionStep::RecordField {
                    parent,
                    field,
                    child,
                } => {
                    self.tag(0)?;
                    self.alternatives(parent)?;
                    self.number(*field)?;
                    self.alternatives(child)?;
                }
                crate::type_context::SourceLoanProjectionStep::SharedPayload { projection } => {
                    self.tag(1)?;
                    self.payload_projection(projection)?;
                }
            }
        }
        Ok(())
    }
    fn lifetime(&mut self, lifetime: crate::source_regions::Lifetime) -> Result<(), Diagnostic> {
        match lifetime {
            crate::source_regions::Lifetime::CpuCapture(_) => Err(failure(
                "CPU capture lifetimes have no admitted incremental JIT contract",
            )),
            crate::source_regions::Lifetime::FunctionRoot => self.tag(0),
            crate::source_regions::Lifetime::Input(ordinal) => {
                self.tag(1)?;
                self.number(ordinal)
            }
        }
    }
    fn region_requirements(
        &mut self,
        requirements: &[crate::source_regions::Requirement],
    ) -> Result<(), Diagnostic> {
        self.number(requirements.len())?;
        for requirement in requirements {
            let (tag, a, b) = match requirement {
                crate::source_regions::Requirement::StrictOutlives(_, _) => {
                    return Err(failure(
                        "strict CPU lifetime requirements have no admitted incremental JIT contract",
                    ));
                }
                crate::source_regions::Requirement::Equal(a, b) => (0, a, b),
                crate::source_regions::Requirement::Outlives(a, b) => (1, a, b),
            };
            self.tag(tag)?;
            self.lifetime(*a)?;
            self.lifetime(*b)?;
        }
        Ok(())
    }
    fn region_entries(
        &mut self,
        entries: &[(usize, crate::type_context::OwnershipShape)],
    ) -> Result<(), Diagnostic> {
        self.number(entries.len())?;
        for (ordinal, shape) in entries {
            self.number(*ordinal)?;
            self.shape(shape)?;
        }
        Ok(())
    }
    fn region_summary(
        &mut self,
        summary: &crate::source_regions::FunctionSummary,
    ) -> Result<(), Diagnostic> {
        self.tag(summary.status as u8)?;
        self.number(summary.cases.len())?;
        for case in &summary.cases {
            self.region_case(case)?;
        }
        self.number(summary.safety.len())?;
        for (entries, requirements) in &summary.safety {
            self.region_entries(entries)?;
            self.region_requirements(requirements)?;
        }
        Ok(())
    }
    fn region_case(&mut self, case: &crate::source_regions::Case) -> Result<(), Diagnostic> {
        self.region_entries(&case.entries)?;
        self.number(case.targets.len())?;
        for storage in &case.targets {
            match storage.target {
                crate::source_regions::Target::OwnedResult(ordinal) => {
                    self.tag(0)?;
                    self.number(ordinal)?;
                }
                crate::source_regions::Target::MutablePoststate(ordinal) => {
                    self.tag(1)?;
                    self.number(ordinal)?;
                }
            }
            self.shape(&storage.shape)?;
            self.lifetime(storage.root)?;
            self.number(storage.leaves.len())?;
            for (path, lifetime) in &storage.leaves {
                self.indices(path)?;
                self.lifetime(*lifetime)?;
            }
        }
        self.region_requirements(&case.requirements)?;
        self.number(case.borrowed.len())?;
        for borrowed in &case.borrowed {
            self.number(borrowed.result_ordinal)?;
            self.number(borrowed.input_ordinal)?;
            self.tag(borrowed.kind as u8)?;
            self.shape(&borrowed.shape)?;
            self.indices(&borrowed.path)?;
            self.number(borrowed.payload.len())?;
            for payload in &borrowed.payload {
                self.shape(&payload.handle)?;
                self.shape(&payload.shape)?;
                self.indices(&payload.path)?;
            }
        }
        Ok(())
    }
    fn resources(
        &mut self,
        function: &crate::resources::VerifiedFunction,
    ) -> Result<(), Diagnostic> {
        let certificate = function.certificate();
        self.number(certificate.source_inputs().len())?;
        for input in certificate.source_inputs() {
            self.number(input.ordinal())?;
            self.number(input.place().0 as usize)?;
            self.tag(input.kind() as u8)?;
            self.alternatives(input.shape())?;
        }
        self.number(certificate.product_inputs().len())?;
        for input in certificate.product_inputs() {
            self.number(input.place.0 as usize)?;
            self.tag(input.kind as u8)?;
            self.alternatives(&input.shape)?;
        }
        self.number(certificate.typed_inputs().len())?;
        for input in certificate.typed_inputs() {
            self.number(input.place.0 as usize)?;
            self.tag(input.kind as u8)?;
            self.shape(&input.shape)?;
        }
        self.number(certificate.variant_inputs().len())?;
        for input in certificate.variant_inputs() {
            self.number(input.place.0 as usize)?;
            self.tag(input.kind as u8)?;
            self.union_shape(&input.shape)?;
        }
        self.region_summary(certificate.source_region_summary())?;
        self.tag(u8::from(certificate.source_region_table().is_some()))?;
        if let Some(table) = certificate.source_region_table() {
            self.tag(table.phase as u8)?;
            self.number(table.functions.len())?;
            for summary in &table.functions {
                self.region_summary(summary)?;
            }
        }
        self.number(certificate.inputs().len())?;
        for input in certificate.inputs() {
            self.number(input.place.0 as usize)?;
            self.tag(input.kind as u8)?;
            self.capabilities(input.capabilities)?;
        }
        self.number(certificate.program().entry.0 as usize)?;
        self.number(certificate.program().blocks.len())?;
        for block in &certificate.program().blocks {
            self.number(block.id.0 as usize)?;
            self.number(block.operations.len())?;
            for operation in &block.operations {
                self.operation(operation)?;
            }
            match &block.terminator {
                ownership::Terminator::SourceControlSwitch { .. }
                | ownership::Terminator::SourceInvoke { .. } => {
                    return Err(failure(
                        "CPU source edges have no admitted incremental JIT contract",
                    ));
                }
                ownership::Terminator::VariantSwitch { place, cases } => {
                    self.tag(4)?;
                    self.number(place.0 as usize)?;
                    self.number(cases.len())?;
                    for (variant, block) in cases {
                        self.number(*variant)?;
                        self.number(block.0 as usize)?;
                    }
                }
                ownership::Terminator::Return => self.tag(0)?,
                ownership::Terminator::Trap => self.tag(1)?,
                ownership::Terminator::Goto(target) => {
                    self.tag(2)?;
                    self.number(target.0 as usize)?;
                }
                ownership::Terminator::Branch {
                    then_block,
                    else_block,
                } => {
                    self.tag(3)?;
                    self.number(then_block.0 as usize)?;
                    self.number(else_block.0 as usize)?;
                }
            }
        }
        self.number(certificate.exit_summaries().len())?;
        for exit in certificate.exit_summaries() {
            self.number(exit.block.0 as usize)?;
            self.number(exit.retained_allocations)?;
            self.number(exit.pending_jobs)?;
            self.number(exit.quarantined_jobs)?;
            self.number(exit.returned_allocations)?;
            self.number(exit.returned_borrows.len())?;
            for borrow in &exit.returned_borrows {
                self.number(borrow.result.0 as usize)?;
                self.number(borrow.input.0 as usize)?;
                self.indices(&borrow.path)?;
                self.tag(borrow.kind as u8)?;
            }
            self.number(exit.source_returned_borrows.len())?;
            for borrow in &exit.source_returned_borrows {
                self.number(borrow.result().0 as usize)?;
                self.tag(u8::from(borrow.result_ordinal().is_some()))?;
                if let Some(ordinal) = borrow.result_ordinal() {
                    self.number(ordinal)?;
                }
                self.number(borrow.input_ordinal())?;
                self.number(borrow.input().0 as usize)?;
                self.loan_projection(borrow.projection())?;
                self.tag(borrow.kind() as u8)?;
                self.number(borrow.region().0 as usize)?;
                self.number(borrow.owner_input_ordinal())?;
                self.indices(borrow.owner_path())?;
                self.shape(borrow.shape())?;
                self.number(borrow.payload_chain().count())?;
                for (handle, shape, path) in borrow.payload_chain() {
                    self.shape(handle)?;
                    self.shape(shape)?;
                    self.indices(path)?;
                }
            }
            self.number(exit.source_owned_results.len())?;
            for result in &exit.source_owned_results {
                self.number(result.result_ordinal())?;
                self.number(result.result().0 as usize)?;
                self.shape(result.shape())?;
                self.number(result.region().0 as usize)?;
                self.indices(result.input_dependencies())?;
            }
            self.tag(u8::from(exit.source_region_case().is_some()))?;
            if let Some(case) = exit.source_region_case() {
                self.region_case(case)?;
            }
        }
        self.number(function.locations().len())?;
        for ((block, index), span) in function.locations() {
            self.number(block.0 as usize)?;
            self.number(*index)?;
            self.span(*span)?;
        }
        self.number(function.places().len())?;
        for (value, place) in function.places() {
            self.number(value.0)?;
            self.number(place.0 as usize)?;
        }
        Ok(())
    }
    fn exact_declaration(
        &mut self,
        raw: crate::source_witness::DeclarationWitness<'_>,
    ) -> Result<(), Diagnostic> {
        self.text(raw.text())?;
        self.text(raw.resolved_name())?;
        self.text(raw.original_name())?;
        self.number(raw.local_ordinal())?;
        self.span(raw.local_span())?;
        self.span(raw.virtual_span())?;
        for field in [raw.source_id(), raw.source_name(), raw.root_id()] {
            self.tag(u8::from(field.is_some()))?;
            if let Some(value) = field {
                self.text(value)?;
            }
        }
        self.tag(u8::from(raw.template_id().is_some()))?;
        if let Some(id) = raw.template_id() {
            self.number(id as usize)?;
        }
        self.number(raw.unit_routes().len())?;
        for (route, target) in raw.unit_routes() {
            self.text(route)?;
            self.text(target)?;
        }
        Ok(())
    }
    fn provenance(&mut self, program: &CheckedProgram, name: &str) -> Result<bool, Diagnostic> {
        let instance = program
            .generics()
            .and_then(|p| p.instances().iter().find(|i| i.symbol() == name));
        self.tag(u8::from(instance.is_some()))?;
        if let Some(instance) = instance {
            let provenance = program.generics().expect("instance requires provenance");
            let raw = program
                .source_witness()
                .and_then(|w| w.generic_declaration(instance.declaration()))
                .ok_or_else(|| {
                    failure("incremental generic instance lacks exact template witness")
                })?;
            self.exact_declaration(raw)?;
            self.number(instance.declaration() as usize)?;
            self.text(instance.symbol())?;
            self.types(instance.type_arguments())?;
            self.span(instance.template_span())?;
            self.number(instance.call_sites().len())?;
            for site in instance.call_sites() {
                self.span(site.span())?;
                match site.caller() {
                    crate::generics::CallerOrigin::Function(id) => {
                        self.tag(0)?;
                        self.number(id as usize)?;
                    }
                    crate::generics::CallerOrigin::Instance(id) => {
                        self.tag(1)?;
                        self.number(id)?;
                    }
                }
            }
            let template = provenance
                .templates()
                .iter()
                .find(|t| t.declaration() == instance.declaration())
                .ok_or_else(|| failure("incremental instance template origin missing"))?;
            self.text(template.name())?;
            self.span(template.span())?;
            self.number(template.parameters().len())?;
            for (name, constraint) in template.parameters() {
                self.text(name)?;
                self.tag(constraint.bits())?;
            }
            self.modes(template.input_modes())?;
            self.result_loans(template.result_loans())?;
        }
        if let Some(provenance) = program.generics() {
            let identity = provenance.source_identity();
            self.tag(identity.kind() as u8)?;
            self.tag(u8::from(identity.root_id().is_some()))?;
            if let Some(root) = identity.root_id() {
                self.text(root)?;
            }
            // Real module graph source origins are relevant even for original bodies.
            self.number(identity.units().len())?;
            for unit in identity.units() {
                self.text(unit.id())?;
                self.text(unit.name())?;
                self.text(unit.source_sha256())?;
                self.span(unit.virtual_span())?;
                self.number(unit.routes().len())?;
                for (route, target) in unit.routes() {
                    self.text(route)?;
                    self.text(target)?;
                }
            }
            self.number(identity.declarations().len())?;
            for declaration in identity.declarations() {
                self.text(declaration.resolved_name())?;
                self.text(declaration.source_id())?;
                self.text(declaration.original_name())?;
                self.number(declaration.local_ordinal())?;
                self.span(declaration.local_span())?;
                self.span(declaration.virtual_span())?;
            }
        } else {
            self.tag(255)?;
        }
        Ok(instance.is_some())
    }
    fn source_witness(&mut self, program: &CheckedProgram) -> Result<(), Diagnostic> {
        self.tag(u8::from(program.source_witness().is_some()))?;
        if let Some(witness) = program.source_witness() {
            self.tag(u8::from(witness.root_id().is_some()))?;
            if let Some(root) = witness.root_id() {
                self.text(root)?;
            }
            self.number(witness.raw_sources().count())?;
            for source in witness.raw_sources() {
                self.text(source.text())?;
                self.span(source.virtual_span())?;
                for field in [source.source_id(), source.source_name()] {
                    self.tag(u8::from(field.is_some()))?;
                    if let Some(value) = field {
                        self.text(value)?;
                    }
                }
                self.number(source.routes().len())?;
                for (route, target) in source.routes() {
                    self.text(route)?;
                    self.text(target)?;
                }
            }
        }
        Ok(())
    }
    fn type_table(&mut self) -> Result<(), Diagnostic> {
        use crate::type_context::TypeDefinition::*;
        let context = self.context;
        self.number(context.len())?;
        for index in 0..context.len() {
            self.budget.work()?;
            let id = context
                .type_id(index)
                .ok_or_else(|| failure("sealed type descriptor missing"))?;
            let definition = context
                .type_definition(&id)
                .map_err(|_| failure("sealed type descriptor unavailable"))?;
            match definition {
                Primitive(ty) => {
                    self.tag(0)?;
                    self.tag(
                        crate::type_context::primitive_tag(*ty)
                            .ok_or_else(|| failure("invalid primitive descriptor"))?,
                    )?;
                }
                Record { identity, fields } => {
                    self.tag(1)?;
                    self.nominal_identity(identity)?;
                    self.type_fields(fields)?;
                }
                TaggedUnion { identity, variants } => {
                    self.tag(2)?;
                    self.nominal_identity(identity)?;
                    self.number(variants.len())?;
                    for variant in variants {
                        self.text(&variant.name)?;
                        self.type_fields(&variant.fields)?;
                    }
                }
                OwnedText => self.tag(3)?,
                OwnedBytes => self.tag(4)?,
                ProcessAtomic { .. } | ThreadAtomic { .. } => {
                    return Err(failure(
                        "checked JIT does not admit numeric atomic descriptors",
                    ));
                }
                LocalShared { payload }
                | LocalWeak { payload }
                | AtomicShared { payload }
                | AtomicWeak { payload }
                | LocalUpgrade { payload }
                | AtomicUpgrade { payload }
                | LocalUnwrap { payload }
                | AtomicUnwrap { payload } => {
                    self.tag(match definition {
                        LocalShared { .. } => 5,
                        LocalWeak { .. } => 6,
                        AtomicShared { .. } => 7,
                        AtomicWeak { .. } => 8,
                        LocalUpgrade { .. } => 9,
                        AtomicUpgrade { .. } => 10,
                        LocalUnwrap { .. } => 11,
                        _ => 12,
                    })?;
                    self.number(*payload)?;
                }
            }
            let capabilities = self
                .context
                .capabilities(&id)
                .map_err(|_| failure("sealed type capabilities unavailable"))?;
            for capability in [
                capabilities.copy,
                capabilities.transfer,
                capabilities.share,
                capabilities.numeric,
                capabilities.integer,
            ] {
                self.tag(u8::from(capability))?;
            }
        }
        Ok(())
    }
    fn nominal_identity(
        &mut self,
        identity: &crate::type_context::NominalIdentity,
    ) -> Result<(), Diagnostic> {
        self.raw(&identity.source_digest)?;
        self.text(&identity.declaration)?;
        self.indices(&identity.arguments)
    }
    fn type_fields(&mut self, fields: &[crate::type_context::Field]) -> Result<(), Diagnostic> {
        self.number(fields.len())?;
        for field in fields {
            self.text(&field.name)?;
            self.number(field.ty)?;
        }
        Ok(())
    }
}

impl PlannerCatalog {
    pub(crate) fn from_checked(
        program: &CheckedProgram,
        compatibility: &[u8],
    ) -> Result<Self, Diagnostic> {
        // Never bypass original-source/effect/resource/generic metadata gates on hits.
        crate::jit_metadata::admit(program)?;
        if program
            .source_witness()
            .is_some_and(|w| w.source_bytes() > 1_048_576)
        {
            return Err(failure("incremental source witness allowance exhausted"));
        }
        if program.typed_ir.program().functions.len() > MAX_FUNCTIONS {
            return Err(failure("incremental function allowance exhausted"));
        }
        if program
            .program()
            .functions
            .iter()
            .any(|f| f.kind == ast::FunctionKind::ExternC)
            || !crate::kir::foreign_prototypes(&program.typed_ir).is_empty()
        {
            return Err(failure("incremental foreign declarations are unsupported"));
        }
        let mut budget = Budget::default();
        // Shared objects carry module-wide glue and region contracts. Bind those
        // exact bytes into every record rather than trusting descriptor digests.
        let shared_contract = if program.type_context().has_shared_descriptors() {
            let native = crate::native::checked_shared_contract(program)?;
            budget.bytes(native.len())?;
            let mut encoder = Encoder {
                bytes: Vec::new(),
                budget: &mut budget,
                context: program.type_context(),
            };
            encoder.text(crate::native::SHARED_NATIVE_ABI_ID)?;
            encoder.text(crate::native::SHARED_CHECKED_JIT_ABI_ID)?;
            encoder.number(native.len())?;
            encoder.raw(&native)?;
            encoder.source_witness(program)?;
            encoder.type_table()?;
            Some(encoder.bytes)
        } else {
            None
        };
        let mut records = BTreeMap::new();
        for function in &program.typed_ir.program().functions {
            let source = program
                .program()
                .functions
                .iter()
                .find(|f| f.name == function.name)
                .ok_or_else(|| failure("incremental concrete function lacks checked source"))?;
            let signature = program
                .signatures()
                .get(&function.name)
                .ok_or_else(|| failure("incremental checked signature missing"))?;
            let mut encoder = Encoder {
                bytes: Vec::new(),
                budget: &mut budget,
                context: program.type_context(),
            };
            encoder.text("khan-checked-ast-kir-key-v4")?;
            encoder.number(compatibility.len())?;
            encoder.raw(compatibility)?;
            encoder.tag(program.profile() as u8)?;
            encoder.tag(u8::from(program.jit_leaf_module_origin))?;
            encoder.tag(u8::from(shared_contract.is_some()))?;
            if let Some(contract) = &shared_contract {
                encoder.number(contract.len())?;
                encoder.raw(contract)?;
            }
            let raw = program
                .source_witness()
                .and_then(|w| w.declaration(&function.name));
            encoder.tag(u8::from(raw.is_some()))?;
            if let Some(raw) = raw {
                encoder.exact_declaration(raw)?;
            }
            encoder.source(source)?;
            encoder.interface_types(&signature.inputs)?;
            encoder.interface_types(&signature.outputs)?;
            encoder.modes(&signature.modes)?;
            encoder.result_loans(&signature.result_loans)?;
            if let Some(effects) = program
                .effects()
                .and_then(|report| report.functions.get(&function.name))
            {
                encoder.tag(1)?;
                encoder.effects(Some(effects.body))?;
                encoder.effects(Some(effects.interface))?;
                encoder.effects(effects.declared)?;
            } else {
                encoder.tag(0)?;
            }
            if let Some(interface) = program
                .typed_ir
                .program()
                .source_interfaces
                .get(&function.name)
            {
                encoder.tag(1)?;
                encoder.tag(interface.signature_origin as u8)?;
                encoder.effects(interface.declared_effects)?;
                encoder.tag(u8::from(interface.export_allowed))?;
            } else {
                encoder.tag(0)?;
            }
            let generated = encoder.provenance(program, &function.name)?;
            encoder.body(function)?;
            let resources = program
                .resource_ir()
                .functions()
                .get(&function.name)
                .ok_or_else(|| failure("incremental actual resource certificate missing"))?;
            encoder.resources(resources)?;
            let bytes = encoder.bytes;
            let hash = crate::digest::sha256_bytes(&bytes);
            let mut callees = BTreeSet::new();
            for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
                budget.work()?;
                if let kir::InstructionKind::Call { callee, .. } = &instruction.kind
                    && !callees.contains(callee)
                {
                    callees.insert(budget.name(callee)?);
                }
                if matches!(instruction.kind, kir::InstructionKind::ForeignCall { .. }) {
                    return Err(failure("incremental foreign calls are unsupported"));
                }
            }
            let entry_eligible = !program.jit_leaf_module_origin
                && !generated
                && source.signature_origin != ast::SignatureOrigin::Specialized
                && signature
                    .inputs
                    .iter()
                    .chain(&signature.outputs)
                    .all(|ty| ty.is_scalar());
            let name = budget.name(&function.name)?;
            if records
                .insert(
                    name,
                    FunctionRecord {
                        hash,
                        bytes,
                        callees,
                        entry_eligible,
                        source_span: source.span,
                    },
                )
                .is_some()
            {
                return Err(failure("incremental duplicate concrete identity"));
            }
        }
        for record in records.values() {
            for callee in &record.callees {
                budget.work()?;
                if !records.contains_key(callee) {
                    return Err(failure("incremental concrete dependency missing"));
                }
            }
        }
        Ok(Self {
            records,
            work: budget.work,
            key_bytes: budget.bytes,
        })
    }
}

struct Graph<'a> {
    names: Vec<&'a str>,
    calls: Vec<Vec<usize>>,
    callers: Vec<Vec<usize>>,
}
impl<'a> Graph<'a> {
    fn from_catalogs(
        catalogs: &[&'a PlannerCatalog],
        budget: &mut Budget,
    ) -> Result<Self, Diagnostic> {
        let mut unique = BTreeSet::new();
        for catalog in catalogs {
            for name in catalog.records.keys() {
                if !unique.contains(name.as_str()) {
                    budget.graph(32)?;
                    unique.insert(name.as_str());
                }
            }
        }
        budget.graph(unique.len().saturating_mul(64))?;
        let names: Vec<_> = unique.into_iter().collect();
        let mut calls = vec![Vec::new(); names.len()];
        let mut callers = vec![Vec::new(); names.len()];
        let mut edges = BTreeSet::new();
        for catalog in catalogs {
            for (name, record) in &catalog.records {
                let from = names
                    .binary_search(&name.as_str())
                    .expect("catalog name indexed");
                for callee in &record.callees {
                    budget.work()?;
                    let to = names
                        .binary_search(&callee.as_str())
                        .map_err(|_| failure("incremental graph dependency missing"))?;
                    if !edges.contains(&(from, to)) {
                        budget.graph(48)?;
                        edges.insert((from, to));
                        calls[from].push(to);
                        callers[to].push(from);
                    }
                }
            }
        }
        Ok(Self {
            names,
            calls,
            callers,
        })
    }
    fn components(&self, budget: &mut Budget) -> Result<Vec<BTreeSet<String>>, Diagnostic> {
        budget.graph(self.names.len().saturating_mul(48))?;
        let mut seen = vec![false; self.names.len()];
        let mut finished = Vec::with_capacity(self.names.len());
        let mut stack = Vec::with_capacity(self.names.len());
        for root in 0..self.names.len() {
            if seen[root] {
                continue;
            }
            seen[root] = true;
            stack.push((root, 0));
            while let Some((node, next)) = stack.last_mut() {
                budget.work()?;
                if let Some(target) = self.calls[*node].get(*next) {
                    *next += 1;
                    if !seen[*target] {
                        seen[*target] = true;
                        stack.push((*target, 0));
                    }
                } else {
                    finished.push(*node);
                    stack.pop();
                }
            }
        }
        seen.fill(false);
        let mut components = Vec::new();
        for root in finished.into_iter().rev() {
            if seen[root] {
                continue;
            }
            let mut members = BTreeSet::new();
            let mut pending = vec![root];
            seen[root] = true;
            while let Some(node) = pending.pop() {
                budget.work()?;
                members.insert(budget.name(self.names[node])?);
                for predecessor in &self.callers[node] {
                    budget.work()?;
                    if !seen[*predecessor] {
                        seen[*predecessor] = true;
                        pending.push(*predecessor);
                    }
                }
            }
            budget.graph(32)?;
            components.push(members);
        }
        components.sort_by(|left, right| left.first().cmp(&right.first()));
        Ok(components)
    }
}

pub(crate) fn plan_update(
    previous: Option<&PlannerCatalog>,
    candidate: &PlannerCatalog,
) -> Result<UpdatePlan, Diagnostic> {
    let mut budget = Budget::default();
    let current = Graph::from_catalogs(&[candidate], &mut budget)?;
    let sccs = current.components(&mut budget)?;
    let catalogs = match previous {
        Some(previous) => vec![previous, candidate],
        None => vec![candidate],
    };
    let union = Graph::from_catalogs(&catalogs, &mut budget)?;
    budget.graph(union.names.len().saturating_mul(32))?;
    let mut affected = vec![false; union.names.len()];
    let mut pending = VecDeque::new();
    for (index, name) in union.names.iter().enumerate() {
        budget.work()?;
        let old = previous.and_then(|p| p.records.get(*name));
        let new = candidate.records.get(*name);
        let same = match (old, new) {
            (Some(old), Some(new)) => {
                old.hash == new.hash
                    && old.bytes == new.bytes
                    && old.callees == new.callees
                    && old.entry_eligible == new.entry_eligible
                    && old.source_span == new.source_span
            }
            _ => false,
        };
        if !same {
            affected[index] = true;
            pending.push_back(index);
        }
    }
    // Walking callers in the union also dirties complete cycles in either graph,
    // including SCC splits/merges, disappearing edges and removed dependencies.
    while let Some(node) = pending.pop_front() {
        budget.work()?;
        for caller in &union.callers[node] {
            budget.work()?;
            if !affected[*caller] {
                affected[*caller] = true;
                pending.push_back(*caller);
            }
        }
    }
    let mut dirty = BTreeSet::new();
    let mut reused = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for (index, name) in union.names.iter().enumerate() {
        let owned = budget.name(name)?;
        if !candidate.records.contains_key(*name) {
            removed.insert(owned);
        } else if affected[index] {
            dirty.insert(owned);
        } else {
            reused.insert(owned);
        }
    }
    Ok(UpdatePlan {
        dirty,
        reused,
        removed,
        sccs,
        work: budget.work,
    })
}

fn failure(message: &'static str) -> Diagnostic {
    Diagnostic::new("J003", message, Span::default())
}

/// Persistent keys never contain invocation-local API pointers or addresses.
/// The loader supplies an exact stable build/runtime/target compatibility record.
pub(crate) fn persistent_key(
    program: &CheckedProgram,
    compatibility: &[u8],
    definitions: &BTreeSet<String>,
) -> Result<Vec<u8>, Diagnostic> {
    let catalog = PlannerCatalog::from_checked(program, compatibility)?;
    let mut budget = Budget::default();
    if program.type_context().has_shared_descriptors() {
        if definitions.len() != catalog.records.len() {
            return Err(failure(
                "persistent shared artifact requires every concrete definition",
            ));
        }
        for name in catalog.records.keys() {
            budget.work()?;
            if !definitions.contains(name) {
                return Err(failure(
                    "persistent shared artifact requires every concrete definition",
                ));
            }
        }
    }
    let mut encoder = Encoder {
        bytes: Vec::new(),
        budget: &mut budget,
        context: program.type_context(),
    };
    encoder.text("khan-orc-object-key-v4")?;
    encoder.number(compatibility.len())?;
    encoder.raw(compatibility)?;
    encoder.tag(program.profile() as u8)?;
    encoder.source_witness(program)?;
    encoder.number(definitions.len())?;
    for name in definitions {
        if !catalog.records.contains_key(name) {
            return Err(failure("persistent selected body missing"));
        }
        encoder.text(name)?;
    }
    encoder.number(catalog.records.len())?;
    for (name, record) in &catalog.records {
        encoder.text(name)?;
        encoder.number(record.bytes.len())?;
        encoder.raw(&record.bytes)?;
    }
    Ok(encoder.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitive_type_encoding_preserves_legacy_canonical_bytes() {
        let mut budget = Budget::default();
        let context = crate::type_context::TypeContext::legacy();
        let mut encoder = Encoder {
            bytes: Vec::new(),
            budget: &mut budget,
            context: &context,
        };
        encoder
            .types(&[
                ast::Type::I64,
                ast::Type::I32,
                ast::Type::Bool,
                ast::Type::F32,
                ast::Type::F64,
                ast::Type::BufferI64,
            ])
            .unwrap();
        assert_eq!(encoder.bytes, [0, 0, 0, 0, 0, 0, 0, 6, 0, 1, 2, 3, 4, 5]);
    }
    fn catalog(source: &str) -> PlannerCatalog {
        PlannerCatalog::from_checked(&crate::compile(source).unwrap(), b"test-runtime-v1").unwrap()
    }
    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).into()).collect()
    }

    #[test]
    fn unchanged_candidate_reuses_exact_records_and_independent_edit_is_selective() {
        let old = catalog("fn a()->i64{1} fn b()->i64{2}");
        let same = catalog("fn a()->i64{1} fn b()->i64{2}");
        let plan = plan_update(Some(&old), &same).unwrap();
        assert!(plan.dirty.is_empty());
        assert_eq!(plan.reused, names(&["a", "b"]));
        let changed = catalog("fn a()->i64{3} fn b()->i64{2}");
        let plan = plan_update(Some(&old), &changed).unwrap();
        assert_eq!(plan.dirty, names(&["a"]));
        assert_eq!(plan.reused, names(&["b"]));
    }

    #[test]
    fn dependency_edit_invalidates_transitive_callers_but_not_an_independent_entry() {
        let old =
            catalog("fn base()->i64{1} fn mid()->i64{base} fn top()->i64{mid} fn spare()->i64{9}");
        let new =
            catalog("fn base()->i64{2} fn mid()->i64{base} fn top()->i64{mid} fn spare()->i64{9}");
        let plan = plan_update(Some(&old), &new).unwrap();
        assert_eq!(plan.dirty, names(&["base", "mid", "top"]));
        assert_eq!(plan.reused, names(&["spare"]));
    }

    #[test]
    fn recursion_is_one_component_and_old_new_edges_both_invalidate_callers() {
        let old = catalog("fn a()->i64{b} fn b()->i64{a} fn c()->i64{a}");
        let new = catalog("fn a()->i64{1} fn b()->i64{a} fn c()->i64{a}");
        let plan = plan_update(Some(&old), &old).unwrap();
        assert!(plan.sccs.contains(&names(&["a", "b"])));
        let plan = plan_update(Some(&old), &new).unwrap();
        assert_eq!(plan.dirty, names(&["a", "b", "c"]));
    }

    #[test]
    fn colliding_hashes_cannot_reuse_different_canonical_records() {
        let mut old = catalog("fn answer()->i64{1}");
        let mut new = catalog("fn answer()->i64{2}");
        old.records.get_mut("answer").unwrap().hash = [0; 32];
        new.records.get_mut("answer").unwrap().hash = [0; 32];
        assert_eq!(
            plan_update(Some(&old), &new).unwrap().dirty,
            names(&["answer"])
        );
    }

    #[test]
    fn cold_add_remove_and_changed_call_edges_have_explicit_plans() {
        let old = catalog("fn a()->i64{1} fn b()->i64{2} fn c()->i64{a}");
        let cold = plan_update(None, &old).unwrap();
        assert_eq!(cold.dirty, names(&["a", "b", "c"]));
        assert!(cold.reused.is_empty());
        let new = catalog("fn a()->i64{1} fn b()->i64{2} fn c()->i64{b}");
        let plan = plan_update(Some(&old), &new).unwrap();
        assert_eq!(plan.dirty, names(&["c"]));
        assert_eq!(plan.reused, names(&["a", "b"]));
        let deleted = catalog("fn a()->i64{1} fn b()->i64{2}");
        let plan = plan_update(Some(&old), &deleted).unwrap();
        assert_eq!(plan.removed, names(&["c"]));
        assert_eq!(plan.reused, names(&["a", "b"]));
        let added = catalog("fn a()->i64{1} fn b()->i64{2} fn d()->i64{a}");
        let plan = plan_update(Some(&deleted), &added).unwrap();
        assert_eq!(plan.dirty, names(&["d"]));
    }

    #[test]
    fn moved_spans_and_compiler_compatibility_force_rebuilds() {
        let old = catalog("fn answer()->i64{1}");
        let moved = catalog(" fn answer()->i64{1}");
        assert_ne!(
            old.records["answer"].source_span,
            moved.records["answer"].source_span
        );
        assert_eq!(
            plan_update(Some(&old), &moved).unwrap().dirty,
            names(&["answer"])
        );
        let checked = crate::compile("fn answer()->i64{1}").unwrap();
        let changed = PlannerCatalog::from_checked(&checked, b"test-runtime-v2").unwrap();
        assert_eq!(
            plan_update(Some(&old), &changed).unwrap().dirty,
            names(&["answer"])
        );
    }

    #[test]
    fn exact_source_comments_differ_even_when_checked_ast_and_kir_match() {
        let left = crate::compile("fn answer()->i64{1 # abc\n}").unwrap();
        let right = crate::compile("fn answer()->i64{1 # xyz\n}").unwrap();
        assert_eq!(left.program(), right.program());
        assert_eq!(left.signatures(), right.signatures());
        let left = PlannerCatalog::from_checked(&left, b"same-build").unwrap();
        let right = PlannerCatalog::from_checked(&right, b"same-build").unwrap();
        assert_ne!(left.records["answer"].bytes, right.records["answer"].bytes);
    }

    #[test]
    fn source_omitted_by_lowering_still_changes_exact_records() {
        let old = catalog("fn answer()->i64{1 dup drop}");
        let changed = catalog("fn answer()->i64{1         }");
        assert_eq!(
            old.records["answer"].source_span,
            changed.records["answer"].source_span
        );
        assert_eq!(
            plan_update(Some(&old), &changed).unwrap().dirty,
            names(&["answer"])
        );
    }

    #[test]
    fn signed_zero_and_nan_payloads_are_lossless_in_checked_ast_and_kir() {
        fn float_catalog(bits: u64) -> PlannerCatalog {
            let mut ast = crate::compile("fn answer()->f64{0.0f64}")
                .unwrap()
                .into_program();
            ast.functions[0].body[0].kind =
                ast::NodeKind::Push(ast::Literal::F64(f64::from_bits(bits)));
            let checked = crate::check::check(ast, &crate::Limits::default()).unwrap();
            PlannerCatalog::from_checked(&checked, b"float-abi").unwrap()
        }
        let positive = float_catalog(0);
        let negative = float_catalog(1 << 63);
        assert_ne!(
            positive.records["answer"].bytes,
            negative.records["answer"].bytes
        );
        let nan = float_catalog(0x7ff8_0000_0000_0001);
        let same_nan = float_catalog(0x7ff8_0000_0000_0001);
        let other_nan = float_catalog(0x7ff8_0000_0000_0002);
        assert!(plan_update(Some(&nan), &same_nan).unwrap().dirty.is_empty());
        assert_eq!(
            plan_update(Some(&nan), &other_nan).unwrap().dirty,
            names(&["answer"])
        );
    }

    #[test]
    fn resource_helpers_are_recorded_but_cannot_be_scalar_entries() {
        let source = "fn make()->Buffer<i64>{1 buffer.new} fn use()->i64{make buffer.len}";
        let old = catalog(source);
        assert!(!old.records["make"].entry_eligible);
        assert!(old.records["use"].entry_eligible);
        assert_eq!(old.records["use"].callees, names(&["make"]));
        let changed =
            catalog("fn make()->Buffer<i64>{2 buffer.new} fn use()->i64{make buffer.len}");
        assert_eq!(
            plan_update(Some(&old), &changed).unwrap().dirty,
            names(&["make", "use"])
        );
    }

    #[test]
    fn generic_templates_and_generated_origins_bind_instances_without_entry_authority() {
        let compile = |source| {
            crate::compile_with_profile(
                source,
                &crate::Limits::default(),
                crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
            )
            .unwrap()
        };
        let old = compile(
            "word duplicate generic [T] where [T Copy] [T -- T T] effects [] {dup} fn answer()->i64 effects []{1 generic.call duplicate [i64] +}",
        );
        let new = compile(
            "word duplicate generic [T] where [T Copy] [T -- T T] effects [] {dup swap} fn answer()->i64 effects []{1 generic.call duplicate [i64] +}",
        );
        let old = PlannerCatalog::from_checked(&old, b"generics-runtime").unwrap();
        let new = PlannerCatalog::from_checked(&new, b"generics-runtime").unwrap();
        assert!(!old.records.contains_key("duplicate"));
        let generated: Vec<_> = old
            .records
            .iter()
            .filter(|(name, _)| name.as_str() != "answer")
            .collect();
        assert_eq!(generated.len(), 1);
        assert!(!generated[0].1.entry_eligible);
        let plan = plan_update(Some(&old), &new).unwrap();
        assert!(plan.dirty.contains("answer"));
        assert!(plan.reused.is_empty());
    }

    #[test]
    fn inferred_entries_and_profiles_are_bound_to_actual_checked_certificates() {
        let source = "word twice infer{dup +} fn answer()->i64 effects []{1 twice}";
        let checked = crate::compile_with_profile(
            source,
            &crate::Limits::default(),
            crate::check::LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap();
        let old = PlannerCatalog::from_checked(&checked, b"same-compiler").unwrap();
        assert!(old.records["twice"].entry_eligible);
        let generic = crate::compile_with_profile(
            source,
            &crate::Limits::default(),
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        let new = PlannerCatalog::from_checked(&generic, b"same-compiler").unwrap();
        assert_eq!(
            plan_update(Some(&old), &new).unwrap().dirty,
            names(&["answer", "twice"])
        );
    }

    #[test]
    fn full_original_source_admission_precedes_catalog_creation() {
        let unused = "x".repeat(129);
        let checked = crate::compile(&format!("fn answer()->i64{{1}} fn {unused}(){{}}")).unwrap();
        let failure = PlannerCatalog::from_checked(&checked, b"test-runtime-v1")
            .err()
            .unwrap();
        assert_eq!(failure.code, "J002");
        let checked = crate::compile("fn answer()->i64{1} extern c fn unused()->i64;").unwrap();
        assert!(PlannerCatalog::from_checked(&checked, b"test-runtime-v1").is_err());
        assert!(crate::compile("fn answer()->i64{1} fn unused(){true 1 + drop}").is_err());
        let resource_error = crate::compile_with_profile(
            "fn answer()->i64 effects []{1} fn unused() effects [allocation trap]{1 buffer.new dup buffer.drop buffer.drop}",
            &crate::Limits::default(),
            crate::check::LanguageProfile::RowEffectsExperiment0,
        );
        assert!(resource_error.is_err());
    }

    #[test]
    fn maximum_function_catalog_and_work_observations_are_bounded() {
        let mut source = String::new();
        for index in 0..128 {
            source.push_str(&format!("fn f{index:03}()->i64{{1}} "));
        }
        let catalog = catalog(&source);
        assert_eq!(catalog.records.len(), 128);
        assert!(catalog.key_bytes <= MAX_KEY_BYTES);
        assert!(catalog.work <= MAX_WORK);
        let plan = plan_update(None, &catalog).unwrap();
        assert_eq!(plan.dirty.len(), 128);
        assert!(plan.work <= MAX_WORK);
        let checked = crate::compile("fn answer()->i64{1}").unwrap();
        assert!(PlannerCatalog::from_checked(&checked, &vec![0; MAX_KEY_BYTES]).is_err());
    }
    fn encoded(
        context: &crate::type_context::TypeContext,
        encode: impl FnOnce(&mut Encoder<'_>) -> Result<(), Diagnostic>,
    ) -> Vec<u8> {
        let mut budget = Budget::default();
        let mut encoder = Encoder {
            bytes: Vec::new(),
            budget: &mut budget,
            context,
        };
        encode(&mut encoder).unwrap();
        encoder.bytes
    }
    #[test]
    fn shared_source_operations_matches_and_variant_arms_bind_all_fields() {
        use crate::type_context::SharedHandleFamily;
        use ast::{Node, NodeKind, SharedMatchOperation, SharedOperation, Type, TypeExpr};
        let context = crate::type_context::TypeContext::legacy();
        let bytes = |kind| {
            encoded(&context, |e| {
                e.source_block(&vec![Node {
                    kind,
                    span: Span::default(),
                }])
            })
        };
        let operation = |operation, family, payload| NodeKind::SharedOperation {
            operation,
            family,
            payload: TypeExpr::Ground(payload),
        };
        let original = bytes(operation(
            SharedOperation::New,
            SharedHandleFamily::LocalStrong,
            Type::I64,
        ));
        for kind in [
            operation(
                SharedOperation::Retain,
                SharedHandleFamily::LocalStrong,
                Type::I64,
            ),
            operation(
                SharedOperation::New,
                SharedHandleFamily::AtomicStrong,
                Type::I64,
            ),
            operation(
                SharedOperation::New,
                SharedHandleFamily::LocalStrong,
                Type::I32,
            ),
        ] {
            assert_ne!(original, bytes(kind));
        }
        let body = |value| {
            vec![Node {
                kind: NodeKind::Push(ast::Literal::I64(value)),
                span: Span::default(),
            }]
        };
        let shared_match = |operation, family, payload, success, failure| NodeKind::SharedMatch {
            operation,
            family,
            payload: TypeExpr::Ground(payload),
            success_body: body(success),
            failure_body: body(failure),
        };
        let original = bytes(shared_match(
            SharedMatchOperation::Upgrade,
            SharedHandleFamily::LocalWeak,
            Type::I64,
            1,
            2,
        ));
        for kind in [
            shared_match(
                SharedMatchOperation::Unwrap,
                SharedHandleFamily::LocalWeak,
                Type::I64,
                1,
                2,
            ),
            shared_match(
                SharedMatchOperation::Upgrade,
                SharedHandleFamily::AtomicWeak,
                Type::I64,
                1,
                2,
            ),
            shared_match(
                SharedMatchOperation::Upgrade,
                SharedHandleFamily::LocalWeak,
                Type::I32,
                1,
                2,
            ),
            shared_match(
                SharedMatchOperation::Upgrade,
                SharedHandleFamily::LocalWeak,
                Type::I64,
                2,
                1,
            ),
        ] {
            assert_ne!(original, bytes(kind));
        }
        let arms = |tag, first, second| NodeKind::VariantMatch {
            union_type: Type::I64,
            arms: vec![(tag, body(first)), (1, body(second))],
        };
        let original = bytes(arms(0, 1, 2));
        assert_ne!(original, bytes(arms(2, 1, 2)));
        assert_ne!(original, bytes(arms(0, 2, 1)));
    }
    #[test]
    fn selected_variant_shapes_and_full_descriptor_fields_change_canonical_identity() {
        use crate::type_context::{
            Field, NominalIdentity, RawTypeTable, TypeContext, TypeDefinition, Variant,
        };
        let table = |field_name: &str| {
            let mut raw = RawTypeTable::legacy();
            raw.types.push(TypeDefinition::TaggedUnion {
                identity: NominalIdentity {
                    source_digest: [3; 32],
                    declaration: "Choice".into(),
                    arguments: vec![],
                },
                variants: vec![
                    Variant {
                        name: "First".into(),
                        fields: vec![Field {
                            name: field_name.into(),
                            ty: 5,
                        }],
                    },
                    Variant {
                        name: "Second".into(),
                        fields: vec![Field {
                            name: field_name.into(),
                            ty: 5,
                        }],
                    },
                ],
            });
            TypeContext::validate(&raw, &Default::default()).unwrap()
        };
        let context = table("payload");
        let changed = table("renamed");
        assert_ne!(
            encoded(&context, |e| e.type_table()),
            encoded(&changed, |e| e.type_table())
        );
        let first = context
            .active_variant_shape(ast::Type::Defined(6), 0, Default::default())
            .unwrap();
        let second = context
            .active_variant_shape(ast::Type::Defined(6), 1, Default::default())
            .unwrap();
        assert_eq!(first.canonical_hash(), second.canonical_hash());
        assert_ne!(
            encoded(&context, |e| e.shape(&first)),
            encoded(&context, |e| e.shape(&second))
        );
        let mut budget = Budget {
            graph: MAX_GRAPH_BYTES,
            ..Budget::default()
        };
        let mut encoder = Encoder {
            bytes: vec![],
            budget: &mut budget,
            context: &context,
        };
        assert!(encoder.shape(&first).is_err());
    }

    #[test]
    fn shared_kir_and_source_region_contracts_encode_operation_and_region_identity() {
        use crate::source_regions::{Case, FunctionSummary, Lifetime, Requirement, Status};
        use kir::{InstructionKind, Value, ValueId};
        let context = crate::type_context::TypeContext::legacy();
        let value = |id| Value {
            id: ValueId(id),
            ty: ast::InterfaceSort::Data(ast::Type::I64),
        };
        let instruction = |kind| encoded(&context, |e| e.instruction(&kind));
        let original = instruction(InstructionKind::SharedUpgrade {
            input: value(0),
            output: value(1),
        });
        for kind in [
            InstructionKind::SharedUnwrap {
                input: value(0),
                output: value(1),
            },
            InstructionKind::SharedUpgrade {
                input: value(2),
                output: value(1),
            },
            InstructionKind::SharedUpgrade {
                input: value(0),
                output: value(2),
            },
            InstructionKind::VariantPayloadBorrow {
                input: value(0),
                output: value(1),
                variant: 0,
            },
        ] {
            assert_ne!(original, instruction(kind));
        }
        let summary = |requirement| FunctionSummary {
            cases: vec![Case {
                entries: vec![],
                targets: vec![],
                requirements: vec![requirement],
                borrowed: vec![],
            }],
            safety: vec![],
            status: Status::Checked,
        };
        let bytes = |summary| encoded(&context, |e| e.region_summary(&summary));
        let original = bytes(summary(Requirement::Outlives(
            Lifetime::Input(0),
            Lifetime::Input(1),
        )));
        assert_ne!(
            original,
            bytes(summary(Requirement::Outlives(
                Lifetime::Input(1),
                Lifetime::Input(0)
            )))
        );
        assert_ne!(
            original,
            bytes(summary(Requirement::Equal(
                Lifetime::Input(0),
                Lifetime::Input(1)
            )))
        );
        assert_ne!(
            original,
            bytes(summary(Requirement::Outlives(
                Lifetime::FunctionRoot,
                Lifetime::Input(1)
            )))
        );
    }

    #[test]
    fn returned_signature_source_and_kir_metadata_bind_exact_cache_bytes() {
        let checked = crate::compile_with_profile(
            "fn loan(in b Buffer<i64>)->in b Buffer<i64> effects []{b}",
            &crate::Limits::default(),
            crate::check::LanguageProfile::ReturnedLoansExperiment0,
        )
        .unwrap();
        let context = checked.type_context();
        let source = &checked.program().functions[0];
        let source_bytes = encoded(context, |e| e.source(source));
        let mut changed = source.clone();
        changed.result_loans[0].as_mut().unwrap().input = 1;
        assert_ne!(source_bytes, encoded(context, |e| e.source(&changed)));
        changed = source.clone();
        changed.input_modes[0] = ast::ParameterMode::InOut;
        assert_ne!(source_bytes, encoded(context, |e| e.source(&changed)));
        let body = &checked.typed_ir.program().functions[0];
        let body_bytes = encoded(context, |e| e.body(body));
        let mut changed = body.clone();
        changed.result_loans[0]
            .as_mut()
            .unwrap()
            .path
            .push(ast::LoanPathStep::RecordField(0));
        assert_ne!(body_bytes, encoded(context, |e| e.body(&changed)));
        // New source metadata does not widen the persistent JIT adapter gate.
        assert!(persistent_key(&checked, b"returned-cache-v2", &names(&["loan"])).is_err());
    }

    #[test]
    fn returned_path_encoding_tags_fields_and_charges_every_tag() {
        use crate::type_context::SharedHandleFamily;
        use ast::{LoanPathStep, ParameterMode, ResultLoan};
        let context = crate::type_context::TypeContext::legacy();
        let mut loan = ResultLoan {
            input: 3,
            path: vec![LoanPathStep::RecordField(7), LoanPathStep::RecordField(11)],
            mode: ParameterMode::In,
        };
        // Independent format oracle: count, presence, input, mode, step count,
        // then one-byte RecordField tag plus big-endian ordinal for each step.
        let mut expected = 1u64.to_be_bytes().to_vec();
        expected.push(1);
        expected.extend_from_slice(&3u64.to_be_bytes());
        expected.push(ParameterMode::In as u8);
        expected.extend_from_slice(&2u64.to_be_bytes());
        for ordinal in [7u64, 11] {
            expected.push(0);
            expected.extend_from_slice(&ordinal.to_be_bytes());
        }
        assert_eq!(
            encoded(&context, |e| e.result_loans(&[Some(loan.clone())])),
            expected
        );
        for allowance in [expected.len() - 1, expected.len()] {
            let mut budget = Budget {
                bytes: MAX_KEY_BYTES - allowance,
                ..Budget::default()
            };
            let mut encoder = Encoder {
                bytes: Vec::new(),
                budget: &mut budget,
                context: &context,
            };
            let result = encoder.result_loans(&[Some(loan.clone())]);
            assert_eq!(result.is_ok(), allowance == expected.len());
        }
        let mut payload_encodings = BTreeSet::new();
        for family in [
            SharedHandleFamily::LocalStrong,
            SharedHandleFamily::LocalWeak,
            SharedHandleFamily::AtomicStrong,
            SharedHandleFamily::AtomicWeak,
        ] {
            loan.path = vec![LoanPathStep::SharedPayload { family }];
            let mut budget = Budget::default();
            let mut encoder = Encoder {
                bytes: Vec::new(),
                budget: &mut budget,
                context: &context,
            };
            encoder.result_loans(&[Some(loan.clone())]).unwrap();
            let bytes = encoder.bytes;
            assert_eq!(budget.bytes, bytes.len());
            assert!(payload_encodings.insert(bytes));
        }
    }

    #[test]
    fn retained_ast_and_kir_operations_hash_each_control_field() {
        use ast::ParameterMode::{In, InOut};
        let context = crate::type_context::TypeContext::legacy();
        let ast_bytes = |kind| {
            encoded(&context, |e| {
                e.source_block(&vec![ast::Node {
                    kind,
                    span: Span::default(),
                }])
            })
        };
        let original = ast_bytes(ast::NodeKind::FieldBorrow {
            record_type: ast::Type::BufferI64,
            field: 0,
            mode: In,
        });
        for kind in [
            ast::NodeKind::FieldBorrow {
                record_type: ast::Type::BufferI64,
                field: 1,
                mode: In,
            },
            ast::NodeKind::FieldBorrow {
                record_type: ast::Type::I64,
                field: 0,
                mode: In,
            },
            ast::NodeKind::FieldBorrow {
                record_type: ast::Type::BufferI64,
                field: 0,
                mode: InOut,
            },
            ast::NodeKind::FieldBorrowExpr {
                record_type: ast::TypeExpr::Ground(ast::Type::BufferI64),
                field: 0,
                mode: In,
            },
            ast::NodeKind::FieldBorrowExpr {
                record_type: ast::TypeExpr::Parameter(0),
                field: 0,
                mode: In,
            },
            ast::NodeKind::FieldBorrowExpr {
                record_type: ast::TypeExpr::Application(0),
                field: 0,
                mode: In,
            },
        ] {
            assert_ne!(original, ast_bytes(kind));
        }
        let value = |id| kir::Value {
            id: kir::ValueId(id),
            ty: ast::InterfaceSort::Data(ast::Type::BufferI64),
        };
        let bytes = |kind| encoded(&context, |e| e.instruction(&kind));
        let original = bytes(kir::InstructionKind::ViewBorrow {
            input: value(0),
            output: value(1),
            path: vec![],
            mode: In,
        });
        for kind in [
            kir::InstructionKind::ViewBorrow {
                input: value(2),
                output: value(1),
                path: vec![],
                mode: In,
            },
            kir::InstructionKind::ViewBorrow {
                input: value(0),
                output: value(2),
                path: vec![],
                mode: In,
            },
            kir::InstructionKind::ViewBorrow {
                input: value(0),
                output: value(1),
                path: vec![0],
                mode: In,
            },
            kir::InstructionKind::ViewBorrow {
                input: value(0),
                output: value(1),
                path: vec![],
                mode: InOut,
            },
            kir::InstructionKind::ViewMove {
                input: value(0),
                output: value(1),
                mode: In,
            },
            kir::InstructionKind::ViewEnd {
                input: value(0),
                conditional: false,
            },
            kir::InstructionKind::ViewAdopt { input: value(0) },
        ] {
            assert_ne!(original, bytes(kind));
        }
        assert_ne!(
            bytes(kir::InstructionKind::ViewEnd {
                input: value(0),
                conditional: false
            }),
            bytes(kir::InstructionKind::ViewEnd {
                input: value(0),
                conditional: true
            })
        );
        assert_ne!(
            bytes(kir::InstructionKind::ViewAdopt { input: value(0) }),
            bytes(kir::InstructionKind::ViewAdopt { input: value(1) })
        );
    }

    #[test]
    fn authenticated_resource_handoffs_bind_all_places_loans_paths_regions_and_shapes() {
        use ownership::{
            BlockId, BorrowedResultExit, LoanId, LoanKind, Op, Place, Region, ReturnedLoanCall,
            ReturnedLoanEdges,
        };
        let context = crate::type_context::TypeContext::legacy();
        let shape = context
            .ownership_shape(ast::Type::BufferI64, Default::default())
            .unwrap();
        let bytes = |op| encoded(&context, |e| e.operation(&op));
        let call = |ordinal, place, path, loan, kind, region| Op::CallReturnedLoans {
            contract: ReturnedLoanCall::new(
                vec![(0, Place(0), LoanId(0), LoanKind::Exclusive, Region(0))],
                vec![(
                    ordinal,
                    Place(place),
                    path,
                    LoanId(loan),
                    kind,
                    Region(region),
                )],
                vec![Place(3)],
                vec![(Place(4), shape.clone())],
            ),
        };
        let original = bytes(call(0, 1, vec![], 1, LoanKind::Shared, 0));
        for op in [
            call(1, 1, vec![], 1, LoanKind::Shared, 0),
            call(0, 2, vec![], 1, LoanKind::Shared, 0),
            call(0, 1, vec![0], 1, LoanKind::Shared, 0),
            call(0, 1, vec![], 2, LoanKind::Shared, 0),
            call(0, 1, vec![], 1, LoanKind::Exclusive, 0),
            call(0, 1, vec![], 1, LoanKind::Shared, 1),
            Op::CallReturnedLoans {
                contract: ReturnedLoanCall::new(
                    vec![(1, Place(0), LoanId(0), LoanKind::Exclusive, Region(0))],
                    vec![(0, Place(1), vec![], LoanId(1), LoanKind::Shared, Region(0))],
                    vec![Place(3)],
                    vec![(Place(4), shape.clone())],
                ),
            },
            Op::CallReturnedLoans {
                contract: ReturnedLoanCall::new(
                    vec![(0, Place(0), LoanId(0), LoanKind::Exclusive, Region(0))],
                    vec![(0, Place(1), vec![], LoanId(1), LoanKind::Shared, Region(0))],
                    vec![Place(5)],
                    vec![(Place(4), shape.clone())],
                ),
            },
            Op::CallReturnedLoans {
                contract: ReturnedLoanCall::new(
                    vec![(0, Place(0), LoanId(0), LoanKind::Exclusive, Region(0))],
                    vec![(0, Place(1), vec![], LoanId(1), LoanKind::Shared, Region(0))],
                    vec![Place(3)],
                    vec![(Place(5), shape.clone())],
                ),
            },
        ] {
            assert_ne!(original, bytes(op));
        }
        let exit = |path| Op::ReturnBorrowedResults {
            contract: BorrowedResultExit::new(vec![(Place(1), Place(0), path, LoanKind::Shared)]),
        };
        assert_ne!(bytes(exit(vec![])), bytes(exit(vec![0])));
        let edge = |target, loan| Op::BindReturnedEdges {
            contract: ReturnedLoanEdges::new(
                vec![(Place(0), Place(1), LoanId(loan))],
                BlockId(target),
            ),
        };
        assert_ne!(bytes(edge(0, 0)), bytes(edge(1, 0)));
        assert_ne!(bytes(edge(0, 0)), bytes(edge(0, 1)));
        assert_ne!(
            bytes(Op::EndView {
                place: Place(0),
                conditional: false
            }),
            bytes(Op::EndView {
                place: Place(0),
                conditional: true
            })
        );
        assert_ne!(
            bytes(Op::HideView { place: Place(0) }),
            bytes(Op::HideView { place: Place(1) })
        );
        assert_ne!(
            bytes(Op::HideView { place: Place(0) }),
            bytes(Op::EndView {
                place: Place(0),
                conditional: true
            })
        );
    }

    #[test]
    fn persistent_key_binds_compatibility_profile_source_definitions_and_every_record() {
        use crate::check::LanguageProfile::*;
        let build = |source: &str, profile| {
            crate::compile_with_profile(source, &crate::Limits::default(), profile).unwrap()
        };
        let base_source = "fn a()->i64 effects []{1} fn b()->i64 effects []{2}";
        let program = build(base_source, RowEffectsExperiment0);
        let both = names(&["a", "b"]);
        let compatibility = b"compat-v1-with-several-bytes".to_vec();
        let base = persistent_key(&program, &compatibility, &both).unwrap();
        assert_eq!(
            base,
            persistent_key(&program, &compatibility, &both).unwrap()
        );
        let mut keys = BTreeSet::new();
        assert!(keys.insert(base));
        // Every compatibility byte, and the compatibility length, is part of the key.
        for index in 0..compatibility.len() {
            let mut changed = compatibility.clone();
            changed[index] ^= 1;
            assert!(
                keys.insert(persistent_key(&program, &changed, &both).unwrap()),
                "compatibility byte {index}"
            );
        }
        for changed in [
            &compatibility[..compatibility.len() - 1],
            &[&compatibility[..], b"!"].concat()[..],
        ] {
            assert!(keys.insert(persistent_key(&program, changed, &both).unwrap()));
        }
        // Selected definitions: either subset, and the full set, are distinct objects.
        for subset in [names(&["a"]), names(&["b"])] {
            assert!(keys.insert(persistent_key(&program, &compatibility, &subset).unwrap()));
        }
        // Checked profile, body, name, signature, effect row, added function and
        // source layout/comments each select a different object.
        for (source, profile) in [
            (base_source, AnnotatedGenericsExperiment0),
            (
                "fn a()->i64 effects []{3} fn b()->i64 effects []{2}",
                RowEffectsExperiment0,
            ),
            (
                "fn a()->i64 effects []{1} fn c()->i64 effects []{2}",
                RowEffectsExperiment0,
            ),
            (
                "fn a()->i32 effects []{1i32} fn b()->i64 effects []{2}",
                RowEffectsExperiment0,
            ),
            (
                "fn a()->i64 effects [trap]{1} fn b()->i64 effects []{2}",
                RowEffectsExperiment0,
            ),
            (
                "fn a()->i64 effects []{1} fn b()->i64 effects []{2} fn c()->i64 effects []{3}",
                RowEffectsExperiment0,
            ),
            (
                " fn a()->i64 effects []{1} fn b()->i64 effects []{2}",
                RowEffectsExperiment0,
            ),
            (
                "fn a()->i64 effects []{1} fn b()->i64 effects []{2} # x",
                RowEffectsExperiment0,
            ),
        ] {
            let changed = build(source, profile);
            let definitions: BTreeSet<String> = changed.signatures().keys().cloned().collect();
            assert!(
                keys.insert(persistent_key(&changed, &compatibility, &definitions).unwrap()),
                "{source} / {profile:?}"
            );
        }
    }

    #[test]
    fn persistent_key_binds_package_source_identity_names_routes_and_text() {
        use crate::modules::{ModuleLimits, ModuleSource, compile_package};
        let key = |root_id: &str, lib_id: &str, alias: &str, lib_text: &str| {
            let lib = ModuleSource {
                id: lib_id.into(),
                name: "lib".into(),
                text: lib_text.into(),
                imports: Default::default(),
            };
            let root = ModuleSource {
                id: root_id.into(),
                name: "app".into(),
                text: format!(
                    "module app; use lib as {alias}; pub fn answer()->i64 {{{alias}.one}} fn main(){{}}"
                ),
                imports: [("lib".to_string(), lib_id.to_string())]
                    .into_iter()
                    .collect(),
            };
            let package = compile_package(root_id, &[root, lib], &ModuleLimits::default()).unwrap();
            let definitions: BTreeSet<String> =
                package.program().signatures().keys().cloned().collect();
            persistent_key(package.program(), b"compat", &definitions).unwrap()
        };
        let lib = "module lib; pub fn one()->i64 {1}";
        let mut keys = BTreeSet::new();
        for (label, key) in [
            ("base", key("app", "lib", "l", lib)),
            ("root source id", key("app2", "lib", "l", lib)),
            ("imported source id", key("app", "lib2", "l", lib)),
            ("written alias", key("app", "lib", "m", lib)),
            (
                "imported body",
                key("app", "lib", "l", &lib.replace("{1}", "{2}")),
            ),
            (
                "imported comment",
                key("app", "lib", "l", &format!("{lib} # note")),
            ),
            (
                "imported whitespace",
                key("app", "lib", "l", &format!(" {lib}")),
            ),
        ] {
            assert!(keys.insert(key), "{label} aliased another package key");
        }
    }
}
