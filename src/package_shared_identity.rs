//! Source-only sharing package contract. Canonical bytes describe checked facts;
//! neither their digest nor a persisted copy can construct execution authority.
use crate::{
    ast::{Literal, LoanPathStep, ParameterMode, SignatureOrigin, Type},
    effects::EffectSet,
    kir::{Edge, InstructionKind as I, Terminator, Value},
    modules::CheckedPackage,
    source::{Diagnostic, Span},
    source_regions as sr,
    type_context::{OwnershipShape, SharedHandleFamily, TypeContext, TypeDefinition as D},
};

pub(super) const CONTRACT: &str = "source-shared-semantic-v1";
pub(super) const REFERENCE_ABI: &str = "reference-source-shared-v2";

fn invalid() -> Diagnostic {
    Diagnostic::new(
        "P104",
        "shared package requires original checked source and sealed resource facts",
        Span::default(),
    )
}
fn budget() -> Diagnostic {
    Diagnostic::new(
        "P200",
        "shared semantic contract byte or allocation budget exhausted",
        Span::default(),
    )
}

struct Encoder {
    bytes: Vec<u8>,
    limit: usize,
}
impl Encoder {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }
    fn raw(&mut self, bytes: &[u8]) -> Result<(), Diagnostic> {
        if self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_none_or(|n| n > self.limit)
        {
            return Err(budget());
        }
        self.bytes.try_reserve(bytes.len()).map_err(|_| budget())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    fn tag(&mut self, tag: u8) -> Result<(), Diagnostic> {
        self.raw(&[tag])
    }
    fn number(&mut self, n: usize) -> Result<(), Diagnostic> {
        self.raw(&u64::try_from(n).map_err(|_| budget())?.to_le_bytes())
    }
    fn data(&mut self, bytes: &[u8]) -> Result<(), Diagnostic> {
        self.number(bytes.len())?;
        self.raw(bytes)
    }
    fn text(&mut self, text: &str) -> Result<(), Diagnostic> {
        self.data(text.as_bytes())
    }
    fn path(&mut self, path: &[usize]) -> Result<(), Diagnostic> {
        self.number(path.len())?;
        for n in path {
            self.number(*n)?;
        }
        Ok(())
    }
    fn ty(&mut self, context: &TypeContext, ty: Type) -> Result<(), Diagnostic> {
        self.raw(&context.hash_of(ty).map_err(|_| invalid())?)
    }
    fn descriptor(&mut self, context: &TypeContext, index: usize) -> Result<(), Diagnostic> {
        let id = context.type_id(index).ok_or_else(invalid)?;
        self.raw(&context.canonical_hash(&id).map_err(|_| invalid())?)
    }
    fn expression(
        &mut self,
        context: &TypeContext,
        catalogue: Option<&crate::constructors::Catalogue>,
        expression: crate::ast::TypeExpr,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        use crate::{
            ast::TypeExpr,
            constructors::{ApplicationTarget, Intrinsic},
        };
        if depth > 256 {
            return Err(budget());
        }
        match expression {
            TypeExpr::Ground(ty) => {
                self.tag(0)?;
                self.ty(context, ty)?;
            }
            TypeExpr::Parameter(ordinal) => {
                self.tag(1)?;
                self.tag(ordinal)?;
            }
            TypeExpr::Application(index) => {
                self.tag(2)?;
                let catalogue = catalogue.ok_or_else(invalid)?;
                let application = catalogue.applications.get(index).ok_or_else(invalid)?;
                match application.target {
                    ApplicationTarget::Nominal(index) => {
                        self.tag(0)?;
                        let declaration = catalogue.declarations.get(index).ok_or_else(invalid)?;
                        self.raw(&declaration.source_digest)?;
                        self.text(&declaration.name)?;
                    }
                    ApplicationTarget::Intrinsic(intrinsic) => {
                        self.tag(1)?;
                        self.tag(match intrinsic {
                            Intrinsic::LocalShared => 0,
                            Intrinsic::LocalWeak => 1,
                            Intrinsic::AtomicShared => 2,
                            Intrinsic::AtomicWeak => 3,
                            Intrinsic::LocalUpgrade => 4,
                            Intrinsic::AtomicUpgrade => 5,
                            Intrinsic::LocalUnwrap => 6,
                            Intrinsic::AtomicUnwrap => 7,
                            Intrinsic::Atomic | Intrinsic::ThreadAtomic => return Err(invalid()),
                        })?;
                    }
                }
                self.number(application.arguments.len())?;
                for argument in &application.arguments {
                    self.expression(context, Some(catalogue), *argument, depth + 1)?;
                }
            }
        }
        Ok(())
    }
    fn mode(&mut self, mode: ParameterMode) -> Result<(), Diagnostic> {
        self.tag(match mode {
            ParameterMode::Copy => 0,
            ParameterMode::In => 1,
            ParameterMode::InOut => 2,
            ParameterMode::Take => 3,
        })
    }
    fn effects(&mut self, effects: EffectSet) -> Result<(), Diagnostic> {
        self.number(effects.iter().count())?;
        for effect in effects.iter() {
            self.text(effect.name())?;
        }
        Ok(())
    }
    fn values(&mut self, context: &TypeContext, values: &[Value]) -> Result<(), Diagnostic> {
        self.number(values.len())?;
        for value in values {
            self.number(value.id.0)?;
            self.ty(context, value.ty.data().ok_or_else(invalid)?)?;
        }
        Ok(())
    }
    fn shape(&mut self, shape: &OwnershipShape, depth: usize) -> Result<(), Diagnostic> {
        if depth > 256 {
            return Err(budget());
        }
        self.raw(&shape.canonical_hash())?;
        match shape.active_variant() {
            None => self.tag(0)?,
            Some(tag) => {
                self.tag(1)?;
                self.number(tag)?;
            }
        }
        // Shared handles remain opaque leaves, including recursive weak edges.
        self.number(shape.field_count())?;
        for index in 0..shape.field_count() {
            self.shape(&shape.field(index).ok_or_else(invalid)?, depth + 1)?;
        }
        Ok(())
    }
    fn lifetime(&mut self, lifetime: sr::Lifetime) -> Result<(), Diagnostic> {
        match lifetime {
            sr::Lifetime::CpuCapture(_) => Err(invalid()),
            sr::Lifetime::FunctionRoot => self.tag(0),
            sr::Lifetime::Input(ordinal) => {
                self.tag(1)?;
                self.number(ordinal)
            }
        }
    }
    fn requirements(&mut self, requirements: &[sr::Requirement]) -> Result<(), Diagnostic> {
        self.number(requirements.len())?;
        for requirement in requirements {
            match requirement {
                sr::Requirement::StrictOutlives(_, _) => return Err(invalid()),
                sr::Requirement::Equal(a, b) => {
                    self.tag(0)?;
                    self.lifetime(*a)?;
                    self.lifetime(*b)?;
                }
                sr::Requirement::Outlives(a, b) => {
                    self.tag(1)?;
                    self.lifetime(*a)?;
                    self.lifetime(*b)?;
                }
            }
        }
        Ok(())
    }
    fn entries(&mut self, entries: &[(usize, OwnershipShape)]) -> Result<(), Diagnostic> {
        self.number(entries.len())?;
        for (ordinal, shape) in entries {
            self.number(*ordinal)?;
            self.shape(shape, 0)?;
        }
        Ok(())
    }
    fn case(&mut self, case: &sr::Case) -> Result<(), Diagnostic> {
        self.entries(&case.entries)?;
        self.number(case.targets.len())?;
        for storage in &case.targets {
            match storage.target {
                sr::Target::OwnedResult(ordinal) => {
                    self.tag(0)?;
                    self.number(ordinal)?;
                }
                sr::Target::MutablePoststate(ordinal) => {
                    self.tag(1)?;
                    self.number(ordinal)?;
                }
            }
            self.shape(&storage.shape, 0)?;
            self.lifetime(storage.root)?;
            self.number(storage.leaves.len())?;
            for (path, lifetime) in &storage.leaves {
                self.path(path)?;
                self.lifetime(*lifetime)?;
            }
        }
        self.requirements(&case.requirements)?;
        self.number(case.borrowed.len())?;
        for borrowed in &case.borrowed {
            self.number(borrowed.result_ordinal)?;
            self.number(borrowed.input_ordinal)?;
            self.tag(match borrowed.kind {
                crate::ownership::LoanKind::Shared => 0,
                crate::ownership::LoanKind::Exclusive => 1,
            })?;
            self.shape(&borrowed.shape, 0)?;
            self.path(&borrowed.path)?;
            self.number(borrowed.payload.len())?;
            for payload in &borrowed.payload {
                self.shape(&payload.handle, 0)?;
                self.shape(&payload.shape, 0)?;
                self.path(&payload.path)?;
            }
        }
        Ok(())
    }
    fn summary(&mut self, summary: &sr::FunctionSummary) -> Result<(), Diagnostic> {
        self.tag(match summary.status {
            sr::Status::Unresolved => return Err(invalid()),
            sr::Status::NoNormalReturn => 0,
            sr::Status::Checked => 1,
        })?;
        // A joint case is indivisible: never flatten correlated exits or loans.
        let mut cases = Vec::new();
        cases
            .try_reserve(summary.cases.len())
            .map_err(|_| budget())?;
        let mut remaining = self.limit.saturating_sub(self.bytes.len());
        for case in &summary.cases {
            let mut encoded = Self::new(remaining);
            encoded.case(case)?;
            remaining = remaining
                .checked_sub(encoded.bytes.len())
                .ok_or_else(budget)?;
            cases.push(encoded.bytes);
        }
        cases.sort_unstable();
        cases.dedup();
        self.number(cases.len())?;
        for case in cases {
            self.data(&case)?;
        }
        self.number(summary.safety.len())?;
        for (entries, requirements) in &summary.safety {
            self.entries(entries)?;
            self.requirements(requirements)?;
        }
        Ok(())
    }
    fn edge(&mut self, context: &TypeContext, edge: &Edge) -> Result<(), Diagnostic> {
        self.number(edge.target.0)?;
        self.values(context, &edge.arguments)
    }
    fn instruction(&mut self, context: &TypeContext, instruction: &I) -> Result<(), Diagnostic> {
        // Explicit tags, not Rust discriminants or Debug output. All operands and
        // outputs retain SSA coordinates; all nominal types use canonical keys.
        let tag = match instruction {
            I::Cpu(_) => return Err(invalid()),
            I::SharedNew { .. } => 0,
            I::SharedRetain { .. } => 1,
            I::SharedPayloadBorrow { .. } => 2,
            I::SharedDowngrade { .. } => 3,
            I::SharedUpgrade { .. } => 4,
            I::SharedUnwrap { .. } => 5,
            I::WeakEmpty { .. } => 6,
            I::WeakRetain { .. } => 7,
            I::SharedDrop { .. } => 8,
            I::ViewBorrow { .. } => 9,
            I::ViewMove { .. } => 10,
            I::ViewEnd { .. } => 11,
            I::ViewAdopt { .. } => 12,
            I::VariantConstruct { .. } => 13,
            I::VariantTest { .. } => 14,
            I::VariantPayload { .. } => 15,
            I::VariantPayloadBorrow { .. } => 16,
            I::OctetLiteral { .. } => 17,
            I::OctetOperation { .. } => 18,
            I::OctetProjectBegin { .. } => 19,
            I::OctetProjectEnd { .. } => 20,
            I::OwnerFieldTake { .. } => 21,
            I::OwnerFieldInit { .. } => 22,
            I::OwnerFieldReplace { .. } => 23,
            I::OwnerRecordConstruct { .. } => 24,
            I::OwnerMove { .. } => 25,
            I::OwnerDrop { .. } => 26,
            I::OwnerRecordField { .. } => 27,
            I::FieldProjectBegin { .. } => 28,
            I::FieldProjectEnd { .. } => 29,
            I::RecordConstruct { .. } => 30,
            I::RecordField { .. } => 31,
            I::BufferNew { .. } => 32,
            I::BufferMove { .. } => 33,
            I::BufferLen { .. } => 34,
            I::BufferGet { .. } => 35,
            I::BufferSet { .. } => 36,
            I::BufferDrop { .. } => 37,
            I::Constant { .. } => 38,
            I::Binary { .. } => 39,
            I::Unary { .. } => 40,
            I::Cast { .. } => 41,
            I::Call { .. } => 42,
            I::ForeignCall { .. } => return Err(invalid()),
            I::Print { .. } => 44,
        };
        self.tag(tag)?;
        self.values(context, &instruction.operands())?;
        self.values(context, &instruction.outputs())?;
        match instruction {
            I::ViewBorrow { path, mode, .. } => {
                self.path(path)?;
                self.mode(*mode)?;
            }
            I::ViewMove { mode, .. } => self.mode(*mode)?,
            I::ViewEnd { conditional, .. }
            | I::OwnerDrop { conditional, .. }
            | I::BufferDrop { conditional, .. } => self.tag(u8::from(*conditional))?,
            I::VariantConstruct { variant, .. }
            | I::VariantTest { variant, .. }
            | I::VariantPayload { variant, .. }
            | I::VariantPayloadBorrow { variant, .. } => self.number(*variant)?,
            I::OctetLiteral { data, .. } => {
                self.tag(u8::from(data.is_text()))?;
                self.data(data.bytes())?;
            }
            I::OctetOperation { operation, .. } => {
                use crate::octets::Operation::*;
                self.tag(match operation {
                    TextLen => 0,
                    BytesLen => 1,
                    TextByte => 2,
                    BytesByte => 3,
                    TextScalars => 4,
                    TextScalar => 5,
                    TextCopy => 6,
                    BytesCopy => 7,
                    TextSlice => 8,
                    BytesSlice => 9,
                    Decode => 10,
                    Encode => 11,
                    TextPrint => 12,
                })?;
            }
            I::OctetProjectBegin { region, .. }
            | I::OctetProjectEnd { region, .. }
            | I::FieldProjectEnd { region, .. } => self.raw(&region.to_le_bytes())?,
            I::OwnerFieldTake { path, .. }
            | I::OwnerFieldInit { path, .. }
            | I::OwnerFieldReplace { path, .. } => self.path(path)?,
            I::OwnerRecordField { field, .. } | I::RecordField { field, .. } => {
                self.number(*field)?
            }
            I::FieldProjectBegin {
                field,
                mode,
                region,
                ..
            } => {
                self.number(*field)?;
                self.mode(*mode)?;
                self.raw(&region.to_le_bytes())?;
            }
            I::Constant { value, .. } => match value {
                Literal::I64(n) => {
                    self.tag(0)?;
                    self.raw(&n.to_le_bytes())?;
                }
                Literal::I32(n) => {
                    self.tag(1)?;
                    self.raw(&n.to_le_bytes())?;
                }
                Literal::Bool(n) => {
                    self.tag(2)?;
                    self.tag(u8::from(*n))?;
                }
                Literal::F32(n) => {
                    self.tag(3)?;
                    self.raw(&n.to_bits().to_le_bytes())?;
                }
                Literal::F64(n) => {
                    self.tag(4)?;
                    self.raw(&n.to_bits().to_le_bytes())?;
                }
            },
            I::Binary { op, .. } => self.text(op.word())?,
            I::Unary { op, .. } => self.tag(match op {
                crate::kir::UnaryOp::Neg => 0,
                crate::kir::UnaryOp::Not => 1,
            })?,
            I::Call { callee, .. } => self.text(callee)?,
            I::Print { newline, .. } => self.tag(u8::from(*newline))?,
            I::SharedNew { .. }
            | I::SharedRetain { .. }
            | I::SharedPayloadBorrow { .. }
            | I::SharedDowngrade { .. }
            | I::SharedUpgrade { .. }
            | I::SharedUnwrap { .. }
            | I::WeakEmpty { .. }
            | I::WeakRetain { .. }
            | I::SharedDrop { .. }
            | I::ViewAdopt { .. }
            | I::OwnerRecordConstruct { .. }
            | I::OwnerMove { .. }
            | I::RecordConstruct { .. }
            | I::BufferNew { .. }
            | I::BufferMove { .. }
            | I::BufferLen { .. }
            | I::BufferGet { .. }
            | I::BufferSet { .. }
            | I::Cast { .. } => {}
            I::ForeignCall { .. } | I::Cpu(_) => return Err(invalid()),
        }
        Ok(())
    }
}

fn family(family: SharedHandleFamily) -> u8 {
    match family {
        SharedHandleFamily::LocalStrong => 0,
        SharedHandleFamily::LocalWeak => 1,
        SharedHandleFamily::AtomicStrong => 2,
        SharedHandleFamily::AtomicWeak => 3,
    }
}

/// Encode the finite sealed descriptor inventory. References use canonical keys;
/// recursive weak edges never recursively expand their descriptor closure.
fn types(out: &mut Encoder, context: &TypeContext, definitions: &[D]) -> Result<(), Diagnostic> {
    let mut order = Vec::new();
    if definitions.len() > out.limit {
        return Err(budget());
    }
    order
        .try_reserve_exact(definitions.len())
        .map_err(|_| budget())?;
    for index in 0..definitions.len() {
        let id = context.type_id(index).ok_or_else(invalid)?;
        order.push((context.canonical_hash(&id).map_err(|_| invalid())?, index));
    }
    order.sort_unstable();
    out.number(order.len())?;
    for (hash, index) in order {
        out.raw(&hash)?;
        let id = context.type_id(index).ok_or_else(invalid)?;
        let caps = context.capabilities(&id).map_err(|_| invalid())?;
        for cap in [
            caps.copy,
            caps.transfer,
            caps.share,
            caps.numeric,
            caps.integer,
        ] {
            out.tag(u8::from(cap))?;
        }
        match &definitions[index] {
            D::Primitive(ty) => {
                out.tag(0)?;
                out.tag(crate::type_context::primitive_tag(*ty).ok_or_else(invalid)?)?;
            }
            D::Record { identity, fields } => {
                out.tag(1)?;
                nominal(out, context, identity)?;
                fields_contract(out, context, fields)?;
            }
            D::TaggedUnion { identity, variants } => {
                out.tag(2)?;
                nominal(out, context, identity)?;
                out.number(variants.len())?;
                for variant in variants {
                    out.text(&variant.name)?;
                    fields_contract(out, context, &variant.fields)?;
                }
            }
            D::OwnedText => out.tag(3)?,
            D::OwnedBytes => out.tag(4)?,
            D::ProcessAtomic { .. } | D::ThreadAtomic { .. } => return Err(invalid()),
            D::LocalShared { payload } => {
                out.tag(5)?;
                out.descriptor(context, *payload)?;
            }
            D::LocalWeak { payload } => {
                out.tag(6)?;
                out.descriptor(context, *payload)?;
            }
            D::AtomicShared { payload } => {
                out.tag(7)?;
                out.descriptor(context, *payload)?;
            }
            D::AtomicWeak { payload } => {
                out.tag(8)?;
                out.descriptor(context, *payload)?;
            }
            D::LocalUpgrade { payload } => {
                out.tag(9)?;
                out.descriptor(context, *payload)?;
            }
            D::AtomicUpgrade { payload } => {
                out.tag(10)?;
                out.descriptor(context, *payload)?;
            }
            D::LocalUnwrap { payload } => {
                out.tag(11)?;
                out.descriptor(context, *payload)?;
            }
            D::AtomicUnwrap { payload } => {
                out.tag(12)?;
                out.descriptor(context, *payload)?;
            }
        }
    }
    Ok(())
}
fn nominal(
    out: &mut Encoder,
    context: &TypeContext,
    identity: &crate::type_context::NominalIdentity,
) -> Result<(), Diagnostic> {
    out.raw(&identity.source_digest)?;
    out.text(&identity.declaration)?;
    out.number(identity.arguments.len())?;
    for argument in &identity.arguments {
        out.descriptor(context, *argument)?;
    }
    Ok(())
}
fn fields_contract(
    out: &mut Encoder,
    context: &TypeContext,
    fields: &[crate::type_context::Field],
) -> Result<(), Diagnostic> {
    out.number(fields.len())?;
    for field in fields {
        out.text(&field.name)?;
        out.descriptor(context, field.ty)?;
    }
    Ok(())
}

pub(super) fn derive(
    package: &CheckedPackage,
    limits: &str,
    identity: &super::BuildIdentity,
    physical: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, Diagnostic> {
    let checked = package.program();
    let source = checked.source_witness().ok_or_else(invalid)?;
    if !checked.profile().is_shared() || source.root_id() != Some(package.root()) {
        return Err(invalid());
    }
    let verified = &checked.typed_ir;
    let context = verified.type_context();
    let mut out = Encoder::new(max_bytes);
    out.text(CONTRACT)?;
    out.text(checked.profile().name())?;
    out.text(identity.compiler_sha256())?;
    out.text(identity.target().name())?;
    out.text(limits)?;
    out.data(physical)?;
    out.text(package.root())?;
    out.text(package.entry())?;
    // Exact source and route authority remains separate from semantic type keys.
    // Bind captured source digests rather than duplicating arbitrary source text.
    out.number(source.raw_sources().count())?;
    for unit in source.raw_sources() {
        out.text(unit.source_id().ok_or_else(invalid)?)?;
        out.text(unit.source_name().ok_or_else(invalid)?)?;
        out.raw(&sha2::Sha256::digest(unit.text().as_bytes()))?;
        out.number(unit.routes().len())?;
        for (route, destination) in unit.routes() {
            out.text(route)?;
            out.text(destination)?;
        }
    }
    types(&mut out, context, &verified.program().types.types)?;
    out.number(package.symbols().len())?;
    for symbol in package.symbols() {
        out.text(&symbol.source_id)?;
        out.text(&symbol.name)?;
        out.text(&symbol.internal_name)?;
        out.tag(u8::from(symbol.public))?;
        out.tag(u8::from(symbol.foreign))?;
        out.tag(u8::from(
            symbol.source_id == package.root()
                && !symbol.foreign
                && (symbol.public || symbol.name == "main"),
        ))?;
    }
    if let Some(generics) = checked.generics() {
        out.tag(1)?;
        let catalogue = generics.constructors();
        if let Some(catalogue) = catalogue {
            out.tag(1)?;
            out.number(catalogue.declarations.len())?;
            for declaration in &catalogue.declarations {
                out.raw(&declaration.source_digest)?;
                out.text(&declaration.name)?;
                out.tag(u8::from(declaration.tagged_union))?;
                out.tag(u8::from(declaration.public))?;
                out.number(declaration.binders.len())?;
                for binder in &declaration.binders {
                    out.text(&binder.name)?;
                    out.tag(binder.bounds.bits())?;
                }
                out.number(declaration.fields.len())?;
                for field in &declaration.fields {
                    out.text(&field.name)?;
                    out.tag(u8::from(field.public))?;
                    out.expression(context, Some(catalogue), field.expression, 0)?;
                }
            }
        } else {
            out.tag(0)?;
        }
        out.number(generics.templates().len())?;
        for template in generics.templates() {
            out.text(template.name())?;
            out.number(template.parameters().len())?;
            for (name, bounds) in template.parameters() {
                out.text(name)?;
                // CapabilitySet owns its normalized stable conjunction bits.
                out.tag(bounds.bits())?;
            }
            out.number(template.inputs().len())?;
            for expression in template.inputs() {
                out.expression(
                    context,
                    catalogue,
                    expression.data().ok_or_else(invalid)?,
                    0,
                )?;
            }
            out.number(template.outputs().len())?;
            for expression in template.outputs() {
                out.expression(
                    context,
                    catalogue,
                    expression.data().ok_or_else(invalid)?,
                    0,
                )?;
            }
            out.effects(template.declared_effects())?;
            out.number(template.input_modes().len())?;
            for mode in template.input_modes() {
                out.mode(*mode)?;
            }
            out.number(template.result_loans().len())?;
            for relation in template.result_loans() {
                match relation {
                    None => out.tag(0)?,
                    Some(relation) => {
                        out.tag(1)?;
                        out.number(relation.input)?;
                        out.mode(relation.mode)?;
                        out.number(relation.path.len())?;
                        for step in &relation.path {
                            match step {
                                LoanPathStep::RecordField(index) => {
                                    out.tag(0)?;
                                    out.number(*index)?;
                                }
                                LoanPathStep::SharedPayload { family: f } => {
                                    out.tag(1)?;
                                    out.tag(family(*f))?;
                                }
                            }
                        }
                    }
                }
            }
        }
        out.number(generics.instances().len())?;
        for instance in generics.instances() {
            let template = generics
                .templates()
                .iter()
                .find(|template| template.declaration() == instance.declaration())
                .ok_or_else(invalid)?;
            out.text(template.name())?;
            out.text(instance.symbol())?;
            out.number(instance.type_arguments().len())?;
            for argument in instance.type_arguments() {
                out.ty(context, *argument)?;
            }
        }
    } else {
        out.tag(0)?;
    }
    out.number(verified.program().functions.len())?;
    for function in &verified.program().functions {
        out.text(&function.name)?;
        out.number(function.inputs.len())?;
        for (ty, mode) in function.inputs.iter().zip(&function.input_modes) {
            out.ty(context, ty.data().ok_or_else(invalid)?)?;
            out.mode(*mode)?;
        }
        out.number(function.outputs.len())?;
        for (ty, relation) in function.outputs.iter().zip(&function.result_loans) {
            out.ty(context, ty.data().ok_or_else(invalid)?)?;
            match relation {
                None => out.tag(0)?,
                Some(relation) => {
                    out.tag(1)?;
                    out.number(relation.input)?;
                    out.mode(relation.mode)?;
                    out.number(relation.path.len())?;
                    for step in &relation.path {
                        match step {
                            LoanPathStep::RecordField(index) => {
                                out.tag(0)?;
                                out.number(*index)?;
                            }
                            LoanPathStep::SharedPayload { family: f } => {
                                out.tag(1)?;
                                out.tag(family(*f))?;
                            }
                        }
                    }
                }
            }
        }
        let interface = verified
            .program()
            .source_interfaces
            .get(&function.name)
            .ok_or_else(invalid)?;
        out.tag(match interface.signature_origin {
            SignatureOrigin::Explicit => 0,
            SignatureOrigin::Inferred => 1,
            SignatureOrigin::Specialized => 2,
        })?;
        out.tag(u8::from(interface.export_allowed))?;
        match interface.declared_effects {
            None => out.tag(0)?,
            Some(effects) => {
                out.tag(1)?;
                out.effects(effects)?;
            }
        }
        let effects = checked
            .effects()
            .and_then(|r| r.functions.get(&function.name))
            .ok_or_else(invalid)?;
        out.effects(effects.body)?;
        out.effects(effects.interface)?;
        let resource = verified
            .resource_ir()
            .functions()
            .get(&function.name)
            .ok_or_else(invalid)?;
        out.summary(resource.certificate().source_region_summary())?;
        out.number(function.entry.0)?;
        out.number(function.blocks.len())?;
        for block in &function.blocks {
            out.number(block.id.0)?;
            out.values(context, &block.parameters)?;
            out.number(block.instructions.len())?;
            for instruction in &block.instructions {
                out.instruction(context, &instruction.kind)?;
            }
            match &block.terminator {
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. } => {
                    return Err(invalid());
                }
                Terminator::TagSwitch { input, cases } => {
                    out.tag(0)?;
                    out.values(context, &[*input])?;
                    out.number(cases.len())?;
                    for (tag, edge) in cases {
                        out.number(*tag)?;
                        out.edge(context, edge)?;
                    }
                }
                Terminator::Jump(edge) => {
                    out.tag(1)?;
                    out.edge(context, edge)?;
                }
                Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } => {
                    out.tag(2)?;
                    out.values(context, &[*condition])?;
                    out.edge(context, then_edge)?;
                    out.edge(context, else_edge)?;
                }
                Terminator::Return(values) => {
                    out.tag(3)?;
                    out.values(context, values)?;
                }
                Terminator::Trap { .. } => out.tag(4)?,
            }
        }
    }
    Ok(out.bytes)
}

use sha2::Digest;

#[cfg(test)]
mod cpu_lifetime_refusal_tests {
    use super::*;

    #[test]
    fn old_shared_contract_refuses_cpu_capture_lifetimes_and_strict_requirements() {
        let mut encoder = Encoder::new(1024);
        assert_eq!(
            encoder
                .lifetime(sr::Lifetime::CpuCapture(0))
                .unwrap_err()
                .code,
            "P104"
        );
        for requirement in [
            sr::Requirement::StrictOutlives(sr::Lifetime::CpuCapture(0), sr::Lifetime::Input(0)),
            sr::Requirement::StrictOutlives(sr::Lifetime::Input(0), sr::Lifetime::Input(1)),
            sr::Requirement::Equal(sr::Lifetime::CpuCapture(0), sr::Lifetime::Input(0)),
            sr::Requirement::Outlives(sr::Lifetime::Input(0), sr::Lifetime::CpuCapture(0)),
        ] {
            let mut encoder = Encoder::new(1024);
            assert_eq!(
                encoder.requirements(&[requirement]).unwrap_err().code,
                "P104"
            );
        }
    }
}
