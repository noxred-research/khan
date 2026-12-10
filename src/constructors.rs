//! Bounded source constructor catalogue and ground elaboration. No source
//! authority is granted by validating caller-supplied metadata.
use crate::{
    Diagnostic, Limits, Span,
    ast::{CapabilitySet, Type, TypeConstraint, TypeExpr, TypeParameter},
    type_context::{Field, NominalIdentity, RawTypeTable, TypeDefinition, Variant},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstructorField {
    pub name: String,
    pub expression: TypeExpr,
    pub span: Span,
    pub name_span: Span,
    pub type_span: Span,
    pub public: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstructorDeclaration {
    pub tagged_union: bool,
    pub name: String,
    pub source_digest: [u8; 32],
    pub binders: Vec<TypeParameter>,
    pub fields: Vec<ConstructorField>,
    pub span: Span,
    pub public: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Intrinsic {
    LocalShared,
    LocalWeak,
    AtomicShared,
    AtomicWeak,
    LocalUpgrade,
    AtomicUpgrade,
    LocalUnwrap,
    AtomicUnwrap,
    Atomic,
    ThreadAtomic,
}
impl Intrinsic {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "LocalShared" => Self::LocalShared,
            "LocalWeak" => Self::LocalWeak,
            "AtomicShared" => Self::AtomicShared,
            "AtomicWeak" => Self::AtomicWeak,
            "LocalUpgrade" => Self::LocalUpgrade,
            "AtomicUpgrade" => Self::AtomicUpgrade,
            "LocalUnwrap" => Self::LocalUnwrap,
            "AtomicUnwrap" => Self::AtomicUnwrap,
            _ => return None,
        })
    }
    pub(crate) fn parse_cpu(name: &str) -> Option<Self> {
        match name {
            "Atomic" => Some(Self::Atomic),
            "ThreadAtomic" => Some(Self::ThreadAtomic),
            _ => Self::parse(name),
        }
    }
    pub fn definition(self, payload: usize) -> TypeDefinition {
        match self {
            Self::LocalShared => TypeDefinition::LocalShared { payload },
            Self::LocalWeak => TypeDefinition::LocalWeak { payload },
            Self::AtomicShared => TypeDefinition::AtomicShared { payload },
            Self::AtomicWeak => TypeDefinition::AtomicWeak { payload },
            Self::LocalUpgrade => TypeDefinition::LocalUpgrade { payload },
            Self::AtomicUpgrade => TypeDefinition::AtomicUpgrade { payload },
            Self::LocalUnwrap => TypeDefinition::LocalUnwrap { payload },
            Self::AtomicUnwrap => TypeDefinition::AtomicUnwrap { payload },
            Self::Atomic => TypeDefinition::ProcessAtomic {
                scalar: ground_index(payload),
            },
            Self::ThreadAtomic => TypeDefinition::ThreadAtomic {
                scalar: ground_index(payload),
            },
        }
    }
    pub(crate) fn local(self) -> bool {
        matches!(
            self,
            Self::LocalShared | Self::LocalWeak | Self::LocalUpgrade | Self::LocalUnwrap
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApplicationTarget {
    Nominal(usize),
    Intrinsic(Intrinsic),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Application {
    pub target: ApplicationTarget,
    pub arguments: Vec<TypeExpr>,
    pub span: Span,
}
impl Application {
    pub(crate) fn nominal(&self) -> Result<usize, Diagnostic> {
        match self.target {
            ApplicationTarget::Nominal(index) => Ok(index),
            ApplicationTarget::Intrinsic(_) => Err(error(
                "intrinsic source types have no executable constructor authority",
                self.span,
            )),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroundInstance {
    pub constructor: usize,
    pub arguments: Vec<Type>,
    pub ty: Type,
}
#[derive(Clone, Debug, Default)]
pub struct Catalogue {
    pub declarations: Vec<ConstructorDeclaration>,
    pub applications: Vec<Application>,
    pub instances: Vec<GroundInstance>,
    pub(crate) shared_source: bool,
    pub(crate) cpu_source: bool,
    builder: Builder,
}
#[derive(Clone, Debug, Default)]
struct Builder {
    initialized: bool,
    bytes: usize,
    work: usize,
    indexed: usize,
    keys: BTreeMap<(usize, Vec<Type>), usize>,
}
impl PartialEq for Catalogue {
    fn eq(&self, other: &Self) -> bool {
        self.declarations == other.declarations
            && self.applications == other.applications
            && self.instances == other.instances
    }
}
impl Eq for Catalogue {}

fn error(message: &str, span: Span) -> Diagnostic {
    Diagnostic::new("DT001", message, span)
}
fn exhausted(span: Span) -> Diagnostic {
    Diagnostic::new(
        "DT900",
        "constructor metadata/work/depth limit exceeded",
        span,
    )
}
fn ground_index(index: usize) -> Type {
    match index {
        0 => Type::I64,
        1 => Type::I32,
        2 => Type::Bool,
        3 => Type::F32,
        4 => Type::F64,
        5 => Type::BufferI64,
        _ => Type::Defined(index),
    }
}

/// Complete raw intrinsic metadata family; source checking authenticates every row.
pub(crate) fn control_family(
    expression: crate::ast::ControlExpr,
) -> [Option<crate::ast::ControlExpr>; 4] {
    use crate::ast::ControlExpr as C;
    match expression {
        C::Task(worker) | C::TaskSpawn(worker) | C::TaskOutcome(worker) => [
            Some(C::Task(worker.clone())),
            Some(C::TaskSpawn(worker.clone())),
            Some(C::TaskOutcome(worker)),
            Some(C::TaskError),
        ],
        C::Sender(payload)
        | C::Receiver(payload)
        | C::ChannelSend(payload)
        | C::ChannelReceive(payload) => [
            Some(C::Sender(payload)),
            Some(C::Receiver(payload)),
            Some(C::ChannelSend(payload)),
            Some(C::ChannelReceive(payload)),
        ],
        C::TaskError => [Some(C::TaskError), None, None, None],
    }
}

pub(crate) fn operation_control(
    operation: &crate::ast::CpuOperation,
) -> Option<crate::ast::ControlExpr> {
    use crate::ast::{ControlExpr, CpuMatchKind, CpuOperation};
    match operation {
        CpuOperation::Spawn { worker, .. } => Some(ControlExpr::TaskSpawn(worker.clone())),
        CpuOperation::ChannelNew { payload, .. } | CpuOperation::Channel { payload, .. } => {
            Some(ControlExpr::Sender(*payload))
        }
        CpuOperation::Join
        | CpuOperation::ErrorPropagate
        | CpuOperation::Match {
            kind: CpuMatchKind::TaskSpawn | CpuMatchKind::TaskOutcome,
            ..
        } => Some(ControlExpr::TaskError),
        CpuOperation::Scope { .. }
        | CpuOperation::Cancel { .. }
        | CpuOperation::CancelCurrent
        | CpuOperation::Cancelled
        | CpuOperation::WaitCancelled
        | CpuOperation::Atomic { .. }
        | CpuOperation::Match {
            kind: CpuMatchKind::ChannelSend | CpuMatchKind::ChannelReceive,
            ..
        } => None,
    }
}

/// Ground only interface metadata. Raw table entries never grant source authority.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ground_interface(
    expression: crate::ast::InterfaceExpr,
    expressions: &[crate::ast::ControlExpr],
    controls: &mut Vec<crate::ast::ControlType>,
    catalogue: &mut Catalogue,
    arguments: Option<&[Type]>,
    table: &mut RawTypeTable,
    limits: &Limits,
    span: Span,
) -> Result<crate::ast::InterfaceSort, Diagnostic> {
    use crate::ast::{ControlExpr, ControlType, InterfaceExpr, InterfaceSort, WorkerReference};
    let control = match expression {
        InterfaceExpr::Data(expression) => {
            return catalogue
                .ground(expression, arguments, table, limits, span)
                .map(InterfaceSort::Data);
        }
        InterfaceExpr::Control(reference) => expressions
            .get(reference.0)
            .ok_or_else(|| error("invalid control expression reference", span))?,
    };
    if !catalogue.cpu_source {
        return Err(error("control interfaces require the CPU profile", span));
    }
    let bytes = match control {
        ControlExpr::Task(worker)
        | ControlExpr::TaskSpawn(worker)
        | ControlExpr::TaskOutcome(worker) => {
            128usize.saturating_add(worker.callee.len()).saturating_add(
                worker
                    .type_arguments
                    .len()
                    .saturating_mul(std::mem::size_of::<Type>()),
            )
        }
        _ => 128,
    };
    catalogue.admit(bytes, controls.len().saturating_add(1), limits, span)?;
    let mut ground = |expression| catalogue.ground(expression, arguments, table, limits, span);
    let control = match control {
        ControlExpr::Task(worker)
        | ControlExpr::TaskSpawn(worker)
        | ControlExpr::TaskOutcome(worker) => {
            let worker = WorkerReference {
                callee: worker.callee.clone(),
                type_arguments: worker
                    .type_arguments
                    .iter()
                    .map(|expression| ground(*expression))
                    .collect::<Result<Vec<_>, _>>()?,
                span: worker.span,
            };
            match control {
                ControlExpr::Task(_) => ControlType::Task(worker),
                ControlExpr::TaskSpawn(_) => ControlType::TaskSpawn(worker),
                _ => ControlType::TaskOutcome(worker),
            }
        }
        ControlExpr::Sender(payload) => ControlType::Sender(ground(*payload)?),
        ControlExpr::Receiver(payload) => ControlType::Receiver(ground(*payload)?),
        ControlExpr::ChannelSend(payload) => ControlType::ChannelSend(ground(*payload)?),
        ControlExpr::ChannelReceive(payload) => ControlType::ChannelReceive(ground(*payload)?),
        ControlExpr::TaskError => ControlType::TaskError,
    };
    if let Some(index) = controls.iter().position(|entry| entry == &control) {
        return Ok(InterfaceSort::Control(crate::ast::ControlRef(index)));
    }
    if controls.len() >= limits.max_tokens.min(65_536) {
        return Err(exhausted(span));
    }
    let index = controls.len();
    controls.push(control);
    Ok(InterfaceSort::Control(crate::ast::ControlRef(index)))
}

fn instance_parts(
    definition: &TypeDefinition,
    union: bool,
    span: Span,
) -> Result<(&NominalIdentity, Vec<Field>), Diagnostic> {
    match definition {
        TypeDefinition::Record { identity, fields } if !union => Ok((identity, fields.clone())),
        TypeDefinition::TaggedUnion { identity, variants } if union => {
            let mut fields = Vec::with_capacity(variants.len());
            for variant in variants {
                if variant.fields.len() != 1 || variant.fields[0].name != "payload" {
                    return Err(error("invalid single-payload variant constructor", span));
                }
                fields.push(Field {
                    name: variant.name.clone(),
                    ty: variant.fields[0].ty,
                });
            }
            Ok((identity, fields))
        }
        _ => Err(error("constructor kind does not match its instance", span)),
    }
}
fn canonical_ground(ty: Type, table: &RawTypeTable, span: Span) -> Result<(), Diagnostic> {
    if table.types.get(index(ty)).is_some_and(|definition| {
        matches!(
            definition,
            TypeDefinition::ProcessAtomic { .. } | TypeDefinition::ThreadAtomic { .. }
        )
    }) {
        return Err(error(
            "numeric atomic descriptors have no source constructor authority",
            span,
        ));
    }
    if table
        .types
        .get(index(ty))
        .is_some_and(TypeDefinition::is_shared_descriptor)
    {
        return Err(error(
            "shared descriptors have no source constructor authority",
            span,
        ));
    }
    match (ty, table.types.get(index(ty))) {
        (Type::Defined(_), Some(TypeDefinition::Primitive(_))) | (_, None) => {
            Err(error("invalid or noncanonical ground type", span))
        }
        (Type::Defined(_), Some(_)) => Ok(()),
        (primitive, Some(TypeDefinition::Primitive(actual))) if primitive == *actual => Ok(()),
        _ => Err(error("noncanonical primitive ground type", span)),
    }
}
fn index(ty: Type) -> usize {
    match ty {
        Type::Defined(i) => i,
        _ => crate::type_context::primitive_tag(ty).expect("primitive") as usize,
    }
}
pub fn bound_implies(actual: CapabilitySet, required: CapabilitySet) -> bool {
    actual.implies(required)
}
struct Budget {
    work: usize,
    cap: usize,
    depth: usize,
}
impl Budget {
    fn new(limits: &Limits) -> Self {
        Self {
            work: 0,
            cap: limits.max_steps.min(16_000_000),
            depth: limits.max_depth.min(128),
        }
    }
    fn charge(&mut self, n: usize, span: Span) -> Result<(), Diagnostic> {
        self.work = self
            .work
            .checked_add(n)
            .filter(|w| *w <= self.cap)
            .ok_or_else(|| exhausted(span))?;
        Ok(())
    }
}

impl Catalogue {
    pub(crate) fn admit(
        &mut self,
        cost: usize,
        work: usize,
        limits: &Limits,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.builder.initialized {
            self.metadata(limits, span)?;
            self.builder.bytes = self.metadata_bytes();
            self.builder.initialized = true;
        }
        self.builder.work = self
            .builder
            .work
            .checked_add(work)
            .filter(|n| *n <= limits.max_steps.min(16_000_000))
            .ok_or_else(|| exhausted(span))?;
        self.builder.bytes = self
            .builder
            .bytes
            .checked_add(cost)
            .filter(|n| *n <= 1_048_576)
            .ok_or_else(|| exhausted(span))?;
        Ok(())
    }
    fn metadata_bytes(&self) -> usize {
        self.declarations
            .iter()
            .map(|d| {
                256 + d.name.len()
                    + d.binders.iter().map(|b| 128 + b.name.len()).sum::<usize>()
                    + d.fields.iter().map(|f| 128 + f.name.len()).sum::<usize>()
            })
            .sum::<usize>()
            + self
                .applications
                .iter()
                .map(|a| 64 + a.arguments.len() * 16)
                .sum::<usize>()
            + self
                .instances
                .iter()
                .map(|i| 64 + i.arguments.len() * 16)
                .sum::<usize>()
    }
    pub(crate) fn reserve_field(
        &mut self,
        name_bytes: usize,
        limits: &Limits,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.admit(128 + name_bytes, 1, limits, span)
    }
    pub(crate) fn set_reserved_fields(
        &mut self,
        constructor: usize,
        fields: Vec<ConstructorField>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let declaration = self
            .declarations
            .get_mut(constructor)
            .ok_or_else(|| error("invalid constructor", span))?;
        if !declaration.fields.is_empty() {
            return Err(error("constructor fields already collected", span));
        }
        declaration.fields = fields;
        Ok(())
    }
    pub fn construction_work(&self) -> usize {
        self.builder.work
    }
    pub fn clone_cost(&self, limits: &Limits) -> Result<usize, Diagnostic> {
        self.metadata(limits, Span::default())?;
        let cost = self
            .metadata_bytes()
            .checked_add(
                self.builder
                    .keys
                    .iter()
                    .map(|((_, a), _)| 64 + a.len() * 16)
                    .sum::<usize>(),
            )
            .ok_or_else(|| exhausted(Span::default()))?;
        Ok(cost)
    }
    pub fn capabilities(
        &self,
        ty: Type,
        table: &RawTypeTable,
        limits: &Limits,
        span: Span,
    ) -> Result<crate::type_context::Capabilities, Diagnostic> {
        self.capabilities_with_work(ty, table, limits, span)
            .map(|(caps, _)| caps)
    }
    /// Query the reachable ground type; this grants no checked-source authority.
    /// Whole-table source admission remains the responsibility of `validate`.
    /// Shared-source queries validate the whole graph and report its charged work.
    pub fn capabilities_with_work(
        &self,
        ty: Type,
        table: &RawTypeTable,
        limits: &Limits,
        span: Span,
    ) -> Result<(crate::type_context::Capabilities, usize), Diagnostic> {
        if self.shared_source {
            let mut context_limits = crate::type_context::TypeContextLimits::default();
            context_limits.max_work = context_limits.max_work.min(limits.max_steps);
            let (context, work) =
                crate::type_context::TypeContext::validate_with_work(table, &context_limits)
                    .map_err(|error| crate::check::type_context_error(error, span))?;
            return Ok((
                context
                    .capabilities_of(ty)
                    .map_err(|error| crate::check::type_context_error(error, span))?,
                work,
            ));
        }
        let mut budget = Budget::new(limits);
        let capabilities = derive_capabilities(ty, table, &mut budget, span)?;
        Ok((capabilities, budget.work))
    }

    pub(crate) fn loan_expression_is_copy(
        &mut self,
        expression: TypeExpr,
        table: &RawTypeTable,
        limits: &Limits,
        span: Span,
        depth: usize,
        binders: &[crate::ast::TypeParameter],
    ) -> Result<bool, Diagnostic> {
        self.admit(0, 1, limits, span)?;
        if depth >= limits.max_depth.min(128) {
            return Err(exhausted(span));
        }
        match expression {
            TypeExpr::Parameter(at) => Ok(binders
                .get(at as usize)
                .is_some_and(|binder| binder.bounds.contains(TypeConstraint::Copy))),
            TypeExpr::Ground(ty) => Ok(self.capabilities(ty, table, limits, span)?.copy),
            TypeExpr::Application(at) => {
                let app = self
                    .applications
                    .get(at)
                    .ok_or_else(|| error("invalid symbolic loan application", span))?
                    .clone();
                if matches!(app.target, ApplicationTarget::Intrinsic(_)) {
                    return Ok(false);
                }
                let expressions: Vec<_> = self.declarations[app.nominal()?]
                    .fields
                    .iter()
                    .map(|field| field.expression)
                    .collect();
                for expression in expressions {
                    let field =
                        self.loan_substitute(expression, &app.arguments, limits, span, 0)?;
                    if !self.loan_expression_is_copy(
                        field,
                        table,
                        limits,
                        span,
                        depth + 1,
                        binders,
                    )? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    pub(crate) fn shared_payload_expression(
        &self,
        expression: TypeExpr,
        table: &RawTypeTable,
    ) -> Option<(crate::type_context::SharedHandleFamily, TypeExpr)> {
        use crate::type_context::SharedHandleFamily as F;
        match expression {
            TypeExpr::Application(at) => {
                let application = self.applications.get(at)?;
                let family = match application.target {
                    ApplicationTarget::Intrinsic(Intrinsic::LocalShared) => F::LocalStrong,
                    ApplicationTarget::Intrinsic(Intrinsic::AtomicShared) => F::AtomicStrong,
                    _ => return None,
                };
                (application.arguments.len() == 1).then(|| (family, application.arguments[0]))
            }
            TypeExpr::Ground(Type::Defined(at)) => {
                let (family, payload) = match table.types.get(at)? {
                    TypeDefinition::LocalShared { payload } => (F::LocalStrong, *payload),
                    TypeDefinition::AtomicShared { payload } => (F::AtomicStrong, *payload),
                    _ => return None,
                };
                let ty = if payload < 6 {
                    [
                        Type::I64,
                        Type::I32,
                        Type::Bool,
                        Type::F32,
                        Type::F64,
                        Type::BufferI64,
                    ][payload]
                } else {
                    Type::Defined(payload)
                };
                Some((family, TypeExpr::Ground(ty)))
            }
            _ => None,
        }
    }

    /// Resolve a symbolic nominal field without guessing a binder's storage type.
    pub(crate) fn loan_field(
        &mut self,
        expression: TypeExpr,
        name: &str,
        table: &RawTypeTable,
        limits: &Limits,
        span: Span,
    ) -> Result<(usize, TypeExpr), Diagnostic> {
        self.admit(0, name.len().saturating_add(1), limits, span)?;
        match expression {
            TypeExpr::Ground(Type::Defined(at)) => {
                let Some(TypeDefinition::Record { fields, .. }) = table.types.get(at) else {
                    return Err(error("returned loan path requires a record", span));
                };
                let field = fields
                    .iter()
                    .position(|f| f.name == name)
                    .ok_or_else(|| error("unknown returned loan field", span))?;
                let ty = match table.types.get(fields[field].ty) {
                    Some(TypeDefinition::Primitive(ty)) => *ty,
                    Some(_) => Type::Defined(fields[field].ty),
                    None => return Err(error("invalid returned loan field type", span)),
                };
                Ok((field, TypeExpr::Ground(ty)))
            }
            TypeExpr::Application(at) => {
                let app = self
                    .applications
                    .get(at)
                    .ok_or_else(|| error("invalid returned loan application", span))?
                    .clone();
                let declaration = &self.declarations[app.nominal()?];
                if declaration.tagged_union {
                    return Err(error("returned loan paths cannot cross variants", span));
                }
                let field = declaration
                    .fields
                    .iter()
                    .position(|f| f.name == name)
                    .ok_or_else(|| error("unknown returned loan field", span))?;
                let expression = declaration.fields[field].expression;
                let expression =
                    self.loan_substitute(expression, &app.arguments, limits, span, 0)?;
                Ok((field, expression))
            }
            _ => Err(error("returned loan path requires a known record", span)),
        }
    }

    fn loan_substitute(
        &mut self,
        expression: TypeExpr,
        arguments: &[TypeExpr],
        limits: &Limits,
        span: Span,
        depth: usize,
    ) -> Result<TypeExpr, Diagnostic> {
        self.admit(0, 1, limits, span)?;
        if depth >= limits.max_depth.min(128) {
            return Err(exhausted(span));
        }
        match expression {
            TypeExpr::Ground(_) => Ok(expression),
            TypeExpr::Parameter(at) => arguments
                .get(at as usize)
                .copied()
                .ok_or_else(|| error("invalid returned loan binder", span)),
            TypeExpr::Application(at) => {
                let app = self
                    .applications
                    .get(at)
                    .ok_or_else(|| error("invalid returned loan application", span))?
                    .clone();
                let substituted = app
                    .arguments
                    .iter()
                    .map(|expression| {
                        self.loan_substitute(*expression, arguments, limits, span, depth + 1)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                match app.target {
                    ApplicationTarget::Nominal(constructor) => {
                        self.application(constructor, substituted, span, limits)
                    }
                    ApplicationTarget::Intrinsic(intrinsic) if self.shared_source => {
                        self.intrinsic_application(intrinsic, substituted, span, limits)
                    }
                    ApplicationTarget::Intrinsic(_) => Err(error(
                        "intrinsic loan substitution requires source sharing",
                        span,
                    )),
                }
            }
        }
    }

    pub fn application(
        &mut self,
        constructor: usize,
        arguments: Vec<TypeExpr>,
        span: Span,
        limits: &Limits,
    ) -> Result<TypeExpr, Diagnostic> {
        let declaration = self
            .declarations
            .get(constructor)
            .ok_or_else(|| error("invalid constructor identity", span))?;
        if arguments.len() != declaration.binders.len() {
            return Err(error("constructor application has wrong arity", span));
        }
        if self.applications.len() >= limits.max_tokens.min(65_536) || arguments.len() > 8 {
            return Err(exhausted(span));
        }
        self.admit(64 + arguments.len() * 16, 1 + arguments.len(), limits, span)?;
        self.applications.push(Application {
            target: ApplicationTarget::Nominal(constructor),
            arguments,
            span,
        });
        Ok(TypeExpr::Application(self.applications.len() - 1))
    }
    pub(crate) fn intrinsic_application(
        &mut self,
        intrinsic: Intrinsic,
        arguments: Vec<TypeExpr>,
        span: Span,
        limits: &Limits,
    ) -> Result<TypeExpr, Diagnostic> {
        if arguments.len() != 1 {
            return Err(error("intrinsic type requires exactly one argument", span));
        }
        if self.applications.len() >= limits.max_tokens.min(65_536) {
            return Err(exhausted(span));
        }
        self.admit(80, 2, limits, span)?;
        self.applications.push(Application {
            target: ApplicationTarget::Intrinsic(intrinsic),
            arguments,
            span,
        });
        Ok(TypeExpr::Application(self.applications.len() - 1))
    }
    fn metadata(&self, limits: &Limits, span: Span) -> Result<(), Diagnostic> {
        let mut n = 0usize;
        if self.declarations.len() > limits.max_functions.min(4090)
            || self.instances.len() > 4090
            || self.applications.len() > limits.max_tokens.min(65_536)
        {
            return Err(exhausted(span));
        }
        for d in &self.declarations {
            n = n.saturating_add(256 + d.name.len());
            for b in &d.binders {
                n = n.saturating_add(128 + b.name.len());
                if n > 1_048_576 {
                    return Err(exhausted(span));
                }
            }
            for f in &d.fields {
                n = n.saturating_add(128 + f.name.len());
                if n > 1_048_576 {
                    return Err(exhausted(span));
                }
            }
            if n > 1_048_576 {
                return Err(exhausted(span));
            }
        }
        for a in &self.applications {
            n = n.saturating_add(64 + a.arguments.len() * 16);
            if n > 1_048_576 {
                return Err(exhausted(span));
            }
        }
        for i in &self.instances {
            n = n.saturating_add(64 + i.arguments.len() * 16);
            if n > 1_048_576 {
                return Err(exhausted(span));
            }
        }
        if n > 1_048_576 {
            return Err(exhausted(span));
        }
        Ok(())
    }
    pub fn validate(&self, table: &RawTypeTable, limits: &Limits) -> Result<(), Diagnostic> {
        self.metadata(limits, Span::default())?;
        if self.shared_source {
            return crate::shared_source_types::validate_executable_catalogue(self, table, limits);
        }
        let mut budget = Budget::new(limits);
        let context = crate::type_context::TypeContext::validate(
            table,
            &crate::type_context::TypeContextLimits {
                max_work: limits.max_steps.clamp(1, 16_000_000),
                ..Default::default()
            },
        )
        .map_err(|e| crate::check::type_context_error(e, Span::default()))?;
        if context.has_numeric_cells() {
            return Err(error(
                "numeric atomic descriptors have no source constructor authority, including unused entries",
                Span::default(),
            ));
        }
        if context.has_shared_descriptors() {
            return Err(error(
                "shared/weak and intrinsic outcome descriptors have no source constructor authority, including unused entries",
                Span::default(),
            ));
        }
        let mut names = BTreeSet::new();
        let mut identities = BTreeSet::new();
        let mut graph = vec![BTreeSet::new(); self.declarations.len()];
        for (owner, d) in self.declarations.iter().enumerate() {
            budget.charge(1 + d.fields.len() + d.binders.len(), d.span)?;
            if d.name.is_empty()
                || d.name.len() > 256
                || d.binders.len() > 8
                || d.fields.len() > limits.max_stack_items.min(4096)
                || !identities.insert((d.source_digest, d.name.as_str()))
            {
                return Err(error(
                    "invalid or duplicate constructor declaration",
                    d.span,
                ));
            }
            names.clear();
            for b in &d.binders {
                if b.bounds.legacy_constraint().is_none() {
                    return Err(error(
                        "capability set is not supported by executable profiles",
                        b.span,
                    ));
                }
                if b.name.is_empty() || !names.insert(b.name.as_str()) {
                    return Err(error("invalid or duplicate constructor binder", b.span));
                }
            }
            names.clear();
            let mut active = BTreeSet::new();
            for f in &d.fields {
                if f.name.is_empty() || f.name.len() > 256 || !names.insert(f.name.as_str()) {
                    return Err(error("invalid or duplicate constructor field", f.span));
                }
                let mut pending = vec![(f.expression, 0usize)];
                while let Some((e, depth)) = pending.pop() {
                    budget.charge(1, f.type_span)?;
                    if depth > budget.depth {
                        return Err(exhausted(f.type_span));
                    }
                    match e {
                        TypeExpr::Ground(t) => {
                            let caps = context
                                .capabilities_of(t)
                                .map_err(|e| crate::check::type_context_error(e, f.type_span))?;
                            if !caps.copy
                                && !context
                                    .executable_owner(t)
                                    .map_err(|e| crate::check::type_context_error(e, f.type_span))?
                            {
                                return Err(Diagnostic::new(
                                    "DT002",
                                    "owned constructor fields are not admitted",
                                    f.type_span,
                                ));
                            }
                        }
                        TypeExpr::Parameter(i) => {
                            if i as usize >= d.binders.len() {
                                return Err(error(
                                    "parameter is outside its declaration",
                                    f.type_span,
                                ));
                            }
                        }
                        TypeExpr::Application(i) => {
                            if !active.insert(i) {
                                continue;
                            }
                            let a = self
                                .applications
                                .get(i)
                                .ok_or_else(|| error("invalid application handle", f.type_span))?;
                            let target = self
                                .declarations
                                .get(a.nominal()?)
                                .ok_or_else(|| error("invalid constructor handle", a.span))?;
                            if a.arguments.len() != target.binders.len() {
                                return Err(error(
                                    "constructor application has wrong arity",
                                    a.span,
                                ));
                            }
                            graph[owner].insert(a.nominal()?);
                            for (arg, binder) in a.arguments.iter().zip(&target.binders) {
                                if !self.expression_satisfies(
                                    *arg,
                                    &d.binders,
                                    binder.bounds,
                                    &context,
                                    &mut budget,
                                    a.span,
                                )? {
                                    return Err(Diagnostic::new(
                                        "G002",
                                        "constructor argument does not satisfy its declared bound",
                                        a.span,
                                    ));
                                }
                            }
                            pending.extend(a.arguments.iter().map(|e| (*e, depth + 1)));
                        }
                    }
                }
            }
        }
        // One topological pass validates all raw application handles and
        // computes depth; backward edges prevent cycles without expanding DAGs.
        let mut depths = Vec::with_capacity(self.applications.len());
        for (i, a) in self.applications.iter().enumerate() {
            budget.charge(1 + a.arguments.len(), a.span)?;
            if a.nominal()? >= self.declarations.len()
                || a.arguments.len() != self.declarations[a.nominal()?].binders.len()
            {
                return Err(error("invalid application arena", a.span));
            }
            let mut depth = 0usize;
            for arg in &a.arguments {
                match arg {
                    TypeExpr::Ground(t) => {
                        context
                            .capabilities_of(*t)
                            .map_err(|e| crate::check::type_context_error(e, a.span))?;
                    }
                    TypeExpr::Parameter(i) if *i >= 8 => {
                        return Err(error("invalid application binder ordinal", a.span));
                    }
                    _ => {}
                }
                if let TypeExpr::Application(next) = arg {
                    if *next >= i {
                        return Err(error(
                            "application arena is not an acyclic backward-reference graph",
                            a.span,
                        ));
                    }
                    depth = depth.max(depths[*next] + 1);
                }
            }
            if depth > budget.depth {
                return Err(exhausted(a.span));
            }
            depths.push(depth);
        }
        let mut complete = BTreeSet::new();
        for start in 0..graph.len() {
            let mut stack = vec![(start, false)];
            let mut active = BTreeSet::new();
            while let Some((at, exit)) = stack.pop() {
                budget.charge(1, self.declarations[at].span)?;
                if exit {
                    active.remove(&at);
                    complete.insert(at);
                    continue;
                }
                if complete.contains(&at) {
                    continue;
                }
                if !active.insert(at) {
                    return Err(error(
                        "infinite by-value constructor recursion",
                        self.declarations[at].span,
                    ));
                }
                stack.push((at, true));
                for dep in graph[at].iter().rev() {
                    stack.push((*dep, false));
                }
            }
        }
        Ok(())
    }
    fn expression_satisfies(
        &self,
        e: TypeExpr,
        binders: &[TypeParameter],
        required: CapabilitySet,
        context: &crate::type_context::TypeContext,
        budget: &mut Budget,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        budget.charge(1, span)?;
        Ok(match e {
            TypeExpr::Ground(t) => {
                let c = context
                    .capabilities_of(t)
                    .map_err(|e| crate::check::type_context_error(e, span))?;
                required.satisfied_by(c)
            }
            TypeExpr::Parameter(i) => binders
                .get(i as usize)
                .is_some_and(|b| bound_implies(b.bounds, required)),
            TypeExpr::Application(i) => {
                let a = self
                    .applications
                    .get(i)
                    .ok_or_else(|| error("invalid application handle", span))?;
                if a.nominal()? >= self.declarations.len() {
                    return Err(error("invalid constructor handle", span));
                }
                required == CapabilitySet::single(TypeConstraint::Copy)
            }
        })
    }
    /// Ground metadata only; a returned index is not a checked-source certificate.
    pub fn ground(
        &mut self,
        expression: TypeExpr,
        arguments: Option<&[Type]>,
        table: &mut RawTypeTable,
        limits: &Limits,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        if self.shared_source {
            self.metadata(limits, span)?;
            return crate::shared_source_types::ground_executable(
                self, expression, arguments, table, limits,
            );
        }
        let argument_count = arguments.map_or(0, <[Type]>::len);
        if argument_count > 8 || self.instances.len() > 4090 {
            return Err(exhausted(span));
        }
        self.admit(0, 1 + argument_count, limits, span)?;
        for ty in arguments.unwrap_or(&[]) {
            canonical_ground(*ty, table, span)?;
        }
        let mut budget = Budget::new(limits);
        budget.work = self.builder.work;
        if self.builder.indexed != self.instances.len() {
            budget.charge(self.instances.len(), span)?;
            self.builder.keys.clear();
            for (at, i) in self.instances.iter().enumerate() {
                if i.arguments.len() > 8 {
                    return Err(exhausted(span));
                }
                budget.charge(i.arguments.len() + 1, span)?;
                if self
                    .builder
                    .keys
                    .insert((i.constructor, i.arguments.clone()), at)
                    .is_some()
                {
                    return Err(error("duplicate constructor instance", span));
                }
            }
            self.builder.indexed = self.instances.len();
        }
        let result = self.ground_inner(expression, arguments, table, limits, span, &mut budget);
        self.builder.work = budget.work;
        result
    }
    fn ground_inner(
        &mut self,
        expression: TypeExpr,
        arguments: Option<&[Type]>,
        table: &mut RawTypeTable,
        _limits: &Limits,
        span: Span,
        budget: &mut Budget,
    ) -> Result<Type, Diagnostic> {
        enum Task {
            Eval(TypeExpr, Vec<Type>, usize),
            Args(usize, usize, usize),
            Record(usize, Vec<Type>, usize),
            Memo(TypeExpr, Vec<Type>),
        }
        let mut tasks = vec![Task::Eval(expression, arguments.unwrap_or(&[]).to_vec(), 0)];
        let mut values = Vec::new();
        let mut active = BTreeSet::new();
        let mut memo = BTreeMap::new();
        while let Some(task) = tasks.pop() {
            budget.charge(1, span)?;
            match task {
                Task::Memo(e, args) => {
                    let ty = *values
                        .last()
                        .ok_or_else(|| error("missing elaboration value", span))?;
                    memo.insert((e, args), ty);
                }
                Task::Eval(e, args, depth) => {
                    if let Some(t) = memo.get(&(e, args.clone())) {
                        values.push(*t);
                        continue;
                    }
                    tasks.push(Task::Memo(e, args.clone()));
                    if depth > budget.depth {
                        return Err(exhausted(span));
                    }
                    match e {
                        TypeExpr::Ground(t) => {
                            canonical_ground(t, table, span)?;
                            values.push(t);
                        }
                        TypeExpr::Parameter(i) => {
                            let selected = *args
                                .get(i as usize)
                                .ok_or_else(|| error("ungrounded constructor parameter", span))?;
                            canonical_ground(selected, table, span)?;
                            values.push(selected);
                        }
                        TypeExpr::Application(i) => {
                            let app = self
                                .applications
                                .get(i)
                                .ok_or_else(|| error("invalid application handle", span))?;
                            budget.charge(app.arguments.len(), span)?;
                            tasks.push(Task::Args(app.nominal()?, app.arguments.len(), depth));
                            for arg in app.arguments.iter().rev() {
                                tasks.push(Task::Eval(*arg, args.clone(), depth + 1));
                            }
                        }
                    }
                }
                Task::Args(ctor, n, depth) => {
                    let d = self
                        .declarations
                        .get(ctor)
                        .ok_or_else(|| error("invalid constructor identity", span))?;
                    if n != d.binders.len() || values.len() < n {
                        return Err(error("constructor argument arity mismatch", span));
                    }
                    let args = values.split_off(values.len() - n);
                    for (t, b) in args.iter().zip(&d.binders) {
                        canonical_ground(*t, table, span)?;
                        let mut caps = crate::type_context::primitive_capabilities(*t);
                        if b.bounds.legacy_constraint() == Some(TypeConstraint::Copy) {
                            caps.copy = is_copy(*t, table, budget, span)?;
                        }
                        let admitted =
                            b.bounds.legacy_constraint().is_some() && b.bounds.satisfied_by(caps);
                        if !admitted {
                            return Err(Diagnostic::new(
                                "G002",
                                "constructor argument violates its bound",
                                span,
                            ));
                        }
                    }
                    if let Some(&at) = self.builder.keys.get(&(ctor, args.clone())) {
                        let instance = self
                            .instances
                            .get(at)
                            .ok_or_else(|| error("stale constructor instance index", span))?;
                        let definition = table.types.get(index(instance.ty)).ok_or_else(|| {
                            error("invalid constructor instance descriptor", span)
                        })?;
                        let (identity, fields) = instance_parts(definition, d.tagged_union, span)?;
                        if instance.constructor != ctor
                            || instance.arguments != args
                            || identity.source_digest != d.source_digest
                            || identity.declaration != d.name
                            || identity.arguments
                                != args.iter().map(|t| index(*t)).collect::<Vec<_>>()
                        {
                            return Err(error("stale constructor instance identity", span));
                        }
                        if fields.len() != d.fields.len() {
                            return Err(error("stale constructor field count", span));
                        }
                        for (actual, f) in fields.iter().zip(&d.fields) {
                            let expected = self.resolve_existing(
                                f.expression,
                                &args,
                                &mut |c, a| {
                                    let at = *self.builder.keys.get(&(c, a.clone())).ok_or_else(
                                        || error("missing ground field instance", span),
                                    )?;
                                    let i = self
                                        .instances
                                        .get(at)
                                        .ok_or_else(|| error("stale ground field index", span))?;
                                    if i.constructor != c || i.arguments != a {
                                        return Err(error("stale ground field key", span));
                                    }
                                    Ok(i.ty)
                                },
                                budget,
                                span,
                            )?;
                            if actual.name != f.name || actual.ty != index(expected) {
                                return Err(error("stale constructor field substitution", span));
                            }
                        }
                        values.push(instance.ty);
                        continue;
                    }
                    if !active.insert(ctor) {
                        return Err(error("infinite by-value constructor recursion", span));
                    }
                    if d.fields.len() > 4096
                        || d.name.len() > 256
                        || d.fields.iter().any(|f| f.name.len() > 256)
                    {
                        return Err(exhausted(span));
                    }
                    let field_cost = d.fields.iter().map(|f| 128 + f.name.len()).sum::<usize>();
                    if self.builder.bytes.saturating_add(field_cost) > 1_048_576 {
                        return Err(exhausted(span));
                    }
                    budget.charge(d.fields.len() + args.len(), span)?;
                    tasks.push(Task::Record(ctor, args.clone(), d.fields.len()));
                    for f in d.fields.iter().rev() {
                        tasks.push(Task::Eval(f.expression, args.clone(), depth + 1));
                    }
                }
                Task::Record(ctor, args, n) => {
                    if values.len() < n || table.types.len() >= 4096 {
                        return Err(exhausted(span));
                    }
                    let fields = values.split_off(values.len() - n);
                    let d = &self.declarations[ctor];
                    if d.name.len() > 256 || d.fields.iter().any(|f| f.name.len() > 256) {
                        return Err(exhausted(span));
                    }
                    budget.charge(1 + args.len() + d.fields.len(), span)?;
                    self.builder.bytes = self
                        .builder
                        .bytes
                        .checked_add(
                            64 + args.len() * 16
                                + 128
                                + d.name.len()
                                + d.fields.iter().map(|f| 64 + f.name.len()).sum::<usize>(),
                        )
                        .filter(|n| *n <= 1_048_576)
                        .ok_or_else(|| exhausted(span))?;
                    let ty = Type::Defined(table.types.len());
                    let identity = NominalIdentity {
                        source_digest: d.source_digest,
                        declaration: d.name.clone(),
                        arguments: args.iter().map(|t| index(*t)).collect(),
                    };
                    let fields: Vec<Field> = d
                        .fields
                        .iter()
                        .zip(fields)
                        .map(|(f, t)| Field {
                            name: f.name.clone(),
                            ty: index(t),
                        })
                        .collect();
                    let definition = if d.tagged_union {
                        TypeDefinition::TaggedUnion {
                            identity,
                            variants: fields
                                .into_iter()
                                .map(|f| Variant {
                                    name: f.name,
                                    fields: vec![Field {
                                        name: "payload".into(),
                                        ty: f.ty,
                                    }],
                                })
                                .collect(),
                        }
                    } else {
                        TypeDefinition::Record { identity, fields }
                    };
                    self.instances.push(GroundInstance {
                        constructor: ctor,
                        arguments: args.clone(),
                        ty,
                    });
                    table.types.push(definition);
                    self.builder
                        .keys
                        .insert((ctor, args), self.instances.len() - 1);
                    self.builder.indexed = self.instances.len();
                    active.remove(&ctor);
                    values.push(ty);
                }
            }
        }
        if values.len() != 1 {
            return Err(error("invalid constructor elaboration stack", span));
        }
        Ok(values[0])
    }
    fn dependency_order(&self, limits: &Limits) -> Result<Vec<usize>, Diagnostic> {
        let mut budget = Budget::new(limits);
        let mut graph = vec![BTreeSet::new(); self.declarations.len()];
        for (ctor, d) in self.declarations.iter().enumerate() {
            let mut pending = d.fields.iter().map(|f| f.expression).collect::<Vec<_>>();
            let mut seen = BTreeSet::new();
            while let Some(e) = pending.pop() {
                budget.charge(1, d.span)?;
                if let TypeExpr::Application(i) = e {
                    if !seen.insert(i) {
                        continue;
                    }
                    let app = self
                        .applications
                        .get(i)
                        .ok_or_else(|| error("invalid field application", d.span))?;
                    graph[ctor].insert(app.nominal()?);
                    pending.extend(app.arguments.iter().copied());
                }
            }
        }
        let mut order = Vec::new();
        let mut complete = BTreeSet::new();
        for (start, declaration) in self.declarations.iter().enumerate().take(graph.len()) {
            let mut pending = vec![(start, false)];
            while let Some((at, exit)) = pending.pop() {
                budget.charge(1, declaration.span)?;
                if complete.contains(&at) {
                    continue;
                }
                if exit {
                    complete.insert(at);
                    order.push(at);
                } else {
                    pending.push((at, true));
                    for next in graph[at].iter().rev() {
                        pending.push((*next, false));
                    }
                }
            }
        }
        Ok(order)
    }
    pub fn seed_zero_arity(
        &mut self,
        table: &mut RawTypeTable,
        limits: &Limits,
    ) -> Result<(), Diagnostic> {
        if self.shared_source {
            for constructor in 0..self.declarations.len() {
                if self.declarations[constructor].binders.is_empty() {
                    let expression =
                        self.application(constructor, Vec::new(), Span::default(), limits)?;
                    self.ground(expression, None, table, limits, Span::default())?;
                }
            }
            return self.validate(table, limits);
        }
        self.validate(table, limits)?;
        let order = self.dependency_order(limits)?;
        let mut zero_types = BTreeMap::new();
        for ctor in 0..self.declarations.len() {
            if self.declarations[ctor].binders.is_empty() {
                let cost = 64 + 128 + self.declarations[ctor].name.len();
                self.admit(cost, 1, limits, self.declarations[ctor].span)?;
                if table.types.len() >= 4096 {
                    return Err(exhausted(self.declarations[ctor].span));
                }
                let d = &self.declarations[ctor];
                let ty = Type::Defined(table.types.len());
                let identity = NominalIdentity {
                    source_digest: d.source_digest,
                    declaration: d.name.clone(),
                    arguments: Vec::new(),
                };
                table.types.push(if d.tagged_union {
                    TypeDefinition::TaggedUnion {
                        identity,
                        variants: d
                            .fields
                            .iter()
                            .map(|f| Variant {
                                name: f.name.clone(),
                                fields: vec![Field {
                                    name: "payload".into(),
                                    ty: 0,
                                }],
                            })
                            .collect(),
                    }
                } else {
                    TypeDefinition::Record {
                        identity,
                        fields: Vec::new(),
                    }
                });
                self.instances.push(GroundInstance {
                    constructor: ctor,
                    arguments: Vec::new(),
                    ty,
                });
                zero_types.insert(ctor, ty);
            }
        }
        for ctor in order {
            if !self.declarations[ctor].binders.is_empty() {
                continue;
            }
            self.admit(
                0,
                self.declarations[ctor].fields.len(),
                limits,
                self.declarations[ctor].span,
            )?;
            let fields = self.declarations[ctor].fields.clone();
            let mut grounded = Vec::new();
            for f in fields {
                let t = self.ground(f.expression, None, table, limits, f.type_span)?;
                grounded.push(Field {
                    name: f.name,
                    ty: index(t),
                });
            }
            let ty = zero_types[&ctor];
            let Type::Defined(at) = ty else {
                unreachable!()
            };
            if let TypeDefinition::Record { fields, .. } = &mut table.types[at] {
                *fields = grounded;
            } else if let TypeDefinition::TaggedUnion { variants, .. } = &mut table.types[at] {
                *variants = grounded
                    .into_iter()
                    .map(|f| Variant {
                        name: f.name,
                        fields: vec![Field {
                            name: "payload".into(),
                            ty: f.ty,
                        }],
                    })
                    .collect();
            }
        }
        self.validate_instances(table, limits)
    }
    pub fn validate_instances(
        &self,
        table: &RawTypeTable,
        limits: &Limits,
    ) -> Result<(), Diagnostic> {
        if self.shared_source {
            // Public metadata can change after the builder caches its admission.
            self.metadata(limits, Span::default())?;
            return crate::shared_source_types::validate_executable_catalogue(self, table, limits);
        }
        self.validate(table, limits)?;
        let mut keys = BTreeSet::new();
        let mut indices = BTreeSet::new();
        let mut budget = Budget::new(limits);
        let lookup = self
            .instances
            .iter()
            .map(|i| ((i.constructor, i.arguments.clone()), i.ty))
            .collect::<BTreeMap<_, _>>();
        budget.charge(self.instances.len(), Span::default())?;
        for i in &self.instances {
            budget.charge(1 + i.arguments.len(), Span::default())?;
            let d = self
                .declarations
                .get(i.constructor)
                .ok_or_else(|| error("invalid instance constructor", Span::default()))?;
            if i.arguments.len() != d.binders.len()
                || !keys.insert((i.constructor, i.arguments.clone()))
                || !indices.insert(index(i.ty))
            {
                return Err(error("duplicate or malformed constructor instance", d.span));
            }
            let definition = table
                .types
                .get(index(i.ty))
                .ok_or_else(|| error("instance descriptor missing", d.span))?;
            let (identity, fields) = instance_parts(definition, d.tagged_union, d.span)?;
            if identity.source_digest != d.source_digest
                || identity.declaration != d.name
                || identity.arguments != i.arguments.iter().map(|t| index(*t)).collect::<Vec<_>>()
                || fields.len() != d.fields.len()
            {
                return Err(error(
                    "instance identity does not match constructor",
                    d.span,
                ));
            }
            for (actual, f) in fields.iter().zip(&d.fields) {
                let expected = self.resolve_existing(
                    f.expression,
                    &i.arguments,
                    &mut |c, a| {
                        lookup
                            .get(&(c, a))
                            .copied()
                            .ok_or_else(|| error("missing ground application origin", f.span))
                    },
                    &mut budget,
                    f.span,
                )?;
                if actual.name != f.name || actual.ty != index(expected) {
                    return Err(error("instance fields do not match substitution", f.span));
                }
            }
            for (t, b) in i.arguments.iter().zip(&d.binders) {
                canonical_ground(*t, table, d.span)?;
                let mut c = crate::type_context::primitive_capabilities(*t);
                if b.bounds.legacy_constraint() == Some(TypeConstraint::Copy) {
                    c.copy = is_copy(*t, table, &mut budget, d.span)?;
                }
                if b.bounds.legacy_constraint().is_none() || !b.bounds.satisfied_by(c) {
                    return Err(Diagnostic::new(
                        "G002",
                        "instance argument violates constructor bound",
                        d.span,
                    ));
                }
            }
        }
        if table
            .types
            .iter()
            .enumerate()
            .skip(6)
            .any(|(n, definition)| {
                !matches!(
                    definition,
                    TypeDefinition::OwnedText | TypeDefinition::OwnedBytes
                ) && !indices.contains(&n)
            })
        {
            return Err(error(
                "ground record has no constructor instance origin",
                Span::default(),
            ));
        }
        Ok(())
    }
    fn resolve_existing<F: FnMut(usize, Vec<Type>) -> Result<Type, Diagnostic>>(
        &self,
        e: TypeExpr,
        args: &[Type],
        lookup: &mut F,
        budget: &mut Budget,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        enum Task {
            Eval(TypeExpr, usize),
            Apply(usize, usize),
            Memo(TypeExpr),
        }
        let mut tasks = vec![Task::Eval(e, 0)];
        let mut values = Vec::new();
        let mut memo = BTreeMap::new();
        while let Some(t) = tasks.pop() {
            budget.charge(1, span)?;
            match t {
                Task::Memo(e) => {
                    let ty = *values
                        .last()
                        .ok_or_else(|| error("missing substitution value", span))?;
                    memo.insert(e, ty);
                }
                Task::Eval(e, depth) => {
                    if let Some(t) = memo.get(&e) {
                        values.push(*t);
                        continue;
                    }
                    tasks.push(Task::Memo(e));
                    if depth > budget.depth {
                        return Err(exhausted(span));
                    }
                    match e {
                        TypeExpr::Ground(t) => values.push(t),
                        TypeExpr::Parameter(i) => values.push(
                            *args
                                .get(i as usize)
                                .ok_or_else(|| error("parameter outside constructor", span))?,
                        ),
                        TypeExpr::Application(i) => {
                            let a = self
                                .applications
                                .get(i)
                                .ok_or_else(|| error("invalid application", span))?;
                            tasks.push(Task::Apply(a.nominal()?, a.arguments.len()));
                            for a in a.arguments.iter().rev() {
                                tasks.push(Task::Eval(*a, depth + 1));
                            }
                        }
                    }
                }
                Task::Apply(c, n) => {
                    if values.len() < n {
                        return Err(error("bad application stack", span));
                    }
                    let arguments = values.split_off(values.len() - n);
                    values.push(lookup(c, arguments)?);
                }
            }
        }
        values
            .pop()
            .ok_or_else(|| error("missing ground field", span))
    }
}
fn is_copy(
    ty: Type,
    table: &RawTypeTable,
    budget: &mut Budget,
    span: Span,
) -> Result<bool, Diagnostic> {
    Ok(derive_capabilities(ty, table, budget, span)?.copy)
}
fn derive_capabilities(
    ty: Type,
    table: &RawTypeTable,
    budget: &mut Budget,
    span: Span,
) -> Result<crate::type_context::Capabilities, Diagnostic> {
    use crate::type_context::Capabilities;
    canonical_ground(ty, table, span)?;
    let mut pending = vec![(index(ty), false)];
    let mut active = BTreeSet::new();
    let mut memo = BTreeMap::new();
    while let Some((at, exit)) = pending.pop() {
        budget.charge(1, span)?;
        if memo.contains_key(&at) {
            continue;
        }
        let definition = table
            .types
            .get(at)
            .ok_or_else(|| error("invalid capability descriptor", span))?;
        if !exit {
            if !active.insert(at) {
                return Err(error("cyclic capability descriptor", span));
            }
            match definition {
                TypeDefinition::Primitive(t) => {
                    memo.insert(at, crate::type_context::primitive_capabilities(*t));
                    active.remove(&at);
                }
                TypeDefinition::OwnedText | TypeDefinition::OwnedBytes => {
                    memo.insert(
                        at,
                        Capabilities {
                            copy: false,
                            transfer: true,
                            share: true,
                            numeric: false,
                            integer: false,
                        },
                    );
                    active.remove(&at);
                }
                TypeDefinition::Record { fields, .. } => {
                    budget.charge(fields.len(), span)?;
                    pending.push((at, true));
                    pending.extend(fields.iter().rev().map(|f| (f.ty, false)));
                }
                TypeDefinition::TaggedUnion { variants, .. } => {
                    let count = variants.iter().map(|v| v.fields.len()).sum::<usize>();
                    budget.charge(count, span)?;
                    pending.push((at, true));
                    for v in variants.iter().rev() {
                        pending.extend(v.fields.iter().rev().map(|f| (f.ty, false)));
                    }
                }
                TypeDefinition::ProcessAtomic { .. } | TypeDefinition::ThreadAtomic { .. } => {
                    return Err(error(
                        "numeric atomic descriptors have no source constructor authority",
                        span,
                    ));
                }
                TypeDefinition::LocalShared { .. }
                | TypeDefinition::LocalWeak { .. }
                | TypeDefinition::AtomicShared { .. }
                | TypeDefinition::AtomicWeak { .. }
                | TypeDefinition::LocalUpgrade { .. }
                | TypeDefinition::AtomicUpgrade { .. }
                | TypeDefinition::LocalUnwrap { .. }
                | TypeDefinition::AtomicUnwrap { .. } => {
                    return Err(error(
                        "shared descriptors have no source constructor authority",
                        span,
                    ));
                }
            }
        } else {
            let mut result = Capabilities {
                copy: true,
                transfer: true,
                share: true,
                numeric: false,
                integer: false,
            };
            let mut meet = |child: usize| -> Result<(), Diagnostic> {
                let c = memo
                    .get(&child)
                    .ok_or_else(|| error("incomplete capability derivation", span))?;
                result.copy &= c.copy;
                result.transfer &= c.transfer;
                result.share &= c.share;
                Ok(())
            };
            match definition {
                TypeDefinition::Record { fields, .. } => {
                    for f in fields {
                        meet(f.ty)?;
                    }
                }
                TypeDefinition::TaggedUnion { variants, .. } => {
                    for v in variants {
                        for f in &v.fields {
                            meet(f.ty)?;
                        }
                    }
                }
                _ => return Err(error("invalid capability traversal", span)),
            }
            memo.insert(at, result);
            active.remove(&at);
        }
    }
    memo.get(&index(ty))
        .copied()
        .ok_or_else(|| error("missing capability result", span))
}
