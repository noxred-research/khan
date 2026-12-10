//! Explicit source specialization; executable programs retain only ground types.
use crate::{
    ast::{CapabilitySet, Type, TypeConstraint},
    check::LanguageProfile,
    source::{Diagnostic, Span},
};

#[path = "cpu_expansion.rs"]
mod cpu_expansion;
pub(crate) use cpu_expansion::{
    CpuAstChild, CpuBodyOrigin, CpuBoundExpansion, CpuExpandedProgram, CpuExpansion,
    CpuGeneratedNodeRole, CpuNodeOrigin, CpuOriginalNodePath, cpu_for_each_child,
};
use cpu_expansion::{CpuBuiltKind, cpu_seal_expanded_program};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericLimits {
    pub max_parameters: usize,
    pub max_instances_per_declaration: usize,
    pub max_instances: usize,
    pub max_depth: usize,
    pub max_specialized_nodes: usize,
    pub max_work: usize,
    pub max_metadata_bytes: usize,
}
impl Default for GenericLimits {
    fn default() -> Self {
        Self {
            max_parameters: 8,
            max_instances_per_declaration: 128,
            max_instances: 1024,
            max_depth: 32,
            max_specialized_nodes: 100_000,
            max_work: 1_000_000,
            max_metadata_bytes: 1_048_576,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateProvenance {
    declaration: u32,
    name: String,
    span: Span,
    parameters: Vec<(String, CapabilitySet)>,
    inputs: Vec<crate::ast::InterfaceExpr>,
    outputs: Vec<crate::ast::InterfaceExpr>,
    declared_effects: crate::effects::EffectSet,
    input_modes: Vec<crate::ast::ParameterMode>,
    result_loans: Vec<Option<crate::ast::ResultLoan>>,
}
impl TemplateProvenance {
    pub fn declaration(&self) -> u32 {
        self.declaration
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn parameters(&self) -> &[(String, CapabilitySet)] {
        &self.parameters
    }
    pub fn inputs(&self) -> &[crate::ast::InterfaceExpr] {
        &self.inputs
    }
    pub fn outputs(&self) -> &[crate::ast::InterfaceExpr] {
        &self.outputs
    }
    pub fn declared_effects(&self) -> crate::effects::EffectSet {
        self.declared_effects
    }
    pub fn input_modes(&self) -> &[crate::ast::ParameterMode] {
        &self.input_modes
    }
    pub fn result_loans(&self) -> &[Option<crate::ast::ResultLoan>] {
        &self.result_loans
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerOrigin {
    Function(u32),
    Instance(usize),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstantiationSite {
    span: Span,
    caller: CallerOrigin,
}
impl InstantiationSite {
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn caller(&self) -> CallerOrigin {
        self.caller
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceProvenance {
    declaration: u32,
    type_arguments: Vec<Type>,
    symbol: String,
    template_span: Span,
    call_sites: Vec<InstantiationSite>,
}
impl InstanceProvenance {
    pub fn declaration(&self) -> u32 {
        self.declaration
    }
    pub fn type_arguments(&self) -> &[Type] {
        &self.type_arguments
    }
    pub fn symbol(&self) -> &str {
        &self.symbol
    }
    pub fn template_span(&self) -> Span {
        self.template_span
    }
    pub fn call_sites(&self) -> &[InstantiationSite] {
        &self.call_sites
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenericUsage {
    pub work: usize,
    pub specialized_nodes: usize,
    pub metadata_bytes: usize,
    pub instances: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericProvenance {
    source_sha256: String,
    profile: LanguageProfile,
    templates: Vec<TemplateProvenance>,
    instances: Vec<InstanceProvenance>,
    usage: GenericUsage,
    source_identity: SourceIdentity,
    constructors: Option<crate::constructors::Catalogue>,
    source_controls: Vec<ast::ControlType>,
    control_expressions: Vec<ast::ControlExpr>,
}
impl GenericProvenance {
    pub(crate) fn source_controls(&self) -> &[ast::ControlType] {
        &self.source_controls
    }
    pub(crate) fn control_expressions(&self) -> &[ast::ControlExpr] {
        &self.control_expressions
    }
    pub(crate) fn constructors(&self) -> Option<&crate::constructors::Catalogue> {
        self.constructors.as_ref()
    }
    pub fn source_identity(&self) -> &SourceIdentity {
        &self.source_identity
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    pub fn profile(&self) -> LanguageProfile {
        self.profile
    }
    pub fn templates(&self) -> &[TemplateProvenance] {
        &self.templates
    }
    pub fn instances(&self) -> &[InstanceProvenance] {
        &self.instances
    }
    pub fn usage(&self) -> &GenericUsage {
        &self.usage
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceIdentityKind {
    Standalone,
    ModuleGraph,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceUnitIdentity {
    id: String,
    name: String,
    source_sha256: String,
    virtual_span: Span,
    routes: Vec<(String, String)>,
}
impl SourceUnitIdentity {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    pub fn virtual_span(&self) -> Span {
        self.virtual_span
    }
    pub fn routes(&self) -> &[(String, String)] {
        &self.routes
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclarationOrigin {
    pub(crate) resolved_name: String,
    pub(crate) source_id: String,
    pub(crate) original_name: String,
    pub(crate) local_ordinal: usize,
    pub(crate) local_span: Span,
    pub(crate) virtual_span: Span,
}
impl DeclarationOrigin {
    pub fn resolved_name(&self) -> &str {
        &self.resolved_name
    }
    pub fn source_id(&self) -> &str {
        &self.source_id
    }
    pub fn original_name(&self) -> &str {
        &self.original_name
    }
    pub fn local_ordinal(&self) -> usize {
        self.local_ordinal
    }
    pub fn local_span(&self) -> Span {
        self.local_span
    }
    pub fn virtual_span(&self) -> Span {
        self.virtual_span
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceIdentity {
    kind: SourceIdentityKind,
    semantic_sha256: String,
    root_id: Option<String>,
    units: Vec<SourceUnitIdentity>,
    declarations: Vec<DeclarationOrigin>,
}
impl SourceIdentity {
    pub fn kind(&self) -> SourceIdentityKind {
        self.kind
    }
    pub fn semantic_sha256(&self) -> &str {
        &self.semantic_sha256
    }
    pub fn root_id(&self) -> Option<&str> {
        self.root_id.as_deref()
    }
    pub fn units(&self) -> &[SourceUnitIdentity] {
        &self.units
    }
    pub fn declarations(&self) -> &[DeclarationOrigin] {
        &self.declarations
    }
    pub fn locate(&self, span: Span) -> Option<SourceCoordinate<'_>> {
        if span.start > span.end {
            return None;
        }
        self.units
            .iter()
            .find(|unit| span.start >= unit.virtual_span.start && span.end <= unit.virtual_span.end)
            .map(|unit| SourceCoordinate {
                source_id: &unit.id,
                local_span: Span::new(
                    span.start - unit.virtual_span.start,
                    span.end - unit.virtual_span.start,
                ),
                virtual_span: span,
            })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceCoordinate<'a> {
    source_id: &'a str,
    local_span: Span,
    virtual_span: Span,
}
impl SourceCoordinate<'_> {
    pub fn source_id(&self) -> &str {
        self.source_id
    }
    pub fn local_span(&self) -> Span {
        self.local_span
    }
    pub fn virtual_span(&self) -> Span {
        self.virtual_span
    }
}
#[derive(Clone, Copy)]
pub(crate) struct ModuleSourceContext<'a> {
    pub(crate) root_id: &'a str,
    pub(crate) profile: LanguageProfile,
    pub(crate) sources: &'a [crate::modules::ModuleSource],
    pub(crate) origins: &'a [crate::modules::SourceOrigin],
    pub(crate) declarations: &'a [DeclarationOrigin],
    pub(crate) type_origins: &'a [crate::modules::ModuleTypeOrigin],
    pub(crate) constructor_origins: &'a [crate::modules::ModuleConstructorOrigin],
}
#[derive(Clone, Copy)]
enum SourceInput<'a> {
    Standalone(&'a str),
    Modules(ModuleSourceContext<'a>),
}

/// One original AST allocation. Only CPU provenance needs shared retention.
pub(crate) enum SourceProgramOwner {
    Local(Box<ast::SourceProgram>),
    Cpu(std::sync::Arc<ast::SourceProgram>),
}

impl SourceProgramOwner {
    pub(crate) fn new(source: ast::SourceProgram) -> Self {
        if source.profile.is_cpu() {
            Self::Cpu(std::sync::Arc::new(source))
        } else {
            Self::Local(Box::new(source))
        }
    }

    pub(crate) fn program(&self) -> &ast::SourceProgram {
        match self {
            Self::Local(source) => source.as_ref(),
            Self::Cpu(source) => source,
        }
    }

    fn cpu_source(&self) -> Option<&std::sync::Arc<ast::SourceProgram>> {
        match self {
            Self::Cpu(source) => Some(source),
            Self::Local(_) => None,
        }
    }
}

use crate::ast::{
    self, Block, Declaration, Function, FunctionKind, GenericWord, Node, NodeKind, Program,
    SignatureOrigin, TypeExpr,
};
use crate::{CheckedProgram, Limits};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    declaration: u32,
    arguments: Vec<Type>,
}
struct Budget {
    limits: GenericLimits,
    usage: GenericUsage,
}
impl Budget {
    fn new(requested: &GenericLimits) -> Result<Self, Diagnostic> {
        if [
            requested.max_parameters,
            requested.max_instances_per_declaration,
            requested.max_instances,
            requested.max_depth,
            requested.max_specialized_nodes,
            requested.max_work,
            requested.max_metadata_bytes,
        ]
        .contains(&0)
        {
            return Err(fail(
                "G900",
                "generic limits must be positive",
                Span::default(),
            ));
        }
        let mut limits = requested.clone();
        limits.max_parameters = limits.max_parameters.min(8);
        limits.max_instances_per_declaration = limits.max_instances_per_declaration.min(1280);
        limits.max_instances = limits.max_instances.min(10240);
        limits.max_depth = limits.max_depth.min(128);
        limits.max_specialized_nodes = limits.max_specialized_nodes.min(1_000_000);
        limits.max_work = limits.max_work.min(10_000_000);
        limits.max_metadata_bytes = limits.max_metadata_bytes.min(16_777_216);
        Ok(Self {
            limits,
            usage: GenericUsage::default(),
        })
    }
    fn work(&mut self, n: usize, span: Span) -> Result<(), Diagnostic> {
        self.usage.work = self
            .usage
            .work
            .checked_add(n)
            .filter(|n| *n <= self.limits.max_work)
            .ok_or_else(|| fail("G900", "generic work budget exhausted", span))?;
        Ok(())
    }
    fn bytes(&mut self, n: usize, span: Span) -> Result<(), Diagnostic> {
        self.work(1, span)?;
        self.usage.metadata_bytes = self
            .usage
            .metadata_bytes
            .checked_add(n)
            .filter(|n| *n <= self.limits.max_metadata_bytes)
            .ok_or_else(|| fail("G900", "generic metadata byte budget exhausted", span))?;
        Ok(())
    }
    fn loans(
        &mut self,
        modes: &[crate::ast::ParameterMode],
        loans: &[Option<crate::ast::ResultLoan>],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let bytes = modes
            .len()
            .checked_mul(std::mem::size_of::<crate::ast::ParameterMode>())
            .and_then(|bytes| {
                loans
                    .len()
                    .checked_mul(std::mem::size_of::<Option<crate::ast::ResultLoan>>())
                    .and_then(|loans| bytes.checked_add(loans))
            })
            .ok_or_else(|| fail("G900", "generic loan metadata byte cost overflow", span))?;
        self.bytes(bytes, span)?;
        for loan in loans.iter().flatten() {
            self.work(loan.path.len().saturating_add(1), span)?;
            self.bytes(
                loan.path
                    .len()
                    .checked_mul(std::mem::size_of::<crate::ast::LoanPathStep>())
                    .ok_or_else(|| fail("G900", "generic loan path byte cost overflow", span))?,
                span,
            )?;
        }
        Ok(())
    }

    fn node(&mut self, specialized: bool, span: Span) -> Result<(), Diagnostic> {
        self.work(1, span)?;
        if specialized {
            self.usage.specialized_nodes = self
                .usage
                .specialized_nodes
                .checked_add(1)
                .filter(|n| *n <= self.limits.max_specialized_nodes)
                .ok_or_else(|| fail("G900", "specialized AST node budget exhausted", span))?;
        }
        Ok(())
    }
    fn interface(
        &mut self,
        inputs: usize,
        outputs: usize,
        specialized: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let count = inputs
            .checked_add(outputs)
            .ok_or_else(|| fail("G900", "generic interface length overflow", span))?;
        self.work(count + 1, span)?;
        self.bytes(
            count
                .checked_mul(std::mem::size_of::<Type>())
                .and_then(|n| n.checked_add(64))
                .ok_or_else(|| fail("G900", "generic interface byte cost overflow", span))?,
            span,
        )?;
        if specialized {
            self.usage.specialized_nodes = self
                .usage
                .specialized_nodes
                .checked_add(count + 1)
                .filter(|n| *n <= self.limits.max_specialized_nodes)
                .ok_or_else(|| fail("G900", "specialized interface node budget exhausted", span))?;
        }
        Ok(())
    }
}
fn fail(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}
fn validate_worker_interface_dependencies(
    source: &ast::SourceProgram,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    use ast::{ControlExpr, ControlType, InterfaceExpr, InterfaceSort};
    if !source.profile.is_cpu() {
        if !source.controls.is_empty() || !source.control_expressions.is_empty() {
            return Err(fail(
                "CPU001",
                "control tables require the CPU profile",
                Span::default(),
            ));
        }
        let mut pending = Vec::new();
        for declaration in &source.declarations {
            pending.push(match declaration {
                Declaration::Function(function) => &function.body,
                Declaration::GenericWord(word) => &word.body,
            });
        }
        while let Some(body) = pending.pop() {
            for node in body {
                budget.work(1, node.span)?;
                match &node.kind {
                    NodeKind::Cpu(_) => {
                        return Err(fail(
                            "CPU001",
                            "CPU operations require the CPU profile",
                            node.span,
                        ));
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    }
                    | NodeKind::SharedMatch {
                        success_body: then_body,
                        failure_body: else_body,
                        ..
                    } => {
                        pending.extend([then_body, else_body]);
                    }
                    NodeKind::While { condition, body } => pending.extend([condition, body]),
                    NodeKind::VariantMatch { arms, .. }
                    | NodeKind::VariantMatchExpr { arms, .. } => {
                        pending.extend(arms.iter().map(|(_, body)| body));
                    }
                    NodeKind::OctetWith { body, .. }
                    | NodeKind::FieldWith { body, .. }
                    | NodeKind::FieldWithExpr { body, .. } => pending.push(body),
                    _ => {}
                }
            }
        }
        return Ok(());
    }
    budget.bytes(
        source.declarations.len().saturating_mul(64),
        Span::default(),
    )?;
    let mut names = BTreeMap::new();
    for (index, declaration) in source.declarations.iter().enumerate() {
        let name = match declaration {
            Declaration::Function(function) => &function.name,
            Declaration::GenericWord(word) => &word.name,
        };
        names.insert(name.as_str(), index);
    }
    let target = |name: &str, arguments: usize, span| -> Result<usize, Diagnostic> {
        let index = *names
            .get(name)
            .ok_or_else(|| fail("CPU001", "unknown worker declaration", span))?;
        match &source.declarations[index] {
            Declaration::Function(function)
                if function.kind != FunctionKind::ExternC
                    && function.signature_origin == SignatureOrigin::Explicit
                    && function.declared_effects.is_some()
                    && arguments == 0 => {}
            Declaration::GenericWord(word) if arguments == word.binders.len() => {}
            _ => {
                return Err(fail(
                    "CPU001",
                    "worker requires an explicit complete interface, effects and exact type arguments",
                    span,
                ));
            }
        }
        Ok(index)
    };
    let mut pending = Vec::new();
    for declaration in &source.declarations {
        pending.push(match declaration {
            Declaration::Function(function) => &function.body,
            Declaration::GenericWord(word) => &word.body,
        });
    }
    while let Some(body) = pending.pop() {
        for node in body {
            budget.work(1, node.span)?;
            match &node.kind {
                NodeKind::Cpu(ast::CpuOperation::Spawn { worker, .. }) => {
                    target(&worker.callee, worker.type_arguments.len(), worker.span)?;
                }
                NodeKind::Cpu(ast::CpuOperation::Scope { body, .. })
                | NodeKind::OctetWith { body, .. }
                | NodeKind::FieldWith { body, .. }
                | NodeKind::FieldWithExpr { body, .. } => pending.push(body),
                NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => pending.extend(arms),
                NodeKind::If {
                    then_body,
                    else_body,
                }
                | NodeKind::SharedMatch {
                    success_body: then_body,
                    failure_body: else_body,
                    ..
                } => {
                    pending.extend([then_body, else_body]);
                }
                NodeKind::While { condition, body } => pending.extend([condition, body]),
                NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
                    pending.extend(arms.iter().map(|(_, body)| body));
                }
                _ => {}
            }
        }
    }
    let concrete = |reference: ast::ControlRef| -> Result<Option<usize>, Diagnostic> {
        match source
            .controls
            .get(reference.0)
            .ok_or_else(|| fail("CPU001", "invalid control reference", Span::default()))?
        {
            ControlType::Task(worker)
            | ControlType::TaskSpawn(worker)
            | ControlType::TaskOutcome(worker) => {
                target(&worker.callee, worker.type_arguments.len(), worker.span).map(Some)
            }
            _ => Ok(None),
        }
    };
    let symbolic = |reference: ast::ControlExprRef| -> Result<Option<usize>, Diagnostic> {
        match source.control_expressions.get(reference.0).ok_or_else(|| {
            fail(
                "CPU001",
                "invalid control expression reference",
                Span::default(),
            )
        })? {
            ControlExpr::Task(worker)
            | ControlExpr::TaskSpawn(worker)
            | ControlExpr::TaskOutcome(worker) => {
                target(&worker.callee, worker.type_arguments.len(), worker.span).map(Some)
            }
            _ => Ok(None),
        }
    };
    budget.work(
        source
            .controls
            .len()
            .saturating_add(source.control_expressions.len()),
        Span::default(),
    )?;
    for index in 0..source.controls.len() {
        concrete(ast::ControlRef(index))?;
    }
    for index in 0..source.control_expressions.len() {
        symbolic(ast::ControlExprRef(index))?;
    }
    let mut graph = vec![Vec::new(); source.declarations.len()];
    for (index, declaration) in source.declarations.iter().enumerate() {
        match declaration {
            Declaration::Function(function) => {
                for sort in function.inputs.iter().chain(&function.outputs) {
                    budget.work(1, function.span)?;
                    if let InterfaceSort::Control(reference) = sort
                        && let Some(target) = concrete(*reference)?
                    {
                        budget.bytes(8, function.span)?;
                        graph[index].push(target);
                    }
                }
            }
            Declaration::GenericWord(word) => {
                for expression in word.inputs.iter().chain(&word.outputs) {
                    budget.work(1, word.span)?;
                    if let InterfaceExpr::Control(reference) = expression
                        && let Some(target) = symbolic(*reference)?
                    {
                        budget.bytes(8, word.span)?;
                        graph[index].push(target);
                    }
                }
            }
        }
    }
    let mut state = vec![0u8; graph.len()];
    let mut stack = Vec::new();
    for root in 0..graph.len() {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        stack.push((root, 0usize));
        while let Some((node, next)) = stack.last_mut() {
            budget.work(1, Span::default())?;
            if *next == graph[*node].len() {
                state[*node] = 2;
                stack.pop();
                continue;
            }
            let child = graph[*node][*next];
            *next += 1;
            if state[child] == 1 {
                return Err(fail(
                    "CPU002",
                    "worker interface dependency cycle",
                    Span::default(),
                ));
            }
            if state[child] == 0 {
                state[child] = 1;
                stack.push((child, 0));
            }
        }
    }
    Ok(())
}

/// Compile through universal template validation and the existing ground checker.
pub fn compile(
    source: &str,
    limits: &Limits,
    generic_limits: &GenericLimits,
) -> Result<CheckedProgram, Diagnostic> {
    compile_with_profile(
        source,
        limits,
        generic_limits,
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
}
pub fn compile_with_profile(
    source: &str,
    limits: &Limits,
    generic_limits: &GenericLimits,
    profile: LanguageProfile,
) -> Result<CheckedProgram, Diagnostic> {
    if !matches!(
        profile,
        LanguageProfile::AnnotatedGenericsExperiment0
            | LanguageProfile::DataTypesExperiment0
            | crate::check::LanguageProfile::ActiveVariantsExperiment0
            | crate::check::LanguageProfile::TextVariantsExperiment0
            | LanguageProfile::TextBytesExperiment0
            | LanguageProfile::TextViewsExperiment0
            | LanguageProfile::TextViewsVariantsExperiment0
            | LanguageProfile::ReturnedLoansExperiment0
            | LanguageProfile::SharedOwnershipExperiment0
            | LanguageProfile::CpuConcurrencyExperiment0
    ) {
        return Err(fail(
            "G001",
            "generic elaboration requires a generic/data profile",
            Span::default(),
        ));
    }
    let mut budget = Budget::new(generic_limits)?;
    // Fixed provenance storage includes the 64-byte source digest and headers.
    // This is a conservative logical copy budget, not measured heap residency.
    budget.bytes(512, Span::default())?;
    let tokens = crate::lexer::lex(source, limits)?;
    use sha2::{Digest, Sha256};
    let parsed = crate::parser::parse_source_with_identity(
        &tokens,
        limits,
        profile,
        Sha256::digest(source.as_bytes()).into(),
    )?;
    compile_source(
        &SourceProgramOwner::new(parsed),
        SourceInput::Standalone(source),
        limits,
        budget,
    )
}
pub(crate) fn compile_source_program(
    source: &SourceProgramOwner,
    context: ModuleSourceContext<'_>,
    limits: &Limits,
    generic_limits: &GenericLimits,
) -> Result<CheckedProgram, Diagnostic> {
    let mut budget = Budget::new(generic_limits)?;
    budget.bytes(512, Span::default())?;
    compile_source(source, SourceInput::Modules(context), limits, budget)
}
fn compile_source(
    original: &SourceProgramOwner,
    input: SourceInput<'_>,
    limits: &Limits,
    mut budget: Budget,
) -> Result<CheckedProgram, Diagnostic> {
    let parsed = original.program();
    let (source_sha256, mut source_identity) = capture_identity(parsed, input, &mut budget)?;
    for declaration in &parsed.declarations {
        if let Declaration::GenericWord(word) = declaration
            && word.binders.len() > budget.limits.max_parameters
        {
            return Err(fail(
                "G900",
                "generic parameter budget exhausted",
                word.span,
            ));
        }
    }
    validate_worker_interface_dependencies(parsed, &mut budget)?;
    let witness =
        crate::check::check_generic_templates_owned(parsed, original.cpu_source(), limits)?;
    let mut templates = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut origins = Vec::new();
    for declaration in &witness.source().declarations {
        let name = match declaration {
            Declaration::Function(f) => &f.name,
            Declaration::GenericWord(w) => &w.name,
        };
        names.insert(name.as_str());
        let body = match declaration {
            Declaration::Function(function) => {
                for parameter in &function.params {
                    budget.bytes(32, parameter.span)?;
                    names.insert(parameter.name.as_str());
                }
                &function.body
            }
            Declaration::GenericWord(word) => &word.body,
        };
        let mut pending = vec![body];
        while let Some(body) = pending.pop() {
            for node in body {
                budget.work(1, node.span)?;
                match &node.kind {
                    NodeKind::Cpu(ast::CpuOperation::Scope { name, body }) => {
                        budget.bytes(40, node.span)?;
                        names.insert(name.as_str());
                        pending.push(body);
                    }
                    NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                        budget.bytes(arms.len() * 8, node.span)?;
                        pending.extend(arms);
                    }
                    NodeKind::VariantMatch { arms, .. }
                    | NodeKind::VariantMatchExpr { arms, .. } => {
                        budget.bytes(arms.len() * 16, node.span)?;
                        pending.extend(arms.iter().map(|(_, body)| body));
                    }
                    NodeKind::Let(name) => {
                        budget.bytes(32, node.span)?;
                        names.insert(name.as_str());
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    }
                    | NodeKind::SharedMatch {
                        success_body: then_body,
                        failure_body: else_body,
                        ..
                    } => {
                        budget.bytes(16, node.span)?;
                        pending.extend([then_body, else_body]);
                    }
                    NodeKind::While { condition, body } => {
                        budget.bytes(16, node.span)?;
                        pending.extend([condition, body]);
                    }
                    NodeKind::FieldWith { body, .. }
                    | NodeKind::FieldWithExpr { body, .. }
                    | NodeKind::OctetWith { body, .. } => {
                        budget.bytes(8, node.span)?;
                        pending.push(body);
                    }
                    _ => {}
                }
            }
        }
        if let Declaration::GenericWord(word) = declaration {
            budget.loans(&word.input_modes, &word.result_loans, word.span)?;
            let id = witness
                .declaration_id(&word.name)
                .ok_or_else(|| fail("G001", "missing resolved generic declaration", word.span))?;
            budget.bytes(
                word.name
                    .len()
                    .saturating_add(std::mem::size_of::<TemplateProvenance>()),
                word.span,
            )?;
            let signature_terms = word
                .inputs
                .len()
                .checked_add(word.outputs.len())
                .ok_or_else(|| fail("G900", "generic signature size overflow", word.span))?;
            let signature_bytes = signature_terms
                .checked_mul(std::mem::size_of::<crate::ast::InterfaceExpr>())
                .ok_or_else(|| fail("G900", "generic signature byte cost overflow", word.span))?;
            budget.work(signature_terms, word.span)?;
            budget.bytes(signature_bytes, word.span)?;
            let mut parameters = Vec::new();
            for parameter in &word.binders {
                budget.bytes(parameter.name.len() + 16, parameter.span)?;
                parameters.push((parameter.name.clone(), parameter.bounds));
            }
            origins.push(TemplateProvenance {
                declaration: id,
                name: word.name.clone(),
                span: word.span,
                parameters,
                inputs: word.inputs.clone(),
                outputs: word.outputs.clone(),
                declared_effects: word.declared_effects,
                input_modes: word.input_modes.clone(),
                result_loans: word.result_loans.clone(),
            });
            templates.insert(word.name.as_str(), (id, word));
        }
    }
    validate_cycles(witness.source(), &witness, &mut budget)?;
    let context = crate::type_context::TypeContext::validate(
        &parsed.types,
        &crate::type_context::TypeContextLimits::default(),
    )
    .map_err(|e| crate::check::type_context_error(e, Span::default()))?;
    if (parsed.profile.is_shared() || parsed.profile.is_cpu())
        || !parsed.constructors.declarations.is_empty()
    {
        budget.bytes(parsed.constructors.clone_cost(limits)?, Span::default())?;
    }
    budget.bytes(
        parsed
            .controls
            .len()
            .saturating_mul(128)
            .saturating_add(parsed.control_expressions.len().saturating_mul(128)),
        Span::default(),
    )?;
    for control in &parsed.controls {
        if let ast::ControlType::Task(worker)
        | ast::ControlType::TaskSpawn(worker)
        | ast::ControlType::TaskOutcome(worker) = control
        {
            budget.bytes(
                worker
                    .callee
                    .len()
                    .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                worker.span,
            )?;
        }
    }
    for control in &parsed.control_expressions {
        if let ast::ControlExpr::Task(worker)
        | ast::ControlExpr::TaskSpawn(worker)
        | ast::ControlExpr::TaskOutcome(worker) = control
        {
            budget.bytes(
                worker
                    .callee
                    .len()
                    .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                worker.span,
            )?;
        }
    }
    let mut engine = Engine {
        context,
        constructors: parsed.constructors.clone(),
        types: parsed.types.clone(),
        controls: parsed.controls.clone(),
        control_expressions: &parsed.control_expressions,
        profile: parsed.profile,
        templates,
        names,
        budget,
        source_limits: limits,
        keys: BTreeMap::new(),
        per_declaration: BTreeMap::new(),
        instances: Vec::new(),
        depths: Vec::new(),
        site_keys: Vec::new(),
        capabilities: BTreeMap::new(),
    };
    let mut functions = Vec::new();
    let mut cpu_function_lineages = Vec::new();
    for declaration in &witness.source().declarations {
        if let Declaration::Function(f) = declaration {
            engine
                .budget
                .interface(f.inputs.len(), f.outputs.len(), false, f.span)?;
            engine
                .budget
                .loans(&f.input_modes, &f.result_loans, f.span)?;
            engine.budget.bytes(
                f.name.len() + f.params.iter().map(|p| p.name.len() + 16).sum::<usize>() + 32,
                f.span,
            )?;
            let id = witness
                .declaration_id(&f.name)
                .ok_or_else(|| fail("G001", "missing function declaration identity", f.span))?;
            for sort in f.inputs.iter().chain(&f.outputs) {
                engine.control_worker(*sort, CallerOrigin::Function(id), f.span)?;
            }
            let path = engine.cpu_root(original.cpu_source().is_some(), id as usize, f.span)?;
            let built = engine.block(&f.body, None, CallerOrigin::Function(id), 0, false, path)?;
            let body = engine.cpu_record_function(
                &mut cpu_function_lineages,
                id as usize,
                None,
                &[],
                built,
                f.span,
            )?;
            functions.push(Function {
                name: f.name.clone(),
                kind: f.kind,
                params: f.params.clone(),
                inputs: f.inputs.clone(),
                outputs: f.outputs.clone(),
                input_modes: f.input_modes.clone(),
                result_loans: f.result_loans.clone(),
                body,
                span: f.span,
                signature_origin: f.signature_origin,
                declared_effects: f.declared_effects,
            });
        }
    }
    let mut cursor = 0;
    while cursor < engine.instances.len() {
        if functions.len() >= limits.max_functions {
            return Err(fail(
                "G900",
                "elaborated function budget exhausted",
                Span::default(),
            ));
        }
        let selected = &engine.instances[cursor];
        engine.budget.bytes(
            selected.symbol.len() + selected.type_arguments.len() + 48,
            selected.template_span,
        )?;
        let instance = InstanceProvenance {
            declaration: selected.declaration,
            type_arguments: selected.type_arguments.clone(),
            symbol: selected.symbol.clone(),
            template_span: selected.template_span,
            call_sites: Vec::new(),
        };
        let word = match witness
            .source()
            .declarations
            .get(instance.declaration as usize)
        {
            Some(Declaration::GenericWord(word)) => word,
            _ => {
                return Err(fail(
                    "G001",
                    "missing template for selected instance",
                    instance.template_span,
                ));
            }
        };
        engine
            .budget
            .interface(word.inputs.len(), word.outputs.len(), true, word.span)?;
        engine
            .budget
            .loans(&word.input_modes, &word.result_loans, word.span)?;
        let inputs = word
            .inputs
            .iter()
            .map(|expr| engine.interface(*expr, Some(&instance.type_arguments), word.span))
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = word
            .outputs
            .iter()
            .map(|expr| engine.interface(*expr, Some(&instance.type_arguments), word.span))
            .collect::<Result<Vec<_>, _>>()?;
        for sort in inputs.iter().chain(&outputs) {
            engine.control_worker(*sort, CallerOrigin::Instance(cursor), word.span)?;
        }
        let path = engine.cpu_root(
            original.cpu_source().is_some(),
            instance.declaration as usize,
            word.span,
        )?;
        let built = engine.block(
            &word.body,
            Some(&instance.type_arguments),
            CallerOrigin::Instance(cursor),
            0,
            true,
            path,
        )?;
        let body = engine.cpu_record_function(
            &mut cpu_function_lineages,
            instance.declaration as usize,
            Some(instance.declaration),
            &instance.type_arguments,
            built,
            word.span,
        )?;
        functions.push(Function {
            name: instance.symbol,
            kind: FunctionKind::Word,
            params: Vec::new(),
            inputs,
            outputs,
            input_modes: word.input_modes.clone(),
            result_loans: word.result_loans.clone(),
            body,
            span: word.span,
            signature_origin: SignatureOrigin::Specialized,
            declared_effects: Some(word.declared_effects),
        });
        cursor += 1;
    }
    let worker_selections = WorkerSelections {
        templates: &engine.templates,
        instances: &engine.instances,
    };
    validate_depth(&functions, Some(&worker_selections), &mut engine.budget)?;
    if !engine.constructors.declarations.is_empty() {
        engine.constructors.validate(&engine.types, limits)?;
        engine
            .constructors
            .validate_instances(&engine.types, limits)?;
    }
    let program = Program {
        functions,
        types: engine.types,
        controls: engine.controls,
        type_origins: parsed.type_origins.clone(),
    };
    let checked_result = if parsed.profile.is_shared() || parsed.profile.is_cpu() {
        let mut source_bytes = String::new();
        match input {
            SourceInput::Standalone(source) => source_bytes.push_str(source),
            SourceInput::Modules(context) => {
                for source in context.sources {
                    if source_bytes.len().saturating_add(source.text.len())
                        > limits.max_source_bytes
                    {
                        return Err(fail(
                            "G900",
                            "shared module source byte limit exceeded",
                            Span::default(),
                        ));
                    }
                    source_bytes.push_str(&source.text);
                }
            }
        }
        let source_types = if parsed.profile.is_cpu() {
            crate::shared_source_types::cpu_executable_source_types(
                &source_bytes,
                &engine.constructors,
                &program.types,
                limits,
            )?
        } else {
            crate::shared_source_types::executable_source_types(
                &source_bytes,
                &engine.constructors,
                &program.types,
                limits,
            )?
        };
        if parsed.profile.is_cpu() {
            let source = original.cpu_source().ok_or_else(|| {
                fail(
                    "CPU001",
                    "CPU elaboration lost its original shared source allocation",
                    Span::default(),
                )
            })?;
            let emitted = cpu_seal_expanded_program(
                std::sync::Arc::clone(source),
                cpu_function_lineages,
                program,
                &mut engine.budget,
                limits,
            )?;
            crate::check::check_cpu_source_with_types(
                emitted,
                limits,
                parsed.profile,
                source_types,
                &origins,
                &engine.instances,
                &source_identity,
                &source_sha256,
            )
        } else {
            crate::check::check_source_with_types(program, limits, parsed.profile, &source_types)
        }
    } else {
        crate::check::check_with_profile(program, limits, parsed.profile)
    };
    let mut checked = checked_result.map_err(|mut error| {
        // Diagnostics have a separate bounded formatting allowance; failed
        // checking never returns a provenance or a partial compiler witness.
        let mut remaining = 4096usize;
        // Display only catalogued instance symbols as original template calls.
        // Prefix lookalikes are ordinary source identifiers and stay untouched.
        let display: BTreeMap<_, _> = engine
            .instances
            .iter()
            .filter_map(|instance| {
                let name = source_identity
                    .declarations
                    .get(instance.declaration as usize)
                    .map(|definition| definition.original_name.as_str())
                    .or_else(|| {
                        origins
                            .iter()
                            .find(|origin| origin.declaration == instance.declaration)
                            .map(|origin| origin.name.as_str())
                    })?;
                Some((
                    instance.symbol.as_str(),
                    (name, instance.type_arguments.as_slice()),
                ))
            })
            .collect();
        let original = std::mem::take(&mut error.message);
        let mut displayed = String::with_capacity(original.len());
        for part in original.split_inclusive(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
            let boundary = part
                .bytes()
                .position(|b| !b.is_ascii_alphanumeric() && b != b'_')
                .unwrap_or(part.len());
            let (word, separator) = part.split_at(boundary);
            if let Some((name, arguments)) = display.get(word) {
                let replacement = format!(
                    "generic.call {} [{}]",
                    name,
                    arguments
                        .iter()
                        .map(Type::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                let growth = replacement.len().saturating_sub(word.len());
                if growth > remaining {
                    displayed =
                        "generic source diagnostic exceeded its formatting allowance".into();
                    remaining = 0;
                    break;
                }
                remaining -= growth;
                displayed.push_str(&replacement);
            } else {
                displayed.push_str(word);
            }
            displayed.push_str(separator);
        }
        error.message = displayed;
        for instance in &engine.instances {
            if (instance
                .call_sites
                .iter()
                .any(|site| site.span == error.span)
                || original
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|word| word == instance.symbol))
                && let Some(origin) = origins
                    .iter()
                    .find(|origin| origin.declaration == instance.declaration)
            {
                let arguments = instance
                    .type_arguments
                    .iter()
                    .map(Type::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                let context = if let Some(definition) = source_identity
                    .declarations
                    .get(instance.declaration as usize)
                {
                    format!(
                        "; generic {} [{}], template {}:{}..{}",
                        definition.original_name,
                        arguments,
                        definition.source_id,
                        definition.local_span.start,
                        definition.local_span.end
                    )
                } else {
                    format!(
                        "; generic {} [{}], template {}..{}",
                        origin.name, arguments, origin.span.start, origin.span.end
                    )
                };
                if context.len() > remaining {
                    break;
                }
                remaining -= context.len();
                error.message.push_str(&context);
            }
        }
        error
    })?;
    if !engine.constructors.declarations.is_empty() {
        bind_constructor_instances(
            &mut source_identity,
            &engine.constructors,
            checked.type_context(),
            &mut engine.budget,
        )?;
    }
    let allowed = checked
        .program()
        .functions
        .iter()
        .filter(|f| f.signature_origin != SignatureOrigin::Specialized)
        .map(|f| f.name.clone())
        .collect();
    checked.typed_ir = checked.typed_ir.clone().restrict_exports(&allowed);
    engine.budget.bytes(
        parsed
            .controls
            .len()
            .saturating_mul(128)
            .saturating_add(parsed.control_expressions.len().saturating_mul(128)),
        Span::default(),
    )?;
    for control in &parsed.controls {
        if let ast::ControlType::Task(worker)
        | ast::ControlType::TaskSpawn(worker)
        | ast::ControlType::TaskOutcome(worker) = control
        {
            engine.budget.bytes(
                worker
                    .callee
                    .len()
                    .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                worker.span,
            )?;
        }
    }
    for control in &parsed.control_expressions {
        if let ast::ControlExpr::Task(worker)
        | ast::ControlExpr::TaskSpawn(worker)
        | ast::ControlExpr::TaskOutcome(worker) = control
        {
            engine.budget.bytes(
                worker
                    .callee
                    .len()
                    .saturating_add(worker.type_arguments.len().saturating_mul(16)),
                worker.span,
            )?;
        }
    }
    checked.generic_provenance = Some(GenericProvenance {
        source_sha256,
        profile: parsed.profile,
        templates: origins,
        instances: engine.instances,
        usage: engine.budget.usage,
        source_identity,
        source_controls: parsed.controls.clone(),
        control_expressions: parsed.control_expressions.clone(),
        constructors: ((parsed.profile.is_shared() || parsed.profile.is_cpu())
            || !engine.constructors.declarations.is_empty())
        .then_some(engine.constructors),
    });
    // Raw source authority is minted only after rigid templates, specialization,
    // ground checking, effects, and resource verification all succeed. Module
    // compilation attaches its witness after completing package export checks.
    if let SourceInput::Standalone(text) = input {
        checked.source_witness = Some(
            if let Some(catalogue) = checked.generics().and_then(|p| p.constructors()) {
                crate::source_witness::SourceWitness::standalone_generic_with_constructors(
                    text,
                    parsed,
                    catalogue,
                    &checked.program().types,
                    limits.max_source_bytes,
                )?
            } else {
                crate::source_witness::SourceWitness::standalone_generic(
                    text,
                    parsed,
                    limits.max_source_bytes,
                )?
            },
        );
        if parsed.profile.is_cpu() {
            checked.bind_cpu_original_source()?;
        }
    }
    Ok(checked)
}
struct Engine<'a> {
    context: crate::type_context::TypeContext,
    constructors: crate::constructors::Catalogue,
    types: crate::type_context::RawTypeTable,
    controls: Vec<ast::ControlType>,
    control_expressions: &'a [ast::ControlExpr],
    profile: LanguageProfile,
    templates: BTreeMap<&'a str, (u32, &'a GenericWord)>,
    names: BTreeSet<&'a str>,
    budget: Budget,
    source_limits: &'a Limits,
    keys: BTreeMap<Key, usize>,
    per_declaration: BTreeMap<u32, usize>,
    instances: Vec<InstanceProvenance>,
    depths: Vec<usize>,
    site_keys: Vec<BTreeSet<(u8, usize, usize, usize)>>,
    capabilities: BTreeMap<Type, crate::type_context::Capabilities>,
}
impl Engine<'_> {
    fn select_worker(
        &mut self,
        name: &str,
        arguments: &[Type],
        caller: CallerOrigin,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.templates.contains_key(name) {
            self.select(name, arguments.to_vec(), caller, span)?;
        } else if !arguments.is_empty() || !self.names.contains(name) {
            return Err(fail(
                "CPU001",
                "worker must name an exact concrete or generic declaration",
                span,
            ));
        }
        Ok(())
    }

    fn control_worker(
        &mut self,
        sort: ast::InterfaceSort,
        caller: CallerOrigin,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let ast::InterfaceSort::Control(reference) = sort else {
            return Ok(());
        };
        let control = self
            .controls
            .get(reference.0)
            .ok_or_else(|| fail("CPU001", "invalid control reference", span))?
            .clone();
        if let ast::ControlType::Task(worker)
        | ast::ControlType::TaskSpawn(worker)
        | ast::ControlType::TaskOutcome(worker) = control
        {
            self.select_worker(&worker.callee, &worker.type_arguments, caller, worker.span)?;
        }
        Ok(())
    }

    fn interface(
        &mut self,
        expression: ast::InterfaceExpr,
        arguments: Option<&[Type]>,
        span: Span,
    ) -> Result<ast::InterfaceSort, Diagnostic> {
        self.budget.work(1, span)?;
        match expression {
            ast::InterfaceExpr::Data(expression) => self
                .substituted(expression, arguments, span)
                .map(ast::InterfaceSort::Data),
            ast::InterfaceExpr::Control(reference) => {
                let control = self
                    .control_expressions
                    .get(reference.0)
                    .ok_or_else(|| fail("CPU001", "invalid control expression reference", span))?
                    .clone();
                self.ground_control_family(control, arguments, span)
            }
        }
    }

    fn ground_control_family(
        &mut self,
        expression: ast::ControlExpr,
        arguments: Option<&[Type]>,
        span: Span,
    ) -> Result<ast::InterfaceSort, Diagnostic> {
        let mut selected = None;
        for control in crate::constructors::control_family(expression.clone())
            .into_iter()
            .flatten()
        {
            self.budget.work(1, span)?;
            let sort = crate::constructors::ground_interface(
                ast::InterfaceExpr::Control(ast::ControlExprRef(0)),
                std::slice::from_ref(&control),
                &mut self.controls,
                &mut self.constructors,
                arguments,
                &mut self.types,
                self.source_limits,
                span,
            )?;
            if control == expression {
                selected = Some(sort);
            }
        }
        selected.ok_or_else(|| {
            fail(
                "CPU001",
                "control family omitted its selected interface",
                span,
            )
        })
    }

    fn substituted(
        &mut self,
        expression: TypeExpr,
        arguments: Option<&[Type]>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        self.budget.work(1, span)?;
        self.constructors.ground(
            expression,
            arguments,
            &mut self.types,
            self.source_limits,
            span,
        )
    }
    fn capabilities_of(
        &mut self,
        ty: Type,
        span: Span,
    ) -> Result<crate::type_context::Capabilities, Diagnostic> {
        self.budget.work(1, span)?;
        if let Some(caps) = self.capabilities.get(&ty) {
            return Ok(*caps);
        }
        if self.context.capabilities_of(ty).is_ok() {
            return self
                .context
                .capabilities_of(ty)
                .map_err(|e| fail("DT001", e.to_string(), span));
        }
        // Constructor rows are append-only while specializing. Existing rows
        // retain their sealed capabilities; charge each new graph traversal
        // before caching rather than validating the entire growing table for
        // every match.
        let mut limits = self.source_limits.clone();
        limits.max_steps = limits.max_steps.min(
            self.budget
                .limits
                .max_work
                .saturating_sub(self.budget.usage.work),
        );
        if limits.max_steps == 0 {
            return Err(fail("G900", "generic work budget exhausted", span));
        }
        let (caps, visits) =
            self.constructors
                .capabilities_with_work(ty, &self.types, &limits, span)?;
        self.budget.work(visits, span)?;
        self.budget.bytes(64, span)?;
        self.capabilities.insert(ty, caps);
        Ok(caps)
    }
    fn select(
        &mut self,
        name: &str,
        arguments: Vec<Type>,
        caller: CallerOrigin,
        span: Span,
    ) -> Result<String, Diagnostic> {
        self.budget.work(1, span)?;
        let (declaration, word) = *self
            .templates
            .get(name)
            .ok_or_else(|| fail("G001", format!("unknown generic template {name}"), span))?;
        if arguments.len() != word.binders.len() {
            return Err(fail(
                "G001",
                format!(
                    "{name} requires {} explicit type arguments",
                    word.binders.len()
                ),
                span,
            ));
        }
        for (ty, binder) in arguments.iter().zip(&word.binders) {
            let caps = self.capabilities_of(*ty, span)?;
            let admitted = ((self.profile.is_shared() || self.profile.is_cpu())
                || binder.bounds.legacy_constraint().is_some())
                && binder.bounds.satisfied_by(caps)
                && ((self.profile.is_data() || self.profile.is_cpu()) || ty.is_scalar());
            if !admitted {
                return Err(fail(
                    "G002",
                    format!("{name}: {ty} does not satisfy {:?}", binder.bounds),
                    span,
                ));
            }
        }
        self.budget.bytes(arguments.len() + 40, span)?;
        let key = Key {
            declaration,
            arguments,
        };
        let index = if let Some(&index) = self.keys.get(&key) {
            index
        } else {
            let depth = match caller {
                CallerOrigin::Function(_) => 1,
                CallerOrigin::Instance(index) => self.depths[index] + 1,
            };
            if depth > self.budget.limits.max_depth {
                return Err(fail(
                    "G900",
                    "generic instantiation depth budget exhausted",
                    span,
                ));
            }
            let count = self.per_declaration.get(&declaration).copied().unwrap_or(0);
            if count >= self.budget.limits.max_instances_per_declaration
                || self.instances.len() >= self.budget.limits.max_instances
                || self.instances.len() >= self.source_limits.max_functions
            {
                return Err(fail(
                    "G900",
                    format!("{name}: generic instance budget exhausted"),
                    span,
                ));
            }
            let index = self.instances.len();
            let mut suffix = 0usize;
            let symbol = loop {
                self.budget.work(1, span)?;
                let candidate = format!("__kg_instance_{declaration}_{index}_{suffix}");
                if !self.names.contains(candidate.as_str()) {
                    break candidate;
                }
                suffix += 1;
            };
            self.budget
                .bytes(symbol.len() + key.arguments.len() + 64, span)?;
            self.instances.push(InstanceProvenance {
                declaration,
                type_arguments: key.arguments.clone(),
                symbol,
                template_span: word.span,
                call_sites: Vec::new(),
            });
            self.depths.push(depth);
            self.site_keys.push(BTreeSet::new());
            self.keys.insert(key, index);
            self.per_declaration.insert(declaration, count + 1);
            self.budget.usage.instances += 1;
            index
        };
        let site = InstantiationSite { span, caller };
        let (kind, identity) = match caller {
            CallerOrigin::Function(id) => (0, id as usize),
            CallerOrigin::Instance(index) => (1, index),
        };
        let key = (kind, identity, span.start, span.end);
        let comparisons =
            (usize::BITS - (self.site_keys[index].len() + 1).leading_zeros()) as usize;
        self.budget.work(2 * comparisons + 1, span)?;
        if !self.site_keys[index].contains(&key) {
            self.budget.bytes(128, span)?;
            self.site_keys[index].insert(key);
            self.instances[index].call_sites.push(site);
        }
        self.budget
            .bytes(self.instances[index].symbol.len(), span)?;
        Ok(self.instances[index].symbol.clone())
    }
    fn shared_payload(
        &mut self,
        family: crate::type_context::SharedHandleFamily,
        payload: TypeExpr,
        arguments: Option<&[Type]>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        use crate::constructors::Intrinsic as I;
        use crate::type_context::SharedHandleFamily as F;
        let payload = self.substituted(payload, arguments, span)?;
        let tags = match family {
            F::LocalStrong | F::LocalWeak => [
                I::LocalShared,
                I::LocalWeak,
                I::LocalUpgrade,
                I::LocalUnwrap,
            ],
            F::AtomicStrong | F::AtomicWeak => [
                I::AtomicShared,
                I::AtomicWeak,
                I::AtomicUpgrade,
                I::AtomicUnwrap,
            ],
        };
        for tag in tags {
            self.budget.work(1, span)?;
            let expression = self.constructors.intrinsic_application(
                tag,
                vec![TypeExpr::Ground(payload)],
                span,
                self.source_limits,
            )?;
            self.constructors.ground(
                expression,
                None,
                &mut self.types,
                self.source_limits,
                span,
            )?;
        }
        Ok(payload)
    }

    // Constructor interning and specialization temporaries never occupy every
    // recursive control-flow frame. Ordinary source depth remains unchanged.
    #[inline(never)]
    fn leaf_kind(
        &mut self,
        node: &Node,
        arguments: Option<&[Type]>,
        caller: CallerOrigin,
        original: &Option<std::sync::Arc<CpuOriginalNodePath>>,
    ) -> Result<CpuBuiltKind, Diagnostic> {
        let kind = match &node.kind {
            NodeKind::Cpu(operation) => {
                let metadata = match operation {
                    ast::CpuOperation::Spawn { scope, worker } => scope
                        .len()
                        .saturating_add(worker.callee.len())
                        .saturating_add(
                            worker
                                .type_arguments
                                .len()
                                .saturating_mul(std::mem::size_of::<TypeExpr>()),
                        ),
                    ast::CpuOperation::ChannelNew { scope, .. }
                    | ast::CpuOperation::Cancel { scope } => scope.len(),
                    _ => 0,
                };
                self.budget.bytes(metadata, node.span)?;
                if let Some(control) = crate::constructors::operation_control(operation) {
                    self.ground_control_family(control, arguments, node.span)?;
                }
                NodeKind::Cpu(match operation {
                    ast::CpuOperation::Spawn { scope, worker } => {
                        let type_arguments = worker
                            .type_arguments
                            .iter()
                            .map(|expression| self.substituted(*expression, arguments, node.span))
                            .collect::<Result<Vec<_>, _>>()?;
                        self.select_worker(&worker.callee, &type_arguments, caller, worker.span)?;
                        ast::CpuOperation::Spawn {
                            scope: scope.clone(),
                            worker: ast::WorkerReferenceExpr {
                                callee: worker.callee.clone(),
                                type_arguments: type_arguments
                                    .into_iter()
                                    .map(TypeExpr::Ground)
                                    .collect(),
                                span: worker.span,
                            },
                        }
                    }
                    ast::CpuOperation::ChannelNew { scope, payload } => {
                        ast::CpuOperation::ChannelNew {
                            scope: scope.clone(),
                            payload: TypeExpr::Ground(
                                self.substituted(*payload, arguments, node.span)?,
                            ),
                        }
                    }
                    ast::CpuOperation::Channel { operation, payload } => {
                        ast::CpuOperation::Channel {
                            operation: *operation,
                            payload: TypeExpr::Ground(
                                self.substituted(*payload, arguments, node.span)?,
                            ),
                        }
                    }
                    ast::CpuOperation::Atomic {
                        operation,
                        scalar,
                        scope,
                        order,
                        failure_order,
                    } => ast::CpuOperation::Atomic {
                        operation: *operation,
                        scalar: TypeExpr::Ground(self.substituted(*scalar, arguments, node.span)?),
                        scope: *scope,
                        order: *order,
                        failure_order: *failure_order,
                    },
                    ast::CpuOperation::Scope { .. } | ast::CpuOperation::Match { .. } => {
                        return Err(fail(
                            "G001",
                            "CPU block reached generic leaf elaboration",
                            node.span,
                        ));
                    }
                    ast::CpuOperation::Join
                    | ast::CpuOperation::Cancel { .. }
                    | ast::CpuOperation::CancelCurrent
                    | ast::CpuOperation::Cancelled
                    | ast::CpuOperation::WaitCancelled
                    | ast::CpuOperation::ErrorPropagate => operation.clone(),
                })
            }
            NodeKind::SharedOperation {
                operation,
                family,
                payload,
            } => NodeKind::SharedOperation {
                operation: *operation,
                family: *family,
                payload: TypeExpr::Ground(
                    self.shared_payload(*family, *payload, arguments, node.span)?,
                ),
            },
            NodeKind::GenericCall {
                callee,
                type_arguments,
            } => {
                self.budget
                    .work(type_arguments.len() + callee.len(), node.span)?;
                let arguments = type_arguments
                    .iter()
                    .map(|expr| self.substituted(*expr, arguments, node.span))
                    .collect::<Result<Vec<_>, _>>()?;
                NodeKind::Word(self.select(callee, arguments, caller, node.span)?)
            }
            NodeKind::Word(name) | NodeKind::ForeignCall(name) | NodeKind::Let(name) => {
                self.budget.bytes(name.len(), node.span)?;
                node.kind.clone()
            }
            NodeKind::OctetLiteral { data, .. } => {
                self.budget.bytes(data.bytes().len(), node.span)?;
                node.kind.clone()
            }
            NodeKind::OctetOperation(_) => node.kind.clone(),
            NodeKind::Push(value) => NodeKind::Push(*value),
            NodeKind::Trap => NodeKind::Trap,
            NodeKind::VariantNewExpr {
                union_type,
                variant,
            } => NodeKind::VariantNew {
                union_type: self.substituted(*union_type, arguments, node.span)?,
                variant: *variant,
            },
            NodeKind::RecordNewExpr(expression) => {
                NodeKind::RecordNew(self.substituted(*expression, arguments, node.span)?)
            }
            NodeKind::RecordGetExpr { record_type, field } => NodeKind::RecordGet {
                record_type: self.substituted(*record_type, arguments, node.span)?,
                field: *field,
            },
            NodeKind::FieldActionExpr {
                record_type,
                field,
                action,
            } => NodeKind::FieldAction {
                record_type: self.substituted(*record_type, arguments, node.span)?,
                field: *field,
                action: *action,
            },
            NodeKind::FieldBorrowExpr {
                record_type,
                field,
                mode,
            } => NodeKind::FieldBorrow {
                record_type: self.substituted(*record_type, arguments, node.span)?,
                field: *field,
                mode: *mode,
            },
            NodeKind::FieldBorrow { .. } => node.kind.clone(),
            NodeKind::RecordNew(_) | NodeKind::RecordGet { .. } | NodeKind::FieldAction { .. } => {
                node.kind.clone()
            }
            NodeKind::VariantNew { .. }
            | NodeKind::VariantTest { .. }
            | NodeKind::VariantPayload { .. } => node.kind.clone(),
            NodeKind::VariantMatch { .. }
            | NodeKind::VariantMatchExpr { .. }
            | NodeKind::SharedMatch { .. }
            | NodeKind::If { .. }
            | NodeKind::While { .. }
            | NodeKind::FieldWith { .. }
            | NodeKind::FieldWithExpr { .. }
            | NodeKind::OctetWith { .. } => {
                return Err(fail(
                    "G001",
                    "control node reached generic leaf elaboration",
                    node.span,
                ));
            }
        };
        let lineage = self.cpu_lineage(
            original,
            CpuGeneratedNodeRole::Direct,
            Vec::new(),
            node.span,
        )?;
        Ok(CpuBuiltKind { kind, lineage })
    }
}

#[derive(Clone, Debug)]
struct Edge {
    target: u32,
    arguments: Vec<TypeExpr>,
    span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SymbolicType {
    Ground(Type),
    Parameter(u8),
    Application(usize),
}
type SymbolicApplications =
    BTreeMap<(crate::constructors::ApplicationTarget, Vec<SymbolicType>), usize>;

fn symbolic_expression(
    expression: TypeExpr,
    parameters: &[SymbolicType],
    catalogue: &crate::constructors::Catalogue,
    applications: &mut SymbolicApplications,
    budget: &mut Budget,
    span: Span,
) -> Result<SymbolicType, Diagnostic> {
    // Children are interned before their parent, making equality a bounded ID
    // comparison even for DAGs whose recursively expanded tree is enormous.
    let mut pending = vec![(expression, false, 0usize)];
    let mut completed = BTreeMap::new();
    let mut active = BTreeSet::new();
    while let Some((current, finish, depth)) = pending.pop() {
        budget.work(1, span)?;
        if depth > 128 {
            return Err(fail("G900", "symbolic constructor nesting exhausted", span));
        }
        let TypeExpr::Application(index) = current else {
            continue;
        };
        if completed.contains_key(&index) {
            continue;
        }
        let application = catalogue
            .applications
            .get(index)
            .ok_or_else(|| fail("G001", "invalid source application handle", span))?;
        if !finish {
            if !active.insert(index) {
                return Err(fail("G001", "cyclic source application arena", span));
            }
            budget.bytes((application.arguments.len() + 1).saturating_mul(48), span)?;
            pending.push((current, true, depth));
            for argument in application.arguments.iter().rev() {
                pending.push((*argument, false, depth + 1));
            }
            continue;
        }
        let mut arguments = Vec::new();
        budget.bytes(
            application
                .arguments
                .len()
                .saturating_mul(64)
                .saturating_add(128),
            span,
        )?;
        for argument in &application.arguments {
            arguments.push(match argument {
                TypeExpr::Ground(ty) => SymbolicType::Ground(*ty),
                TypeExpr::Parameter(index) => parameters
                    .get(usize::from(*index))
                    .cloned()
                    .ok_or_else(|| fail("G001", "generic parameter outside declaration", span))?,
                TypeExpr::Application(index) => completed
                    .get(index)
                    .cloned()
                    .ok_or_else(|| fail("G001", "incomplete symbolic application", span))?,
            });
        }
        let next = applications.len();
        let identity = *applications
            .entry((application.target, arguments))
            .or_insert(next);
        active.remove(&index);
        completed.insert(index, SymbolicType::Application(identity));
    }
    match expression {
        TypeExpr::Ground(ty) => Ok(SymbolicType::Ground(ty)),
        TypeExpr::Parameter(index) => parameters
            .get(usize::from(index))
            .cloned()
            .ok_or_else(|| fail("G001", "generic parameter outside declaration", span)),
        TypeExpr::Application(index) => completed
            .remove(&index)
            .ok_or_else(|| fail("G001", "incomplete symbolic application", span)),
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SymbolicKey {
    declaration: u32,
    arguments: Vec<SymbolicType>,
}
struct WalkFrame {
    key: SymbolicKey,
    next: usize,
}
fn validate_cycles(
    source: &ast::SourceProgram,
    witness: &crate::check::CheckedTemplates<'_>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    let worker_selections = None;
    let mut symbolic_applications = SymbolicApplications::new();
    let mut names = BTreeMap::new();
    for declaration in &source.declarations {
        let (name, generic) = match declaration {
            Declaration::Function(f) => (f.name.as_str(), false),
            Declaration::GenericWord(w) => (w.name.as_str(), true),
        };
        let id = witness
            .declaration_id(name)
            .ok_or_else(|| fail("G001", "missing declaration identity", Span::default()))?;
        names.insert(name, (id, generic));
    }
    let mut graph = BTreeMap::new();
    for declaration in &source.declarations {
        if let Declaration::Function(function) = declaration {
            for parameter in &function.params {
                if names.contains_key(parameter.name.as_str()) {
                    return Err(fail(
                        "E0202",
                        format!("duplicate or reserved binding {}", parameter.name),
                        parameter.span,
                    ));
                }
            }
        }
        let (name, body, locals) = match declaration {
            Declaration::Function(f) => (
                f.name.as_str(),
                &f.body,
                f.params.iter().map(|p| p.name.as_str()).collect(),
            ),
            Declaration::GenericWord(w) => (w.name.as_str(), &w.body, BTreeSet::new()),
        };
        let mut edges = Vec::new();
        collect_edges(
            body,
            locals,
            &names,
            &mut edges,
            worker_selections,
            budget,
            0,
        )?;
        graph.insert(witness.declaration_id(name).unwrap(), edges);
    }
    for declaration in &source.declarations {
        let Declaration::GenericWord(word) = declaration else {
            continue;
        };
        budget.bytes(word.binders.len() + 64, word.span)?;
        let start = SymbolicKey {
            declaration: witness.declaration_id(&word.name).unwrap(),
            arguments: (0..word.binders.len())
                .map(|index| SymbolicType::Parameter(index as u8))
                .collect(),
        };
        let mut frames = vec![WalkFrame {
            key: start,
            next: 0,
        }];
        let mut complete = BTreeSet::new();
        while !frames.is_empty() {
            budget.work(1, word.span)?;
            let frame = frames.last_mut().unwrap();
            let edges = &graph[&frame.key.declaration];
            if frame.next == edges.len() {
                let frame = frames.pop().unwrap();
                budget.bytes(frame.key.arguments.len() + 48, word.span)?;
                complete.insert(frame.key);
                continue;
            }
            let edge = &edges[frame.next];
            frame.next += 1;
            budget.work(edge.arguments.len() + 1, edge.span)?;
            let mut arguments = Vec::new();
            for expr in &edge.arguments {
                arguments.push(symbolic_expression(
                    *expr,
                    &frame.key.arguments,
                    &source.constructors,
                    &mut symbolic_applications,
                    budget,
                    edge.span,
                )?);
            }
            let key = SymbolicKey {
                declaration: edge.target,
                arguments,
            };
            budget.work(frames.len(), edge.span)?;
            if let Some(active) = frames
                .iter()
                .find(|frame| frame.key.declaration == key.declaration)
            {
                if active.key != key {
                    return Err(fail(
                        "G005",
                        format!(
                            "{}: recursive generic call changes its argument tuple",
                            word.name
                        ),
                        edge.span,
                    ));
                }
                continue;
            }
            if complete.contains(&key) {
                continue;
            }
            if frames.len() >= 4096 {
                return Err(fail(
                    "G900",
                    "generic declaration graph depth exhausted",
                    edge.span,
                ));
            }
            budget.bytes(key.arguments.len() + 48, edge.span)?;
            frames.push(WalkFrame { key, next: 0 });
        }
    }
    Ok(())
}
struct WorkerSelections<'a, 'source> {
    templates: &'a BTreeMap<&'source str, (u32, &'source GenericWord)>,
    instances: &'a [InstanceProvenance],
}

fn collect_edges<'a>(
    body: &'a Block,
    mut locals: BTreeSet<&'a str>,
    names: &BTreeMap<&str, (u32, bool)>,
    edges: &mut Vec<Edge>,
    worker_selections: Option<&WorkerSelections<'_, '_>>,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), Diagnostic> {
    if depth > 256 {
        return Err(fail(
            "G900",
            "generic dependency traversal depth exhausted",
            Span::default(),
        ));
    }
    for node in body {
        budget.work(1, node.span)?;
        match &node.kind {
            NodeKind::Cpu(ast::CpuOperation::Scope { body, .. }) => {
                collect_edges(
                    body,
                    locals.clone(),
                    names,
                    edges,
                    worker_selections,
                    budget,
                    depth + 1,
                )?;
            }
            NodeKind::Cpu(ast::CpuOperation::Match { arms, .. }) => {
                for body in arms {
                    collect_edges(
                        body,
                        locals.clone(),
                        names,
                        edges,
                        worker_selections,
                        budget,
                        depth + 1,
                    )?;
                }
            }
            NodeKind::Cpu(ast::CpuOperation::Spawn { .. })
            | NodeKind::GenericCall { .. }
            | NodeKind::Word(_)
            | NodeKind::Let(_) => {
                collect_leaf_edge(node, &mut locals, names, edges, worker_selections, budget)?
            }
            NodeKind::VariantMatch { arms, .. } | NodeKind::VariantMatchExpr { arms, .. } => {
                for (_, body) in arms {
                    collect_edges(
                        body,
                        locals.clone(),
                        names,
                        edges,
                        worker_selections,
                        budget,
                        depth + 1,
                    )?;
                }
            }
            NodeKind::If {
                then_body,
                else_body,
            }
            | NodeKind::SharedMatch {
                success_body: then_body,
                failure_body: else_body,
                ..
            } => {
                budget.bytes(
                    locals.len().checked_mul(64).ok_or_else(|| {
                        fail("G900", "generic binding-copy cost overflow", node.span)
                    })?,
                    node.span,
                )?;
                collect_edges(
                    then_body,
                    locals.clone(),
                    names,
                    edges,
                    worker_selections,
                    budget,
                    depth + 1,
                )?;
                collect_edges(
                    else_body,
                    locals.clone(),
                    names,
                    edges,
                    worker_selections,
                    budget,
                    depth + 1,
                )?;
            }
            NodeKind::While { condition, body } => {
                budget.bytes(
                    locals.len().checked_mul(64).ok_or_else(|| {
                        fail("G900", "generic binding-copy cost overflow", node.span)
                    })?,
                    node.span,
                )?;
                collect_edges(
                    condition,
                    locals.clone(),
                    names,
                    edges,
                    worker_selections,
                    budget,
                    depth + 1,
                )?;
                collect_edges(
                    body,
                    locals.clone(),
                    names,
                    edges,
                    worker_selections,
                    budget,
                    depth + 1,
                )?;
            }
            NodeKind::FieldWith { body, .. }
            | NodeKind::FieldWithExpr { body, .. }
            | NodeKind::OctetWith { body, .. } => collect_edges(
                body,
                locals.clone(),
                names,
                edges,
                worker_selections,
                budget,
                depth + 1,
            )?,
            _ => {}
        }
    }
    Ok(())
}

/// Non-recursive edge collection, kept out of the recursive `collect_edges` frame.
#[inline(never)]
fn collect_leaf_edge<'a>(
    node: &'a Node,
    locals: &mut BTreeSet<&'a str>,
    names: &BTreeMap<&str, (u32, bool)>,
    edges: &mut Vec<Edge>,
    worker_selections: Option<&WorkerSelections<'_, '_>>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    match &node.kind {
        NodeKind::Cpu(ast::CpuOperation::Spawn { worker, .. }) => {
            let (target, arguments) = if let Some(selections) = worker_selections {
                let symbol = if let Some((declaration, _)) =
                    selections.templates.get(worker.callee.as_str())
                {
                    budget.work(
                        selections
                            .instances
                            .len()
                            .saturating_mul(worker.type_arguments.len().saturating_add(1)),
                        worker.span,
                    )?;
                    selections.instances.iter().find(|instance| {
                        instance.declaration == *declaration
                            && instance.type_arguments.len() == worker.type_arguments.len()
                            && instance.type_arguments.iter().zip(&worker.type_arguments)
                                .all(|(ty, expression)| matches!(expression, TypeExpr::Ground(actual) if actual == ty))
                    }).map(|instance| instance.symbol.as_str())
                        .ok_or_else(|| fail("CPU001", "missing exact generic worker instance", worker.span))?
                } else {
                    if !worker.type_arguments.is_empty() {
                        return Err(fail(
                            "CPU001",
                            "concrete worker requires empty type arguments",
                            worker.span,
                        ));
                    }
                    worker.callee.as_str()
                };
                let &(target, _) = names.get(symbol).ok_or_else(|| {
                    fail(
                        "CPU001",
                        "worker instance has no emitted function",
                        worker.span,
                    )
                })?;
                (target, Vec::new())
            } else {
                let &(target, generic) = names
                    .get(worker.callee.as_str())
                    .ok_or_else(|| fail("CPU001", "unknown worker declaration", worker.span))?;
                if !generic && !worker.type_arguments.is_empty() {
                    return Err(fail(
                        "CPU001",
                        "concrete worker requires empty type arguments",
                        worker.span,
                    ));
                }
                (target, worker.type_arguments.clone())
            };
            budget.bytes(
                48usize.saturating_add(
                    arguments
                        .len()
                        .saturating_mul(std::mem::size_of::<TypeExpr>()),
                ),
                worker.span,
            )?;
            edges.push(Edge {
                target,
                arguments,
                span: worker.span,
            });
        }
        NodeKind::GenericCall {
            callee,
            type_arguments,
        } => {
            let &(target, generic) = names.get(callee.as_str()).ok_or_else(|| {
                fail(
                    "G001",
                    format!("unknown generic template {callee}"),
                    node.span,
                )
            })?;
            if !generic {
                return Err(fail(
                    "G001",
                    "generic.call target is not a template",
                    node.span,
                ));
            }
            budget.bytes(type_arguments.len() + 48, node.span)?;
            edges.push(Edge {
                target,
                arguments: type_arguments.clone(),
                span: node.span,
            });
        }
        NodeKind::Word(name) if !locals.contains(name.as_str()) => {
            if let Some(&(target, generic)) = names.get(name.as_str()) {
                if generic {
                    return Err(fail(
                        "G001",
                        format!("{name} requires generic.call with explicit arguments"),
                        node.span,
                    ));
                }
                budget.bytes(48, node.span)?;
                edges.push(Edge {
                    target,
                    arguments: Vec::new(),
                    span: node.span,
                });
            } else if crate::effects::primitive_effect(name, Type::I64).is_none() {
                return Err(fail(
                    "G001",
                    format!("unknown source word {name}"),
                    node.span,
                ));
            }
        }
        NodeKind::Let(name) => {
            if names.contains_key(name.as_str()) {
                return Err(fail(
                    "E0202",
                    format!("duplicate or reserved binding {name}"),
                    node.span,
                ));
            }
            budget.bytes(32, node.span)?;
            locals.insert(name);
        }
        _ => {}
    }
    Ok(())
}

struct DepthFrame {
    id: usize,
    next: usize,
    depth: usize,
}
/// Check selected dependency paths after caching, including recursive components.
/// Reentering an identical function closes that path; another selected instance
/// still contributes a level even when a prior source call already cached it.
fn validate_depth(
    functions: &[Function],
    worker_selections: Option<&WorkerSelections<'_, '_>>,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    let names = functions
        .iter()
        .enumerate()
        .map(|(index, f)| (f.name.as_str(), (index as u32, false)))
        .collect::<BTreeMap<_, _>>();
    let mut graph = Vec::new();
    for function in functions {
        let mut edges = Vec::new();
        collect_edges(
            &function.body,
            function.params.iter().map(|p| p.name.as_str()).collect(),
            &names,
            &mut edges,
            worker_selections,
            budget,
            0,
        )?;
        graph.push(edges);
    }
    for (root, function) in functions.iter().enumerate() {
        let initial = usize::from(function.signature_origin == SignatureOrigin::Specialized);
        let mut frames = vec![DepthFrame {
            id: root,
            next: 0,
            depth: initial,
        }];
        let mut active = BTreeSet::from([root]);
        while !frames.is_empty() {
            budget.work(1, function.span)?;
            let frame = frames.last_mut().unwrap();
            if frame.next == graph[frame.id].len() {
                let id = frame.id;
                frames.pop();
                active.remove(&id);
                continue;
            }
            let edge = &graph[frame.id][frame.next];
            frame.next += 1;
            let target = edge.target as usize;
            if active.contains(&target) {
                continue;
            }
            let depth = frame.depth
                + usize::from(functions[target].signature_origin == SignatureOrigin::Specialized);
            if depth > budget.limits.max_depth {
                return Err(fail(
                    "G900",
                    "generic instantiation depth budget exhausted",
                    edge.span,
                ));
            }
            budget.bytes(64, edge.span)?;
            active.insert(target);
            frames.push(DepthFrame {
                id: target,
                next: 0,
                depth,
            });
        }
    }
    Ok(())
}

fn encoded_text(out: &mut Vec<u8>, text: &str, budget: &mut Budget) -> Result<(), Diagnostic> {
    budget.bytes(
        text.len()
            .checked_add(8)
            .ok_or_else(|| fail("G900", "source identity length overflow", Span::default()))?,
        Span::default(),
    )?;
    out.extend_from_slice(&(text.len() as u64).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn bind_constructor_instances(
    identity: &mut SourceIdentity,
    catalogue: &crate::constructors::Catalogue,
    context: &crate::type_context::TypeContext,
    budget: &mut Budget,
) -> Result<(), Diagnostic> {
    use sha2::{Digest, Sha256};
    // The v1 ground hash already binds the defining unit/declaration, ordered
    // arguments and complete substituted fields. Sorting those fixed hashes
    // avoids persisting table-local indices or expanding expression DAGs.
    let count = catalogue.instances.len();
    budget.bytes(
        count.checked_mul(32).ok_or_else(|| {
            fail(
                "G900",
                "constructor identity size overflow",
                Span::default(),
            )
        })?,
        Span::default(),
    )?;
    budget.work(
        count.saturating_mul((usize::BITS - count.max(1).leading_zeros()) as usize + 1),
        Span::default(),
    )?;
    let mut hashes = Vec::with_capacity(count);
    for instance in &catalogue.instances {
        hashes.push(
            context
                .hash_of(instance.ty)
                .map_err(|e| crate::check::type_context_error(e, Span::default()))?,
        );
    }
    hashes.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(b"khan-data-constructor-source-identity\0v1\0");
    hasher.update((identity.semantic_sha256.len() as u64).to_le_bytes());
    hasher.update(identity.semantic_sha256.as_bytes());
    hasher.update((hashes.len() as u64).to_le_bytes());
    for hash in hashes {
        hasher.update(hash);
    }
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(64);
    budget.bytes(64, Span::default())?;
    use std::fmt::Write;
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("String write cannot fail");
    }
    identity.semantic_sha256 = encoded;
    Ok(())
}
fn capture_identity(
    source: &ast::SourceProgram,
    input: SourceInput<'_>,
    budget: &mut Budget,
) -> Result<(String, SourceIdentity), Diagnostic> {
    match input {
        SourceInput::Standalone(text) => {
            let digest = crate::digest::sha256_hex(text.as_bytes());
            let semantic_sha256 = if source.profile.is_cpu() {
                use sha2::{Digest, Sha256};
                budget.bytes(64, Span::default())?;
                let mut hasher = Sha256::new();
                hasher.update(b"khan-cpu-concurrency-v1");
                hasher.update([0]);
                hasher.update((text.len() as u64).to_be_bytes());
                hasher.update(text.as_bytes());
                crate::digest::hex(&hasher.finalize())
            } else {
                digest.clone()
            };
            // A standalone CPU unit has exactly one implicit source; its declaration
            // origins are its own ordered declarations, so worker records bind to them.
            let mut declarations = Vec::new();
            if source.profile.is_cpu() {
                budget.bytes(
                    source.declarations.len().saturating_mul(128),
                    Span::default(),
                )?;
                for (local_ordinal, declaration) in source.declarations.iter().enumerate() {
                    let (name, span) = match declaration {
                        Declaration::Function(function) => (&function.name, function.span),
                        Declaration::GenericWord(word) => (&word.name, word.span),
                    };
                    declarations.push(DeclarationOrigin {
                        resolved_name: name.clone(),
                        source_id: String::from("<standalone>"),
                        original_name: name.clone(),
                        local_ordinal,
                        local_span: span,
                        virtual_span: span,
                    });
                }
            }
            Ok((
                digest,
                SourceIdentity {
                    kind: SourceIdentityKind::Standalone,
                    semantic_sha256,
                    root_id: None,
                    units: Vec::new(),
                    declarations,
                },
            ))
        }
        SourceInput::Modules(context) => {
            if !matches!(
                context.profile,
                LanguageProfile::AnnotatedGenericsExperiment0
                    | LanguageProfile::DataTypesExperiment0
                    | crate::check::LanguageProfile::ActiveVariantsExperiment0
                    | crate::check::LanguageProfile::TextVariantsExperiment0
                    | LanguageProfile::TextBytesExperiment0
                    | LanguageProfile::TextViewsExperiment0
                    | LanguageProfile::TextViewsVariantsExperiment0
                    | LanguageProfile::ReturnedLoansExperiment0
                    | LanguageProfile::SharedOwnershipExperiment0
                    | LanguageProfile::CpuConcurrencyExperiment0
            ) || context.profile != source.profile
                || context.sources.is_empty()
                || context.sources.len() > 64
                || context.sources.len() != context.origins.len()
                || context.declarations.len() != source.declarations.len()
            {
                return Err(fail(
                    "G001",
                    "inconsistent module source identity context",
                    Span::default(),
                ));
            }
            let root = context
                .sources
                .iter()
                .find(|unit| unit.id == context.root_id)
                .ok_or_else(|| fail("G001", "missing identity root source", Span::default()))?;
            budget.bytes(context.root_id.len() + 128, Span::default())?;
            let root_hash = crate::digest::sha256_hex(root.text.as_bytes());
            let mut encoded = Vec::new();
            encoded_text(
                &mut encoded,
                if context.profile.is_cpu() {
                    "khan-cpu-concurrency-v1"
                } else if context.profile.is_data() {
                    "khan-data-module-source-identity-v2"
                } else {
                    "khan-module-source-identity-v1"
                },
                budget,
            )?;
            encoded_text(&mut encoded, context.root_id, budget)?;
            encoded_text(&mut encoded, context.profile.name(), budget)?;
            budget.bytes(context.sources.len() * 16, Span::default())?;
            let mut ordered = context.sources.iter().collect::<Vec<_>>();
            ordered.sort_by(|a, b| a.id.cmp(&b.id));
            encoded.extend_from_slice(&(ordered.len() as u64).to_be_bytes());
            let mut units = Vec::new();
            let mut expected_offset = 1usize;
            let mut previous = None;
            for unit in ordered {
                if previous == Some(unit.id.as_str()) {
                    return Err(fail(
                        "G001",
                        "duplicate source identity unit",
                        Span::default(),
                    ));
                }
                previous = Some(unit.id.as_str());
                let origin = context
                    .origins
                    .iter()
                    .find(|origin| origin.id == unit.id)
                    .ok_or_else(|| {
                        fail("G001", "missing source virtual extent", Span::default())
                    })?;
                if origin.name != unit.name
                    || origin.text != unit.text
                    || origin.virtual_span.start != expected_offset
                    || origin
                        .virtual_span
                        .end
                        .checked_sub(origin.virtual_span.start)
                        != Some(unit.text.len())
                {
                    return Err(fail(
                        "G001",
                        "source identity extent does not match original bytes",
                        Span::default(),
                    ));
                }
                expected_offset = origin.virtual_span.end.checked_add(1).ok_or_else(|| {
                    fail("G900", "source identity extent overflow", Span::default())
                })?;
                budget.bytes(unit.id.len() + unit.name.len() + 128, Span::default())?;
                let digest = crate::digest::sha256_hex(unit.text.as_bytes());
                encoded_text(&mut encoded, &unit.id, budget)?;
                encoded_text(&mut encoded, &unit.name, budget)?;
                encoded_text(&mut encoded, &digest, budget)?;
                budget.bytes(16, Span::default())?;
                encoded.extend_from_slice(&(origin.virtual_span.start as u64).to_be_bytes());
                encoded.extend_from_slice(&(origin.virtual_span.end as u64).to_be_bytes());
                encoded.extend_from_slice(&(unit.imports.len() as u64).to_be_bytes());
                let mut routes = Vec::new();
                for (path, target) in &unit.imports {
                    budget.bytes(path.len() + target.len() + 64, Span::default())?;
                    encoded_text(&mut encoded, path, budget)?;
                    encoded_text(&mut encoded, target, budget)?;
                    routes.push((path.clone(), target.clone()));
                }
                units.push(SourceUnitIdentity {
                    id: unit.id.clone(),
                    name: unit.name.clone(),
                    source_sha256: digest,
                    virtual_span: origin.virtual_span,
                    routes,
                });
            }
            let mut declarations = Vec::new();
            let mut used = BTreeSet::new();
            budget.bytes(8, Span::default())?;
            encoded.extend_from_slice(&(context.declarations.len() as u64).to_be_bytes());
            for (declaration, origin) in source.declarations.iter().zip(context.declarations) {
                let (name, span) = match declaration {
                    Declaration::Function(f) => (&f.name, f.span),
                    Declaration::GenericWord(w) => (&w.name, w.span),
                };
                let unit = units
                    .iter()
                    .find(|unit| unit.id == origin.source_id)
                    .ok_or_else(|| fail("G001", "declaration identity source missing", span))?;
                if name != &origin.resolved_name
                    || span != origin.virtual_span
                    || origin.local_span.start > origin.local_span.end
                    || origin.local_span.end > unit.virtual_span.end - unit.virtual_span.start
                    || origin
                        .virtual_span
                        .start
                        .checked_sub(unit.virtual_span.start)
                        != Some(origin.local_span.start)
                    || origin.virtual_span.end.checked_sub(unit.virtual_span.start)
                        != Some(origin.local_span.end)
                    || !used.insert((origin.source_id.as_str(), origin.local_ordinal))
                {
                    return Err(fail(
                        "G001",
                        "declaration identity does not match resolved source",
                        span,
                    ));
                }
                budget.bytes(
                    origin.resolved_name.len()
                        + origin.source_id.len()
                        + origin.original_name.len()
                        + 96,
                    span,
                )?;
                encoded_text(&mut encoded, &origin.resolved_name, budget)?;
                encoded_text(&mut encoded, &origin.source_id, budget)?;
                encoded_text(&mut encoded, &origin.original_name, budget)?;
                encoded.extend_from_slice(&(origin.local_ordinal as u64).to_be_bytes());
                encoded.extend_from_slice(&(origin.local_span.start as u64).to_be_bytes());
                encoded.extend_from_slice(&(origin.local_span.end as u64).to_be_bytes());
                declarations.push(origin.clone());
            }
            if context.profile.is_data() || context.profile.is_cpu() {
                if context.constructor_origins.len() != source.constructors.declarations.len() {
                    return Err(fail(
                        "G001",
                        "module constructor origin count mismatch",
                        Span::default(),
                    ));
                }
                // Arity-zero origins remain bound by the existing ground-origin
                // records below. Generic headers have a distinct ordinal space;
                // they never become fabricated ground declaration origins.
                let generic_count = source
                    .constructors
                    .declarations
                    .iter()
                    .filter(|d| !d.binders.is_empty())
                    .count();
                budget.bytes(8, Span::default())?;
                encoded.extend_from_slice(&(generic_count as u64).to_be_bytes());
                for (index, (declaration, origin)) in source
                    .constructors
                    .declarations
                    .iter()
                    .zip(context.constructor_origins)
                    .enumerate()
                {
                    budget.work(
                        declaration.fields.len() + declaration.binders.len() + 1,
                        origin.virtual_span,
                    )?;
                    let unit = units
                        .iter()
                        .find(|unit| unit.id == origin.source_id)
                        .ok_or_else(|| {
                            fail(
                                "G001",
                                "constructor source identity missing",
                                origin.virtual_span,
                            )
                        })?;
                    if origin.constructor != index
                        || declaration.name != origin.original_name
                        || declaration.span != origin.local_span
                        || origin
                            .virtual_span
                            .start
                            .checked_sub(unit.virtual_span.start)
                            != Some(origin.local_span.start)
                        || origin.virtual_span.end.checked_sub(unit.virtual_span.start)
                            != Some(origin.local_span.end)
                        || origin.local_span.start > origin.local_span.end
                        || origin.local_span.end > unit.virtual_span.end - unit.virtual_span.start
                    {
                        return Err(fail(
                            "G001",
                            "constructor origin does not match defining unit",
                            origin.virtual_span,
                        ));
                    }
                    if declaration.binders.is_empty() {
                        continue;
                    }
                    for text in [
                        &origin.source_id,
                        &origin.original_name,
                        &origin.resolved_name,
                    ] {
                        encoded_text(&mut encoded, text, budget)?;
                    }
                    budget.bytes(33 + declaration.binders.len() * 17, origin.virtual_span)?;
                    encoded.extend_from_slice(&(origin.local_ordinal as u64).to_be_bytes());
                    encoded.extend_from_slice(&(origin.local_span.start as u64).to_be_bytes());
                    encoded.extend_from_slice(&(origin.local_span.end as u64).to_be_bytes());
                    encoded.push(u8::from(declaration.public));
                    encoded.extend_from_slice(&(declaration.binders.len() as u64).to_be_bytes());
                    for binder in &declaration.binders {
                        encoded_text(&mut encoded, &binder.name, budget)?;
                        encoded.push(if context.profile.is_shared() || context.profile.is_cpu() {
                            binder.bounds.bits()
                        } else {
                            match binder.bounds.legacy_constraint() {
                                Some(TypeConstraint::Copy) => 0,
                                Some(TypeConstraint::Numeric) => 1,
                                Some(TypeConstraint::Integer) => 2,
                                _ => {
                                    return Err(fail(
                                        "G001",
                                        "unsupported executable bound set",
                                        binder.span,
                                    ));
                                }
                            }
                        });
                        encoded.extend_from_slice(&(binder.span.start as u64).to_be_bytes());
                        encoded.extend_from_slice(&(binder.span.end as u64).to_be_bytes());
                    }
                }
                let types = crate::type_context::TypeContext::validate(
                    &source.types,
                    &crate::type_context::TypeContextLimits::default(),
                )
                .map_err(|e| crate::check::type_context_error(e, Span::default()))?;
                if source.type_origins.len() != context.type_origins.len() {
                    return Err(fail(
                        "G001",
                        "module type origin count mismatch",
                        Span::default(),
                    ));
                }
                budget.bytes(8, Span::default())?;
                encoded.extend_from_slice(&(context.type_origins.len() as u64).to_be_bytes());
                for (ast_origin, origin) in source.type_origins.iter().zip(context.type_origins) {
                    if ast_origin.name != origin.original_name
                        || ast_origin.ty != origin.ty
                        || ast_origin.span != origin.virtual_span
                    {
                        return Err(fail(
                            "G001",
                            "module type origin mismatch",
                            origin.virtual_span,
                        ));
                    }
                    for text in [
                        &origin.source_id,
                        &origin.original_name,
                        &origin.resolved_name,
                    ] {
                        encoded_text(&mut encoded, text, budget)?;
                    }
                    budget.bytes(65 + origin.field_public.len(), origin.virtual_span)?;
                    encoded.extend_from_slice(&(origin.local_ordinal as u64).to_be_bytes());
                    encoded.extend_from_slice(&(origin.local_span.start as u64).to_be_bytes());
                    encoded.extend_from_slice(&(origin.local_span.end as u64).to_be_bytes());
                    encoded.extend_from_slice(
                        &types.hash_of(origin.ty).map_err(|e| {
                            crate::check::type_context_error(e, origin.virtual_span)
                        })?,
                    );
                    encoded.push(u8::from(origin.public));
                    encoded.extend_from_slice(&(origin.field_public.len() as u64).to_be_bytes());
                    encoded.extend(origin.field_public.iter().map(|p| u8::from(*p)));
                }
            }
            let semantic_sha256 = crate::digest::sha256_hex(&encoded);
            Ok((
                root_hash,
                SourceIdentity {
                    kind: SourceIdentityKind::ModuleGraph,
                    semantic_sha256,
                    root_id: Some(context.root_id.into()),
                    units,
                    declarations,
                },
            ))
        }
    }
}

#[cfg(test)]
mod returned_path_budget_tests {
    use super::*;
    use crate::ast::{LoanPathStep, ParameterMode, ResultLoan};

    #[test]
    fn returned_path_copy_budget_charges_actual_tagged_storage() {
        let modes = [ParameterMode::In];
        let loans = [Some(ResultLoan {
            input: 0,
            path: vec![LoanPathStep::RecordField(0), LoanPathStep::RecordField(1)],
            mode: ParameterMode::In,
        })];
        let bytes = std::mem::size_of_val(&modes)
            + std::mem::size_of_val(&loans)
            + 2 * std::mem::size_of::<LoanPathStep>();
        for cap in [bytes - 1, bytes] {
            let mut budget = Budget::new(&GenericLimits {
                max_metadata_bytes: cap,
                ..GenericLimits::default()
            })
            .unwrap();
            let result = budget.loans(&modes, &loans, Span::default());
            if cap == bytes {
                result.unwrap();
                assert_eq!(budget.usage.metadata_bytes, bytes);
            } else {
                assert_eq!(result.unwrap_err().code, "G900");
            }
        }
    }
}

#[cfg(test)]
mod cpu_worker_interface_tests {
    use super::*;

    fn validate(text: &str) -> Result<(), Diagnostic> {
        let limits = Limits::default();
        let tokens = crate::lexer::lex(text, &limits)?;
        let source = crate::parser::parse_source(
            &tokens,
            &limits,
            LanguageProfile::CpuConcurrencyExperiment0,
        )?;
        let mut budget = Budget::new(&GenericLimits::default())?;
        validate_worker_interface_dependencies(&source, &mut budget)
    }

    #[test]
    fn worker_interface_cycles_reject_without_rejecting_finite_body_recursion() {
        for text in [
            "fn worker(take h Task[worker []]) effects []{}",
            "fn first(take h Task[second []]) effects []{} fn second(take h TaskOutcome[first []]) effects []{}",
            "word first generic [T] where [T Transfer] [take Task[second [T]] --] effects []{} word second generic [T] where [T Transfer] [take Task[first [T]] --] effects []{}",
        ] {
            assert_eq!(validate(text).unwrap_err().code, "CPU002");
        }
        validate("fn worker(n i64)->i64 effects []{n worker} fn main(take h Task[worker []]) effects []{h drop}").unwrap();
    }

    #[test]
    fn worker_selection_requires_explicit_interface_effects_and_arity() {
        for text in [
            "word worker infer effects []{} fn main(take h Task[worker []]) effects []{}",
            "fn worker(){} fn main(take h Task[worker []]) effects []{}",
            "fn worker() effects []{} fn main(take h Task[worker [i64]]) effects []{}",
            "word worker generic [T] where [T Transfer] [--] effects []{} fn main(take h Task[worker []]) effects []{}",
        ] {
            assert_eq!(validate(text).unwrap_err().code, "CPU001");
        }
    }

    #[test]
    fn unused_omitted_cpu_template_nodes_cannot_enter_old_profiles() {
        let limits = Limits::default();
        let tokens = crate::lexer::lex(
            "word unused generic [T] where [T Copy] [--] effects []{trap}",
            &limits,
        )
        .unwrap();
        let mut source = crate::parser::parse_source(
            &tokens,
            &limits,
            LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        let Declaration::GenericWord(word) = &mut source.declarations[0] else {
            panic!()
        };
        word.body.push(Node {
            kind: NodeKind::Cpu(ast::CpuOperation::Join),
            span: word.span,
        });
        let mut budget = Budget::new(&GenericLimits::default()).unwrap();
        assert_eq!(
            validate_worker_interface_dependencies(&source, &mut budget)
                .unwrap_err()
                .code,
            "CPU001"
        );
    }
}
