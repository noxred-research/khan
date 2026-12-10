//! Exact CPU source operand sorts only; no region, resource or execution authority.
use crate::{
    ast::{
        self, ControlRef, ControlType, CpuAtomicOperation, CpuChannelOperation, CpuMatchKind,
        CpuOperation, InterfaceSort, ParameterMode, SignatureOrigin, Type, TypeExpr,
    },
    cpu_atomic_contract::{Order, Scope},
    source::{Diagnostic, Span},
    type_context::TypeContext,
};
use std::collections::{BTreeMap, BTreeSet};

/// Exact source selection key. It is not execution authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkerKey {
    pub(crate) declaration: Option<u32>,
    pub(crate) name: String,
    pub(crate) arguments: Vec<Type>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NormalizedControl {
    Task(WorkerKey),
    TaskSpawn(WorkerKey),
    TaskOutcome(WorkerKey),
    Sender(Type),
    Receiver(Type),
    ChannelSend(Type),
    ChannelReceive(Type),
    TaskError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NormalizedInterfaceSort {
    Data(Type),
    Control(NormalizedControl),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkerRecord {
    key: WorkerKey,
    symbol: String,
    declaration_span: Span,
    origin: Option<crate::generics::DeclarationOrigin>,
    template: Option<crate::generics::TemplateProvenance>,
    inputs: Vec<InterfaceSort>,
    outputs: Vec<InterfaceSort>,
    normalized_inputs: Vec<NormalizedInterfaceSort>,
    normalized_outputs: Vec<NormalizedInterfaceSort>,
    input_modes: Vec<ParameterMode>,
    result_loans: Vec<Option<ast::ResultLoan>>,
    effects: crate::effects::EffectSet,
    bounds: Vec<ast::CapabilitySet>,
}

impl WorkerRecord {
    pub(crate) fn key(&self) -> &WorkerKey {
        &self.key
    }
    pub(crate) fn symbol(&self) -> &str {
        &self.symbol
    }
    pub(crate) fn declaration_span(&self) -> Span {
        self.declaration_span
    }
    pub(crate) fn origin(&self) -> Option<&crate::generics::DeclarationOrigin> {
        self.origin.as_ref()
    }
    pub(crate) fn template(&self) -> Option<&crate::generics::TemplateProvenance> {
        self.template.as_ref()
    }
    pub(crate) fn inputs(&self) -> &[InterfaceSort] {
        &self.inputs
    }
    pub(crate) fn outputs(&self) -> &[InterfaceSort] {
        &self.outputs
    }
    pub(crate) fn input_modes(&self) -> &[ParameterMode] {
        &self.input_modes
    }
    pub(crate) fn result_loans(&self) -> &[Option<ast::ResultLoan>] {
        &self.result_loans
    }
    pub(crate) fn effects(&self) -> crate::effects::EffectSet {
        self.effects
    }
    pub(crate) fn bounds(&self) -> &[ast::CapabilitySet] {
        &self.bounds
    }
}

/// Descriptive records bound to exact data/control tables, never a source permit.
#[derive(Clone, Debug)]
pub(crate) struct WorkerInstances {
    source_identity: Option<crate::generics::SourceIdentity>,
    source_sha256: Option<String>,
    context: TypeContext,
    limits: super::Limits,
    controls: Vec<ControlType>,
    records: BTreeMap<String, BTreeMap<Vec<Type>, WorkerRecord>>,
}

impl WorkerInstances {
    /// Attach the sealed original source unit to every declaration record.
    pub(crate) fn bind_original_source(
        &mut self,
        identity: &crate::generics::SourceIdentity,
        sha256: &str,
    ) {
        for record in self
            .records
            .values_mut()
            .flat_map(|entries| entries.values_mut())
        {
            record.origin = identity
                .declarations()
                .iter()
                .find(|origin| origin.resolved_name() == record.key.name)
                .cloned();
        }
        self.source_identity = Some(identity.clone());
        self.source_sha256 = Some(sha256.to_owned());
    }

    pub(crate) fn from_parts(
        program: &ast::Program,
        context: &TypeContext,
        templates: &[crate::generics::TemplateProvenance],
        provenance: &[crate::generics::InstanceProvenance],
        limits: &super::Limits,
    ) -> Result<Self, Diagnostic> {
        let span = Span::default();
        if !context.matches_raw_table(&program.types) {
            return Err(invalid(
                span,
                "CPU worker records require the exact checked source data context",
            ));
        }
        if program.functions.len() > limits.max_functions
            || templates.len() > limits.max_functions
            || provenance.len() > limits.max_functions
            || program.controls.len() > limits.max_tokens.min(65_536)
        {
            return Err(invalid(
                span,
                "CPU worker record inventory exceeds source limits",
            ));
        }
        let mut records: BTreeMap<String, BTreeMap<Vec<Type>, WorkerRecord>> = BTreeMap::new();
        let mut symbols = BTreeSet::new();
        for function in &program.functions {
            if !symbols.insert(function.name.as_str()) {
                return Err(invalid(function.span, "duplicate emitted CPU declaration"));
            }
            if function.signature_origin != SignatureOrigin::Explicit
                || function.kind == ast::FunctionKind::ExternC
                || function.declared_effects.is_none()
            {
                continue;
            }
            let effects = function
                .declared_effects
                .ok_or_else(|| invalid(function.span, "missing worker effects"))?;
            records.entry(function.name.clone()).or_default().insert(
                vec![],
                WorkerRecord {
                    key: WorkerKey {
                        declaration: None,
                        name: function.name.clone(),
                        arguments: vec![],
                    },
                    symbol: function.name.clone(),
                    declaration_span: function.span,
                    origin: None,
                    template: None,
                    inputs: function.inputs.clone(),
                    outputs: function.outputs.clone(),
                    normalized_inputs: vec![],
                    normalized_outputs: vec![],
                    input_modes: function.input_modes.clone(),
                    result_loans: function.result_loans.clone(),
                    effects,
                    bounds: vec![],
                },
            );
        }
        let mut declaration_ids = BTreeSet::new();
        let mut declaration_names = BTreeSet::new();
        for template in templates {
            if !declaration_ids.insert(template.declaration())
                || !declaration_names.insert(template.name())
            {
                return Err(invalid(
                    template.span(),
                    "ambiguous original CPU worker template",
                ));
            }
        }
        let mut emitted = BTreeSet::new();
        for instance in provenance {
            let template = templates
                .iter()
                .find(|template| template.declaration() == instance.declaration())
                .ok_or_else(|| {
                    invalid(
                        instance.template_span(),
                        "missing original CPU worker template",
                    )
                })?;
            let function = program
                .functions
                .iter()
                .find(|function| function.name == instance.symbol())
                .ok_or_else(|| {
                    invalid(
                        instance.template_span(),
                        "missing emitted CPU worker instance",
                    )
                })?;
            if !emitted.insert(instance.symbol())
                || template.parameters().len() != instance.type_arguments().len()
                || function.signature_origin != SignatureOrigin::Specialized
                || function.kind != ast::FunctionKind::Word
                || function.inputs.len() != template.inputs().len()
                || function.outputs.len() != template.outputs().len()
                || function.input_modes != template.input_modes()
                || function.result_loans != template.result_loans()
                || function.declared_effects != Some(template.declared_effects())
            {
                return Err(invalid(
                    instance.template_span(),
                    "CPU worker instance provenance mismatch",
                ));
            }
            for ((_, bounds), argument) in
                template.parameters().iter().zip(instance.type_arguments())
            {
                let caps = context
                    .capabilities_of(*argument)
                    .map_err(|error| super::type_context_error(error, instance.template_span()))?;
                if !bounds.satisfied_by(caps) {
                    return Err(invalid(
                        instance.template_span(),
                        "CPU worker instance violates normalized bounds",
                    ));
                }
            }
            let record = WorkerRecord {
                key: WorkerKey {
                    declaration: Some(template.declaration()),
                    name: template.name().to_owned(),
                    arguments: instance.type_arguments().to_vec(),
                },
                symbol: instance.symbol().to_owned(),
                declaration_span: template.span(),
                origin: None,
                template: Some(template.clone()),
                inputs: function.inputs.clone(),
                outputs: function.outputs.clone(),
                normalized_inputs: vec![],
                normalized_outputs: vec![],
                input_modes: function.input_modes.clone(),
                result_loans: function.result_loans.clone(),
                effects: template.declared_effects(),
                bounds: template
                    .parameters()
                    .iter()
                    .map(|(_, bounds)| *bounds)
                    .collect(),
            };
            if records
                .entry(template.name().to_owned())
                .or_default()
                .insert(instance.type_arguments().to_vec(), record)
                .is_some()
            {
                return Err(invalid(
                    instance.template_span(),
                    "duplicate exact CPU worker instance",
                ));
            }
        }
        if program.functions.iter().any(|function| {
            function.signature_origin == SignatureOrigin::Specialized
                && !emitted.contains(function.name.as_str())
        }) {
            return Err(invalid(
                span,
                "CPU specialization has no exact instance provenance",
            ));
        }
        let mut instances = Self {
            source_identity: None,
            source_sha256: None,
            controls: program.controls.clone(),
            records,
            context: context.clone(),
            limits: limits.clone(),
        };
        let normalized = instances
            .records
            .values()
            .flat_map(|entries| entries.values())
            .map(|record| {
                let inputs = record
                    .inputs
                    .iter()
                    .map(|sort| instances.normalize_sort(*sort, record.declaration_span))
                    .collect::<Result<Vec<_>, _>>()?;
                let outputs = record
                    .outputs
                    .iter()
                    .map(|sort| instances.normalize_sort(*sort, record.declaration_span))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((
                    record.key.name.clone(),
                    record.key.arguments.clone(),
                    inputs,
                    outputs,
                ))
            })
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        for (name, arguments, inputs, outputs) in normalized {
            let record = instances
                .records
                .get_mut(&name)
                .and_then(|entries| entries.get_mut(arguments.as_slice()))
                .ok_or_else(|| invalid(span, "missing normalized CPU worker record"))?;
            record.normalized_inputs = inputs;
            record.normalized_outputs = outputs;
        }
        let mut walk = WorkerWalk {
            visiting: BTreeSet::new(),
            checked: BTreeSet::new(),
            remaining: limits.max_steps.min(1_000_000),
            limits,
            instances: Some(&instances),
        };
        for entry in &instances.controls {
            match entry {
                ControlType::Task(worker)
                | ControlType::TaskSpawn(worker)
                | ControlType::TaskOutcome(worker) => {
                    checked_worker_inner(program, context, worker, &mut walk, worker.span)?;
                }
                ControlType::Sender(ty)
                | ControlType::Receiver(ty)
                | ControlType::ChannelSend(ty)
                | ControlType::ChannelReceive(ty) => {
                    walk.remaining = walk
                        .remaining
                        .checked_sub(1)
                        .ok_or_else(|| invalid(span, "CPU interface work exhausted"))?;
                    transfer_data(context, *ty, span)?;
                }
                ControlType::TaskError => {}
            }
        }
        Ok(instances)
    }

    pub(crate) fn source_identity(&self) -> Option<&crate::generics::SourceIdentity> {
        self.source_identity.as_ref()
    }
    pub(crate) fn validate_tables(
        &self,
        types: &crate::type_context::RawTypeTable,
        controls: &[ControlType],
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !self.context.matches_raw_table(types) || controls != self.controls {
            return Err(invalid(
                span,
                "CPU worker instances belong to different source sort tables",
            ));
        }
        Ok(())
    }

    pub(crate) fn record(
        &self,
        worker: &ast::WorkerReference,
        span: Span,
    ) -> Result<&WorkerRecord, Diagnostic> {
        self.records
            .get(worker.callee.as_str())
            .and_then(|entries| entries.get(worker.type_arguments.as_slice()))
            .ok_or_else(|| invalid(span, "missing exact original CPU worker instance"))
    }
    pub(crate) fn record_key(
        &self,
        key: &WorkerKey,
        span: Span,
    ) -> Result<&WorkerRecord, Diagnostic> {
        self.records
            .get(key.name.as_str())
            .and_then(|entries| entries.get(key.arguments.as_slice()))
            .filter(|record| record.key() == key)
            .ok_or_else(|| invalid(span, "missing exact original CPU worker key"))
    }
    pub(crate) fn resolve_symbol(
        &self,
        worker: &ast::WorkerReference,
        span: Span,
    ) -> Result<&str, Diagnostic> {
        self.record(worker, span).map(WorkerRecord::symbol)
    }
    fn normalize_control(
        &self,
        control: &ControlType,
        span: Span,
    ) -> Result<NormalizedControl, Diagnostic> {
        Ok(match control {
            ControlType::Task(worker) => {
                NormalizedControl::Task(self.record(worker, span)?.key.clone())
            }
            ControlType::TaskSpawn(worker) => {
                NormalizedControl::TaskSpawn(self.record(worker, span)?.key.clone())
            }
            ControlType::TaskOutcome(worker) => {
                NormalizedControl::TaskOutcome(self.record(worker, span)?.key.clone())
            }
            ControlType::Sender(ty) => NormalizedControl::Sender(*ty),
            ControlType::Receiver(ty) => NormalizedControl::Receiver(*ty),
            ControlType::ChannelSend(ty) => NormalizedControl::ChannelSend(*ty),
            ControlType::ChannelReceive(ty) => NormalizedControl::ChannelReceive(*ty),
            ControlType::TaskError => NormalizedControl::TaskError,
        })
    }
    pub(crate) fn normalize_sort(
        &self,
        sort: InterfaceSort,
        span: Span,
    ) -> Result<NormalizedInterfaceSort, Diagnostic> {
        Ok(match sort {
            InterfaceSort::Data(ty) => {
                self.context
                    .type_id_of(ty)
                    .map_err(|error| super::type_context_error(error, span))?;
                NormalizedInterfaceSort::Data(ty)
            }
            InterfaceSort::Control(ControlRef(index)) => NormalizedInterfaceSort::Control(
                self.normalize_control(
                    self.controls
                        .get(index)
                        .ok_or_else(|| invalid(span, "invalid CPU control reference"))?,
                    span,
                )?,
            ),
        })
    }
    pub(crate) fn sorts_equal(
        &self,
        left: InterfaceSort,
        right: InterfaceSort,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        match (left, right) {
            (InterfaceSort::Data(left), InterfaceSort::Data(right)) => {
                self.context
                    .type_id_of(left)
                    .map_err(|error| super::type_context_error(error, span))?;
                self.context
                    .type_id_of(right)
                    .map_err(|error| super::type_context_error(error, span))?;
                Ok(left == right)
            }
            (
                InterfaceSort::Control(ControlRef(left)),
                InterfaceSort::Control(ControlRef(right)),
            ) => {
                let left = self
                    .controls
                    .get(left)
                    .ok_or_else(|| invalid(span, "invalid CPU control reference"))?;
                let right = self
                    .controls
                    .get(right)
                    .ok_or_else(|| invalid(span, "invalid CPU control reference"))?;
                self.controls_equal(left, right, span)
            }
            _ => Ok(false),
        }
    }
    pub(crate) fn control_sort(
        &self,
        expected: &ControlType,
        span: Span,
    ) -> Result<InterfaceSort, Diagnostic> {
        for (index, entry) in self.controls.iter().enumerate() {
            if self.controls_equal(entry, expected, span)? {
                return Ok(InterfaceSort::Control(ControlRef(index)));
            }
        }
        Err(invalid(span, "missing exact normalized CPU control sort"))
    }

    fn controls_equal(
        &self,
        left: &ControlType,
        right: &ControlType,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        Ok(match (left, right) {
            (ControlType::Task(left), ControlType::Task(right))
            | (ControlType::TaskSpawn(left), ControlType::TaskSpawn(right))
            | (ControlType::TaskOutcome(left), ControlType::TaskOutcome(right)) => {
                self.record(left, span)? == self.record(right, span)?
            }
            (ControlType::Sender(left), ControlType::Sender(right))
            | (ControlType::Receiver(left), ControlType::Receiver(right))
            | (ControlType::ChannelSend(left), ControlType::ChannelSend(right))
            | (ControlType::ChannelReceive(left), ControlType::ChannelReceive(right)) => {
                left == right
            }
            (ControlType::TaskError, ControlType::TaskError) => true,
            _ => false,
        })
    }
}

fn invalid(span: Span, message: &str) -> Diagnostic {
    Diagnostic::new("CPU001", message, span)
}

fn ground(expression: TypeExpr, context: &TypeContext, span: Span) -> Result<Type, Diagnostic> {
    let TypeExpr::Ground(ty) = expression else {
        return Err(invalid(
            span,
            "CPU operation requires concrete data elaboration",
        ));
    };
    context
        .type_id_of(ty)
        .map_err(|error| super::type_context_error(error, span))?;
    Ok(ty)
}

fn control(
    program: &ast::Program,
    sort: InterfaceSort,
    span: Span,
) -> Result<&ControlType, Diagnostic> {
    let InterfaceSort::Control(ControlRef(index)) = sort else {
        return Err(invalid(
            span,
            "CPU operation requires its exact control sort",
        ));
    };
    program
        .controls
        .get(index)
        .ok_or_else(|| invalid(span, "invalid CPU control reference"))
}

fn control_sort(
    program: &ast::Program,
    expected: &ControlType,
    span: Span,
) -> Result<InterfaceSort, Diagnostic> {
    if let ControlType::Task(worker)
    | ControlType::TaskSpawn(worker)
    | ControlType::TaskOutcome(worker) = expected
        && !worker.type_arguments.is_empty()
    {
        return Err(invalid(
            span,
            "generic CPU control requires exact instance provenance",
        ));
    }
    program
        .controls
        .iter()
        .position(|entry| {
            if std::mem::discriminant(entry) != std::mem::discriminant(expected) {
                return false;
            }
            match (entry, expected) {
                (
                    ControlType::Task(left)
                    | ControlType::TaskSpawn(left)
                    | ControlType::TaskOutcome(left),
                    ControlType::Task(right)
                    | ControlType::TaskSpawn(right)
                    | ControlType::TaskOutcome(right),
                ) => left.callee == right.callee && left.type_arguments == right.type_arguments,
                _ => entry == expected,
            }
        })
        .map(|index| InterfaceSort::Control(ControlRef(index)))
        .ok_or_else(|| invalid(span, "missing exact CPU control sort"))
}

fn control_sort_using(
    program: &ast::Program,
    instances: Option<&WorkerInstances>,
    expected: &ControlType,
    span: Span,
) -> Result<InterfaceSort, Diagnostic> {
    match instances {
        Some(instances) => instances.control_sort(expected, span),
        None => control_sort(program, expected, span),
    }
}

pub(crate) fn rows_equal(
    program: &ast::Program,
    instances: Option<&WorkerInstances>,
    left: &[InterfaceSort],
    right: &[InterfaceSort],
    span: Span,
) -> Result<bool, Diagnostic> {
    if left.len() != right.len() {
        return Ok(false);
    }
    for (&left, &right) in left.iter().zip(right) {
        let equal = if let Some(instances) = instances {
            instances.sorts_equal(left, right, span)?
        } else {
            match (left, right) {
                (InterfaceSort::Data(left), InterfaceSort::Data(right)) => left == right,
                (InterfaceSort::Control(_), InterfaceSort::Control(_)) => {
                    control_sort(program, control(program, left, span)?, span)?
                        == control_sort(program, control(program, right, span)?, span)?
                }
                _ => false,
            }
        };
        if !equal {
            return Ok(false);
        }
    }
    Ok(true)
}

fn pop(stack: &mut Vec<InterfaceSort>, span: Span) -> Result<InterfaceSort, Diagnostic> {
    stack
        .pop()
        .ok_or_else(|| invalid(span, "CPU operand stack underflow"))
}

fn expect(
    stack: &mut Vec<InterfaceSort>,
    expected: InterfaceSort,
    span: Span,
) -> Result<(), Diagnostic> {
    if pop(stack, span)? != expected {
        return Err(invalid(span, "CPU operand sort mismatch"));
    }
    Ok(())
}

fn transfer_data(context: &TypeContext, ty: Type, span: Span) -> Result<(), Diagnostic> {
    let caps = context
        .capabilities_of(ty)
        .map_err(|error| super::type_context_error(error, span))?;
    if !caps.transfer {
        return Err(invalid(span, "CPU transfer requires Transfer data"));
    }
    Ok(())
}

struct WorkerWalk<'a> {
    visiting: BTreeSet<(String, Vec<Type>)>,
    checked: BTreeSet<(String, Vec<Type>)>,
    remaining: usize,
    instances: Option<&'a WorkerInstances>,
    limits: &'a super::Limits,
}

fn transfer_sort(
    program: &ast::Program,
    context: &TypeContext,
    sort: InterfaceSort,
    visiting: &mut WorkerWalk<'_>,
    span: Span,
) -> Result<(), Diagnostic> {
    match sort {
        InterfaceSort::Data(ty) => transfer_data(context, ty, span),
        InterfaceSort::Control(_) => match control(program, sort, span)? {
            ControlType::Task(worker)
            | ControlType::TaskSpawn(worker)
            | ControlType::TaskOutcome(worker) => {
                checked_worker_inner(program, context, worker, visiting, span).map(|_| ())
            }
            ControlType::Sender(ty)
            | ControlType::Receiver(ty)
            | ControlType::ChannelSend(ty)
            | ControlType::ChannelReceive(ty) => transfer_data(context, *ty, span),
            ControlType::TaskError => Ok(()),
        },
    }
}

fn checked_worker_inner<'a>(
    program: &'a ast::Program,
    context: &TypeContext,
    worker: &ast::WorkerReference,
    visiting: &mut WorkerWalk<'_>,
    span: Span,
) -> Result<&'a ast::Function, Diagnostic> {
    let symbol = if let Some(instances) = visiting.instances {
        instances.resolve_symbol(worker, span)?
    } else {
        if !worker.type_arguments.is_empty() {
            return Err(invalid(
                span,
                "generic CPU worker requires exact instance provenance",
            ));
        }
        worker.callee.as_str()
    };
    let function = program
        .functions
        .iter()
        .find(|function| function.name == symbol)
        .ok_or_else(|| invalid(span, "unknown concrete CPU worker"))?;
    if visiting.instances.is_none() && function.signature_origin == SignatureOrigin::Specialized {
        return Err(invalid(
            span,
            "specialized CPU worker requires original instance provenance",
        ));
    }
    if let Some(instances) = visiting.instances {
        let record = instances.record(worker, span)?;
        if function.inputs != record.inputs
            || function.outputs != record.outputs
            || function.input_modes != record.input_modes
            || function.result_loans != record.result_loans
            || function.declared_effects != Some(record.effects)
        {
            return Err(invalid(
                span,
                "CPU worker no longer matches its exact instance record",
            ));
        }
    }
    visiting.remaining = visiting
        .remaining
        .checked_sub(
            1 + worker.type_arguments.len() + function.inputs.len() + function.outputs.len(),
        )
        .ok_or_else(|| invalid(span, "CPU worker interface work exhausted"))?;
    if function.kind == ast::FunctionKind::ExternC
        || function.signature_origin == SignatureOrigin::Inferred
        || function.declared_effects.is_none()
        || function.inputs.len() != function.input_modes.len()
        || function.outputs.len() != function.result_loans.len()
        || (function.signature_origin != SignatureOrigin::Specialized
            && !worker.type_arguments.is_empty())
    {
        return Err(invalid(
            span,
            "CPU worker requires a complete explicit interface and declared effects",
        ));
    }
    if function.kind == ast::FunctionKind::Fn
        && (function.params.len() != function.inputs.len()
            || !function
                .params
                .iter()
                .zip(function.inputs.iter().zip(&function.input_modes))
                .all(|(parameter, (sort, mode))| parameter.ty == *sort && parameter.mode == *mode))
    {
        return Err(invalid(span, "CPU worker parameter interface mismatch"));
    }
    for ty in &worker.type_arguments {
        context
            .type_id_of(*ty)
            .map_err(|error| super::type_context_error(error, span))?;
    }
    let key = (worker.callee.clone(), worker.type_arguments.clone());
    if visiting.checked.contains(&key) {
        return Ok(function);
    }
    super::validate_result_loans(
        function,
        visiting.limits,
        context,
        super::LanguageProfile::CpuConcurrencyExperiment0,
    )?;
    if visiting.visiting.len() >= visiting.limits.max_depth.min(128) {
        return Err(invalid(span, "CPU worker interface depth exhausted"));
    }
    if !visiting.visiting.insert(key.clone()) {
        return Err(invalid(span, "cyclic CPU worker control interface"));
    }
    for (sort, mode) in function.inputs.iter().zip(&function.input_modes) {
        match (sort, mode) {
            (InterfaceSort::Data(ty), ParameterMode::In) => {
                let caps = context
                    .capabilities_of(*ty)
                    .map_err(|error| super::type_context_error(error, span))?;
                if !caps.share {
                    return Err(invalid(span, "immutable CPU capture requires Share data"));
                }
            }
            (InterfaceSort::Control(_), ParameterMode::In | ParameterMode::InOut) => {
                return Err(invalid(span, "CPU launches cannot borrow controls"));
            }
            (_, ParameterMode::Copy) => {
                let ty = super::data_sort(*sort, span)?;
                let caps = context
                    .capabilities_of(ty)
                    .map_err(|error| super::type_context_error(error, span))?;
                if !caps.copy || !caps.transfer {
                    return Err(invalid(
                        span,
                        "CPU value capture requires Copy and Transfer data",
                    ));
                }
            }
            _ => transfer_sort(program, context, *sort, visiting, span)?,
        }
    }
    for (sort, loan) in function.outputs.iter().zip(&function.result_loans) {
        if matches!(sort, InterfaceSort::Control(_))
            && !matches!(control(program, *sort, span)?, ControlType::TaskError)
        {
            return Err(invalid(
                span,
                "CPU worker results cannot carry destination-scope controls",
            ));
        }
        if let Some(loan) = loan {
            let ty = super::data_sort(*sort, span)?;
            let caps = context
                .capabilities_of(ty)
                .map_err(|error| super::type_context_error(error, span))?;
            let Some(input_mode) = function.input_modes.get(loan.input) else {
                return Err(invalid(
                    span,
                    "CPU result loan has an invalid input ordinal",
                ));
            };
            if caps.copy
                || !matches!(loan.mode, ParameterMode::In | ParameterMode::InOut)
                || !matches!(input_mode, ParameterMode::In | ParameterMode::InOut)
                || (loan.mode == ParameterMode::InOut && *input_mode != ParameterMode::InOut)
            {
                return Err(invalid(span, "invalid CPU borrowed-result interface"));
            }
        } else {
            transfer_sort(program, context, *sort, visiting, span)?;
        }
    }
    visiting.visiting.remove(&key);
    visiting.checked.insert(key);
    Ok(function)
}

#[cfg(test)]
pub(crate) fn checked_worker<'a>(
    program: &'a ast::Program,
    context: &TypeContext,
    worker: &ast::WorkerReference,
    span: Span,
) -> Result<&'a ast::Function, Diagnostic> {
    checked_worker_using(program, context, None, worker, span)
}

pub(crate) fn checked_worker_with_instances<'a>(
    program: &'a ast::Program,
    context: &TypeContext,
    instances: &WorkerInstances,
    worker: &ast::WorkerReference,
    span: Span,
) -> Result<&'a ast::Function, Diagnostic> {
    instances.validate_tables(&program.types, &program.controls, span)?;
    checked_worker_using(program, context, Some(instances), worker, span)
}

fn checked_worker_using<'a>(
    program: &'a ast::Program,
    context: &TypeContext,
    instances: Option<&WorkerInstances>,
    worker: &ast::WorkerReference,
    span: Span,
) -> Result<&'a ast::Function, Diagnostic> {
    let fallback_limits = super::Limits::default();
    let limits = instances.map_or(&fallback_limits, |instances| &instances.limits);
    let mut walk = WorkerWalk {
        visiting: BTreeSet::new(),
        checked: BTreeSet::new(),
        remaining: limits.max_steps.min(1_000_000),
        limits,
        instances,
    };
    checked_worker_inner(program, context, worker, &mut walk, span)
}

/// Compute exact arm arguments; caller checks every arm and joins live rows.
pub(crate) fn cpu_match_rows_with_instances(
    program: &ast::Program,
    context: &TypeContext,
    instances: &WorkerInstances,
    kind: CpuMatchKind,
    input: InterfaceSort,
    span: Span,
) -> Result<Vec<Vec<InterfaceSort>>, Diagnostic> {
    instances.validate_tables(&program.types, &program.controls, span)?;
    cpu_match_rows_using(program, context, Some(instances), kind, input, span)
}

pub(crate) fn cpu_match_rows_using(
    program: &ast::Program,
    context: &TypeContext,
    instances: Option<&WorkerInstances>,
    kind: CpuMatchKind,
    input: InterfaceSort,
    span: Span,
) -> Result<Vec<Vec<InterfaceSort>>, Diagnostic> {
    Ok(match (kind, control(program, input, span)?) {
        (CpuMatchKind::TaskSpawn, ControlType::TaskSpawn(worker)) => {
            let function = checked_worker_using(program, context, instances, worker, span)?;
            let recovered: Vec<_> = function
                .inputs
                .iter()
                .zip(&function.input_modes)
                .filter_map(|(sort, mode)| {
                    matches!(mode, ParameterMode::Copy | ParameterMode::Take).then_some(*sort)
                })
                .collect();
            vec![
                vec![control_sort_using(
                    program,
                    instances,
                    &ControlType::Task(worker.clone()),
                    span,
                )?],
                recovered.clone(),
                recovered.clone(),
                recovered.clone(),
                recovered.clone(),
                recovered,
            ]
        }
        (CpuMatchKind::TaskOutcome, ControlType::TaskOutcome(worker)) => {
            let function = checked_worker_using(program, context, instances, worker, span)?;
            vec![
                function.outputs.clone(),
                vec![],
                vec![control_sort_using(
                    program,
                    instances,
                    &ControlType::TaskError,
                    span,
                )?],
            ]
        }
        (CpuMatchKind::ChannelSend, ControlType::ChannelSend(ty)) => {
            transfer_data(context, *ty, span)?;
            let data = vec![InterfaceSort::Data(*ty)];
            vec![vec![], data.clone(), data.clone(), data.clone(), data]
        }
        (CpuMatchKind::ChannelReceive, ControlType::ChannelReceive(ty)) => {
            transfer_data(context, *ty, span)?;
            vec![
                vec![InterfaceSort::Data(*ty)],
                vec![],
                vec![],
                vec![],
                vec![],
            ]
        }
        _ => return Err(invalid(span, "CPU match requires its exact outcome family")),
    })
}

#[allow(clippy::too_many_arguments)]
fn atomic_stack(
    program: &ast::Program,
    context: &TypeContext,
    operation: CpuAtomicOperation,
    scalar: TypeExpr,
    scope: Scope,
    order: Option<Order>,
    failure_order: Option<Order>,
    stack: &mut Vec<InterfaceSort>,
    span: Span,
) -> Result<(), Diagnostic> {
    use CpuAtomicOperation::*;
    let scalar = ground(scalar, context, span)?;
    if !matches!(scalar, Type::I32 | Type::I64 | Type::Bool)
        || (scalar == Type::Bool
            && !matches!(
                operation,
                New | Load
                    | Store
                    | Exchange
                    | CompareExchange
                    | CompareExchangeWeak
                    | FetchAnd
                    | FetchOr
                    | FetchXor
                    | FetchNot
            ))
        || (scalar != Type::Bool && operation == FetchNot)
    {
        return Err(invalid(span, "unsupported CPU atomic scalar and operation"));
    }
    match operation {
        New if order.is_some() || failure_order.is_some() => {
            return Err(invalid(span, "atomic creation has no memory order"));
        }
        New => {}
        Load if !order.is_some_and(Order::permits_load) || failure_order.is_some() => {
            return Err(invalid(span, "invalid atomic load order"));
        }
        Store if !order.is_some_and(Order::permits_store) || failure_order.is_some() => {
            return Err(invalid(span, "invalid atomic store order"));
        }
        CompareExchange | CompareExchangeWeak => {
            if !order
                .zip(failure_order)
                .is_some_and(|(success, failure)| success.permits_failure(failure))
            {
                return Err(invalid(span, "invalid atomic compare/exchange orders"));
            }
        }
        _ if order.is_none() || failure_order.is_some() => {
            return Err(invalid(span, "atomic operation requires one memory order"));
        }
        _ => {}
    }
    let arguments = match operation {
        Load | FetchNeg | FetchNot => 0,
        CompareExchange | CompareExchangeWeak => 2,
        _ => 1,
    };
    for _ in 0..arguments {
        expect(stack, InterfaceSort::Data(scalar), span)?;
    }
    if operation == New {
        let index = program
            .types
            .types
            .iter()
            .enumerate()
            .find_map(|(index, _)| {
                (context.cpu_atomic(Type::Defined(index)) == Some((scope, scalar))).then_some(index)
            })
            .ok_or_else(|| invalid(span, "missing exact nominal CPU atomic descriptor"))?;
        stack.push(InterfaceSort::Data(Type::Defined(index)));
    } else {
        let cell = super::data_sort(pop(stack, span)?, span)?;
        if context.cpu_atomic(cell) != Some((scope, scalar)) {
            return Err(invalid(span, "CPU atomic cell family or scalar mismatch"));
        }
        if operation != Store {
            stack.push(InterfaceSort::Data(scalar));
        }
        if matches!(operation, CompareExchange | CompareExchangeWeak) {
            stack.push(InterfaceSort::Data(Type::Bool));
        }
    }
    Ok(())
}

/// Transfer one nonrecursive CPU operation. Lexical/loan/resource checks remain separate.
pub(crate) fn cpu_operation_stack_with_instances(
    program: &ast::Program,
    context: &TypeContext,
    instances: &WorkerInstances,
    operation: &CpuOperation,
    stack: &mut Vec<InterfaceSort>,
    span: Span,
) -> Result<bool, Diagnostic> {
    instances.validate_tables(&program.types, &program.controls, span)?;
    cpu_operation_stack_using(program, context, Some(instances), operation, stack, span)
}

pub(crate) fn cpu_operation_stack_using(
    program: &ast::Program,
    context: &TypeContext,
    instances: Option<&WorkerInstances>,
    operation: &CpuOperation,
    stack: &mut Vec<InterfaceSort>,
    span: Span,
) -> Result<bool, Diagnostic> {
    use CpuOperation::*;
    match operation {
        Scope { .. } => expect(stack, InterfaceSort::Data(Type::I64), span)?,
        Spawn { worker, .. } => {
            let worker = ast::WorkerReference {
                callee: worker.callee.clone(),
                type_arguments: worker
                    .type_arguments
                    .iter()
                    .map(|ty| ground(*ty, context, span))
                    .collect::<Result<_, _>>()?,
                span: worker.span,
            };
            let function = checked_worker_using(program, context, instances, &worker, span)?;
            let start = stack
                .len()
                .checked_sub(function.inputs.len())
                .ok_or_else(|| invalid(span, "CPU worker capture stack underflow"))?;
            if !rows_equal(program, instances, &stack[start..], &function.inputs, span)? {
                return Err(invalid(span, "CPU worker capture sorts mismatch"));
            }
            let output =
                control_sort_using(program, instances, &ControlType::TaskSpawn(worker), span)?;
            stack.truncate(start);
            stack.push(output);
        }
        Join => {
            let input = pop(stack, span)?;
            let ControlType::Task(worker) = control(program, input, span)? else {
                return Err(invalid(span, "task.join requires Task"));
            };
            checked_worker_using(program, context, instances, worker, span)?;
            stack.push(control_sort_using(
                program,
                instances,
                &ControlType::TaskOutcome(worker.clone()),
                span,
            )?);
        }
        ChannelNew { payload, .. } => {
            let ty = ground(*payload, context, span)?;
            transfer_data(context, ty, span)?;
            expect(stack, InterfaceSort::Data(Type::I64), span)?;
            stack.push(control_sort(program, &ControlType::Sender(ty), span)?);
            stack.push(control_sort(program, &ControlType::Receiver(ty), span)?);
        }
        Channel { operation, payload } => {
            use CpuChannelOperation::*;
            let ty = ground(*payload, context, span)?;
            transfer_data(context, ty, span)?;
            if matches!(operation, Send | TrySend) {
                expect(stack, InterfaceSort::Data(ty), span)?;
            }
            let input = pop(stack, span)?;
            let expected = if matches!(operation, Send | TrySend | SenderFork | SenderClose) {
                ControlType::Sender(ty)
            } else {
                ControlType::Receiver(ty)
            };
            if control(program, input, span)? != &expected {
                return Err(invalid(
                    span,
                    "channel operation endpoint family or payload mismatch",
                ));
            }
            let output = match operation {
                Send | TrySend => Some(ControlType::ChannelSend(ty)),
                Receive | TryReceive => Some(ControlType::ChannelReceive(ty)),
                SenderFork => Some(ControlType::Sender(ty)),
                SenderClose | ReceiverClose => None,
            };
            if let Some(output) = output {
                stack.push(control_sort(program, &output, span)?);
            }
        }
        Cancelled => stack.push(InterfaceSort::Data(Type::Bool)),
        Cancel { .. } | CancelCurrent | WaitCancelled => {}
        ErrorPropagate => {
            let input = pop(stack, span)?;
            if control(program, input, span)? != &ControlType::TaskError {
                return Err(invalid(span, "task.error.propagate requires TaskError"));
            }
            return Ok(false);
        }
        Atomic {
            operation,
            scalar,
            scope,
            order,
            failure_order,
        } => {
            atomic_stack(
                program,
                context,
                *operation,
                *scalar,
                *scope,
                *order,
                *failure_order,
                stack,
                span,
            )?;
        }
        Match { .. } => return Err(invalid(span, "CPU match requires arm traversal")),
    }
    Ok(true)
}
