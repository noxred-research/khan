//! Bounded source and concrete-IR execution-effect summaries; no execution authority.
use crate::check::cpu_source_semantics::WorkerInstances;
use crate::{
    ast::{self, FunctionKind, InterfaceSort, NodeKind, Type},
    kir,
    source::{Diagnostic, Span},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Effect {
    Allocation,
    Trap,
    NonterminationPossible,
    HostIo,
    DeviceLaunch,
    UnsafeContract,
}
impl Effect {
    pub const ALL: [Self; 6] = [
        Self::Allocation,
        Self::Trap,
        Self::NonterminationPossible,
        Self::HostIo,
        Self::DeviceLaunch,
        Self::UnsafeContract,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Allocation => "allocation",
            Self::Trap => "trap",
            Self::NonterminationPossible => "nontermination-possible",
            Self::HostIo => "host-io",
            Self::DeviceLaunch => "device-launch",
            Self::UnsafeContract => "unsafe-contract",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectSet(u8);
impl EffectSet {
    pub const fn empty() -> Self {
        Self(0)
    }
    pub const fn all() -> Self {
        Self(63)
    }
    pub const fn singleton(effect: Effect) -> Self {
        Self(1 << effect as u8)
    }
    pub fn insert(&mut self, effect: Effect) {
        self.0 |= 1 << effect as u8;
    }
    pub fn contains(self, effect: Effect) -> bool {
        self.0 & (1 << effect as u8) != 0
    }
    pub fn is_subset(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub fn iter(self) -> impl Iterator<Item = Effect> {
        Effect::ALL.into_iter().filter(move |e| self.contains(*e))
    }
}

pub(crate) fn shared_effects(
    operation: ast::SharedOperation,
    family: crate::type_context::SharedHandleFamily,
) -> EffectSet {
    use ast::SharedOperation::*;
    let mut effects = EffectSet::empty();
    if operation == New {
        effects.insert(Effect::Allocation);
        effects.insert(Effect::Trap);
    }
    if matches!(operation, Retain | Downgrade) {
        effects.insert(Effect::Trap);
        if matches!(
            family,
            crate::type_context::SharedHandleFamily::AtomicStrong
                | crate::type_context::SharedHandleFamily::AtomicWeak
        ) {
            effects.insert(Effect::NonterminationPossible);
        }
    }
    // Admitted built-in payload destruction and nested releases allocate no
    // storage, block nowhere and never unwind. Their conservative D(T) is empty.
    effects
}

pub(crate) fn shared_match_effects(
    operation: ast::SharedMatchOperation,
    family: crate::type_context::SharedHandleFamily,
) -> EffectSet {
    if operation == ast::SharedMatchOperation::Upgrade {
        shared_effects(ast::SharedOperation::Retain, family)
    } else {
        EffectSet::empty()
    }
}

/// Conservative numeric CPU effects across every admitted lowering route.
/// The caller independently checks scalar kinds and immutable order operands.
pub(crate) fn cpu_atomic_effects(operation: ast::CpuAtomicOperation) -> EffectSet {
    use ast::CpuAtomicOperation::*;
    match operation {
        New => EffectSet::singleton(Effect::Allocation).union(EffectSet::singleton(Effect::Trap)),
        FetchDiv | FetchRem | FetchShl | FetchShr => {
            EffectSet::singleton(Effect::NonterminationPossible)
                .union(EffectSet::singleton(Effect::Trap))
        }
        FetchMul | FetchNeg => EffectSet::singleton(Effect::NonterminationPossible),
        Load | Store | Exchange | CompareExchange | CompareExchangeWeak | FetchAdd | FetchSub
        | FetchAnd | FetchOr | FetchXor | FetchNot => EffectSet::empty(),
    }
}

pub(crate) fn cpu_source_direct_effects(operation: &ast::CpuOperation) -> EffectSet {
    use ast::{CpuChannelOperation as ChannelOperation, CpuOperation::*};
    match operation {
        Scope { .. } => EffectSet::singleton(Effect::Allocation)
            .union(EffectSet::singleton(Effect::Trap))
            .union(EffectSet::singleton(Effect::NonterminationPossible)),
        Spawn { .. }
        | ChannelNew { .. }
        | Channel {
            operation: ChannelOperation::SenderFork,
            ..
        } => EffectSet::singleton(Effect::Allocation).union(EffectSet::singleton(Effect::Trap)),
        Join | WaitCancelled => EffectSet::singleton(Effect::NonterminationPossible),
        Channel {
            operation: ChannelOperation::Send | ChannelOperation::Receive,
            ..
        } => EffectSet::singleton(Effect::Trap)
            .union(EffectSet::singleton(Effect::NonterminationPossible)),
        Channel {
            operation:
                ChannelOperation::TrySend
                | ChannelOperation::TryReceive
                | ChannelOperation::SenderClose
                | ChannelOperation::ReceiverClose,
            ..
        }
        | ErrorPropagate => EffectSet::singleton(Effect::Trap),
        Atomic { operation, .. } => cpu_atomic_effects(*operation),
        Match { .. } | Cancel { .. } | CancelCurrent | Cancelled => EffectSet::empty(),
    }
}
#[derive(Clone, Debug)]
pub struct EffectLimits {
    pub max_functions: usize,
    pub max_steps: usize,
    pub max_depth: usize,
    pub max_stack: usize,
}
impl Default for EffectLimits {
    fn default() -> Self {
        Self {
            max_functions: 4096,
            max_steps: 1_000_000,
            max_depth: 128,
            max_stack: 65_536,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionEffects {
    pub body: EffectSet,
    pub interface: EffectSet,
    pub declared: Option<EffectSet>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectReport {
    pub functions: BTreeMap<String, FunctionEffects>,
    pub analysis_steps: usize,
}
struct Work<'a> {
    limits: &'a EffectLimits,
    steps: usize,
}
impl<'a> Work<'a> {
    fn new(limits: &'a EffectLimits) -> Result<Self, Diagnostic> {
        if limits.max_functions == 0
            || limits.max_functions > 4096
            || limits.max_steps == 0
            || limits.max_steps > 100_000_000
            || limits.max_depth == 0
            || limits.max_depth > 128
            || limits.max_stack == 0
            || limits.max_stack > 65_536
        {
            return Err(err(
                "EF900",
                "invalid effect-analysis limits",
                Span::default(),
            ));
        }
        Ok(Self { limits, steps: 0 })
    }
    fn tick(&mut self, span: Span) -> Result<(), Diagnostic> {
        self.charge(1, span)
    }
    fn charge(&mut self, count: usize, span: Span) -> Result<(), Diagnostic> {
        if count > self.limits.max_steps.saturating_sub(self.steps) {
            return Err(err("EF900", "effect-analysis work exhausted", span));
        }
        self.steps += count;
        Ok(())
    }
}
fn err(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}
fn bad(span: Span) -> Diagnostic {
    err("EF001", "invalid concrete effect-analysis input", span)
}
#[derive(Clone)]
struct Local {
    direct: EffectSet,
    calls: BTreeSet<String>,
    declared: Option<EffectSet>,
    span: Span,
}
fn cast_effect(input: InterfaceSort, output: InterfaceSort) -> EffectSet {
    if matches!(
        (input, output),
        (InterfaceSort::Data(input), InterfaceSort::Data(output))
            if (output == Type::I32 && input != Type::I32)
                || (output == Type::I64 && matches!(input, Type::F32 | Type::F64))
                || (output == Type::F32 && input == Type::F64)
    ) {
        EffectSet::singleton(Effect::Trap)
    } else {
        EffectSet::empty()
    }
}
fn binary_effect(op: kir::BinaryOp, input: InterfaceSort) -> EffectSet {
    if matches!(
        op,
        kir::BinaryOp::Div | kir::BinaryOp::Rem | kir::BinaryOp::Shl | kir::BinaryOp::Shr
    ) && matches!(input, InterfaceSort::Data(ty) if ty.is_integer())
    {
        EffectSet::singleton(Effect::Trap)
    } else {
        EffectSet::empty()
    }
}
// Iterative Kosaraju: cycles are structural, never inferred from runtime fuel.
fn cyclic_nodes(edges: &[Vec<usize>], work: &mut Work<'_>) -> Result<BTreeSet<usize>, Diagnostic> {
    let mut reverse = vec![Vec::new(); edges.len()];
    for (from, targets) in edges.iter().enumerate() {
        work.tick(Span::default())?;
        for &to in targets {
            work.tick(Span::default())?;
            if to >= edges.len() {
                return Err(bad(Span::default()));
            }
            reverse[to].push(from);
        }
    }
    let mut seen = vec![false; edges.len()];
    let mut order = Vec::new();
    for start in 0..edges.len() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut pending = vec![(start, 0)];
        while let Some((node, next)) = pending.last_mut() {
            work.tick(Span::default())?;
            if *next == edges[*node].len() {
                order.push(*node);
                pending.pop();
            } else {
                let target = edges[*node][*next];
                *next += 1;
                if !seen[target] {
                    seen[target] = true;
                    pending.push((target, 0));
                }
            }
        }
    }
    seen.fill(false);
    let mut cyclic = BTreeSet::new();
    for start in order.into_iter().rev() {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut pending = vec![start];
        let mut component = Vec::new();
        while let Some(node) = pending.pop() {
            work.tick(Span::default())?;
            component.push(node);
            for &target in &reverse[node] {
                work.tick(Span::default())?;
                if !seen[target] {
                    seen[target] = true;
                    pending.push(target);
                }
            }
        }
        if component.len() > 1 || edges[start].contains(&start) {
            cyclic.extend(component);
        }
    }
    Ok(cyclic)
}
fn finish(
    mut locals: BTreeMap<String, Local>,
    work: &mut Work<'_>,
) -> Result<EffectReport, Diagnostic> {
    // Two owned name copies follow: the ordered names and reverse lookup.
    for name in locals.keys() {
        work.charge(2 * (1 + name.len()), Span::default())?;
    }
    let names: Vec<_> = locals.keys().cloned().collect();
    let index: BTreeMap<_, _> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    let mut edges = vec![Vec::new(); names.len()];
    let mut reverse = vec![Vec::new(); names.len()];
    for (i, name) in names.iter().enumerate() {
        for callee in &locals[name].calls {
            work.tick(locals[name].span)?;
            let j = *index.get(callee).ok_or_else(|| bad(locals[name].span))?;
            edges[i].push(j);
            reverse[j].push(i);
        }
    }
    for i in cyclic_nodes(&edges, work)? {
        locals
            .get_mut(&names[i])
            .unwrap()
            .direct
            .insert(Effect::NonterminationPossible);
    }
    let mut body: Vec<_> = names.iter().map(|n| locals[n].direct).collect();
    let mut interface: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, n)| locals[n].declared.unwrap_or(body[i]))
        .collect();
    let mut pending: VecDeque<_> = (0..names.len()).collect();
    let mut queued = vec![true; names.len()];
    while let Some(i) = pending.pop_front() {
        queued[i] = false;
        work.tick(locals[&names[i]].span)?;
        let mut computed = locals[&names[i]].direct;
        for &j in &edges[i] {
            work.tick(locals[&names[i]].span)?;
            computed = computed.union(interface[j]);
        }
        body[i] = computed;
        let published = locals[&names[i]].declared.unwrap_or(computed);
        if published != interface[i] {
            interface[i] = published;
            for &caller in &reverse[i] {
                work.tick(Span::default())?;
                if !queued[caller] {
                    queued[caller] = true;
                    pending.push_back(caller);
                }
            }
        }
    }
    let mut functions = BTreeMap::new();
    for (i, name) in names.into_iter().enumerate() {
        let local = &locals[&name];
        if !body[i].is_subset(interface[i]) {
            return Err(err(
                "EF002",
                format!("{name} body effects exceed its declared upper bound"),
                local.span,
            ));
        }
        functions.insert(
            name,
            FunctionEffects {
                body: body[i],
                interface: interface[i],
                declared: local.declared,
            },
        );
    }
    Ok(EffectReport {
        functions,
        analysis_steps: work.steps,
    })
}

/// Analyze a concrete elaborated AST after normal type/name/ownership checking.
/// This is not a replacement type checker and grants no execution certificate.
pub fn analyze_source(
    program: &ast::Program,
    limits: &EffectLimits,
) -> Result<EffectReport, Diagnostic> {
    analyze_source_inner(program, limits, false, None)
}
pub(crate) fn analyze_shared_source(
    program: &ast::Program,
    limits: &EffectLimits,
) -> Result<EffectReport, Diagnostic> {
    analyze_source_inner(program, limits, true, None)
}
pub(crate) fn analyze_cpu_source(
    program: &ast::Program,
    limits: &EffectLimits,
    instances: &WorkerInstances,
) -> Result<EffectReport, Diagnostic> {
    instances.validate_tables(&program.types, &program.controls, Span::default())?;
    analyze_source_inner(program, limits, true, Some(instances))
}
fn analyze_source_inner(
    program: &ast::Program,
    limits: &EffectLimits,
    shared: bool,
    instances: Option<&WorkerInstances>,
) -> Result<EffectReport, Diagnostic> {
    let mut work = Work::new(limits)?;
    let context = crate::type_context::TypeContext::validate(
        &program.types,
        &crate::type_context::TypeContextLimits::default(),
    )
    .map_err(|e| crate::check::type_context_error(e, Span::default()))?;
    if !shared && context.has_shared_descriptors() {
        return Err(err(
            "EF003",
            "shared descriptors are unsupported in source effect analysis, including unused entries",
            Span::default(),
        ));
    }
    if program.functions.len() > limits.max_functions {
        return Err(err(
            "EF900",
            "effect function limit exhausted",
            Span::default(),
        ));
    }
    let mut declarations = BTreeMap::new();
    for f in &program.functions {
        work.charge(1 + f.name.len(), f.span)?;
        if f.inputs.len() > limits.max_stack
            || f.outputs.len() > limits.max_stack
            || f.params.len() > limits.max_stack
        {
            return Err(bad(f.span));
        }
        for parameter in &f.params {
            work.charge(1 + parameter.name.len(), parameter.span)?;
        }
        if declarations.insert(f.name.as_str(), f).is_some() {
            return Err(bad(f.span));
        }
    }
    let environment = SourceEnvironment {
        program,
        declarations: &declarations,
        types: &context,
        shared,
        instances,
    };
    let mut locals = BTreeMap::new();
    for f in &program.functions {
        if f.kind == FunctionKind::ExternC {
            if f.declared_effects
                .is_some_and(|set| set != EffectSet::all())
            {
                return Err(err(
                    "EF002",
                    "unknown C contract requires all six effects",
                    f.span,
                ));
            }
            continue;
        }
        let mut local = Local {
            direct: EffectSet::empty(),
            calls: BTreeSet::new(),
            declared: f.declared_effects,
            span: f.span,
        };
        let mut stack = if f.kind == FunctionKind::Word {
            f.inputs.clone()
        } else {
            Vec::new()
        };
        let mut bindings: BTreeMap<String, InterfaceSort> =
            f.params.iter().map(|p| (p.name.clone(), p.ty)).collect();
        source_block(
            &f.body,
            &environment,
            &mut stack,
            &mut bindings,
            &mut local,
            &mut work,
            0,
        )?;
        locals.insert(f.name.clone(), local);
    }
    finish(locals, &mut work)
}
struct SourceEnvironment<'a> {
    program: &'a ast::Program,
    declarations: &'a BTreeMap<&'a str, &'a ast::Function>,
    types: &'a crate::type_context::TypeContext,
    shared: bool,
    instances: Option<&'a WorkerInstances>,
}
impl SourceEnvironment<'_> {
    fn rows_equal(
        &self,
        left: &[InterfaceSort],
        right: &[InterfaceSort],
        span: Span,
    ) -> Result<bool, Diagnostic> {
        crate::check::cpu_source_semantics::rows_equal(
            self.program,
            self.instances,
            left,
            right,
            span,
        )
    }
}
// Keep transfer scratch space out of frames retained by nested source blocks.
#[inline(never)]
fn source_block(
    block: &ast::Block,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    // Every node still consumes the same work and operand limits, including
    // control nodes whose live arms are analyzed in separate frames below.
    if depth > work.limits.max_depth {
        return Err(err(
            "EF900",
            "effect source nesting exhausted",
            Span::default(),
        ));
    }
    for node in block {
        work.tick(node.span)?;
        if let NodeKind::Let(name) | NodeKind::Word(name) | NodeKind::ForeignCall(name) = &node.kind
        {
            work.charge(name.len(), node.span)?;
        }
        let continuing = match &node.kind {
            NodeKind::Cpu(_) => source_cpu(node, environment, stack, bindings, local, work, depth)?,
            NodeKind::SharedMatch { .. } => {
                source_shared_match(node, environment, stack, bindings, local, work, depth)?
            }
            NodeKind::VariantMatch { .. } => {
                source_variant_match(node, environment, stack, bindings, local, work, depth)?
            }
            NodeKind::OctetWith { .. } => {
                source_octet_projection(node, environment, stack, bindings, local, work, depth)?
            }
            NodeKind::FieldWith { .. } => {
                source_field_projection(node, environment, stack, bindings, local, work, depth)?
            }
            NodeKind::If { .. } => {
                source_if(node, environment, stack, bindings, local, work, depth)?
            }
            NodeKind::While { .. } => {
                source_while(node, environment, stack, bindings, local, work, depth)?
            }
            _ => source_transfer(node, environment, stack, bindings, local, work)?,
        };
        if !continuing {
            return Ok(false);
        }
        if stack.len() > work.limits.max_stack || bindings.len() > work.limits.max_stack {
            return Err(err("EF900", "effect operand stack exhausted", node.span));
        }
    }
    Ok(true)
}

#[inline(never)]
fn source_transfer(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
) -> Result<bool, Diagnostic> {
    let declarations = environment.declarations;
    let context = environment.types;
    match &node.kind {
        NodeKind::Cpu(_) => unreachable!("CPU source dispatch"),
        NodeKind::SharedOperation {
            operation,
            family,
            payload,
        } => {
            let (input, output) = crate::check::shared_operation_types(
                context, *operation, *family, *payload, node.span,
            )?;
            if let Some(input) = input
                && stack.pop() != Some(InterfaceSort::Data(input))
            {
                return Err(bad(node.span));
            }
            if let Some(output) = output {
                stack.push(InterfaceSort::Data(output));
            }
            local.direct = local.direct.union(shared_effects(*operation, *family));
        }
        NodeKind::VariantNew {
            union_type,
            variant,
        }
        | NodeKind::VariantTest {
            union_type,
            variant,
        }
        | NodeKind::VariantPayload {
            union_type,
            variant,
        } => {
            let payload = context
                .affine_variant_payload_type(*union_type, *variant)
                .map_err(|_| bad(node.span))?;
            let constructing = matches!(node.kind, NodeKind::VariantNew { .. });
            if stack.pop()
                != Some(InterfaceSort::Data(if constructing {
                    payload
                } else {
                    *union_type
                }))
            {
                return Err(bad(node.span));
            }
            stack.push(InterfaceSort::Data(if constructing {
                *union_type
            } else if matches!(node.kind, NodeKind::VariantTest { .. }) {
                Type::Bool
            } else {
                payload
            }));
        }
        NodeKind::GenericCall { .. }
        | NodeKind::RecordNewExpr(_)
        | NodeKind::VariantNewExpr { .. }
        | NodeKind::VariantMatchExpr { .. }
        | NodeKind::RecordGetExpr { .. }
        | NodeKind::FieldActionExpr { .. }
        | NodeKind::FieldBorrowExpr { .. }
        | NodeKind::FieldWithExpr { .. } => {
            return Err(err(
                "EF001",
                "source generic operations require concrete elaboration before effect analysis",
                node.span,
            ));
        }
        NodeKind::Trap => {
            local.direct.insert(Effect::Trap);
            return Ok(false);
        }
        NodeKind::RecordNew(ty) => {
            let crate::type_context::TypeDefinition::Record { fields, .. } =
                context.definition_of(*ty).map_err(|_| bad(node.span))?
            else {
                return Err(bad(node.span));
            };
            work.charge(fields.len(), node.span)?;
            for field in fields.iter().rev() {
                if stack.pop()
                    != Some(InterfaceSort::Data(
                        context.ground_type(field.ty).map_err(|_| bad(node.span))?,
                    ))
                {
                    return Err(bad(node.span));
                }
            }
            stack.push(InterfaceSort::Data(*ty));
        }
        NodeKind::FieldAction {
            record_type,
            field,
            action,
        } => {
            let crate::type_context::TypeDefinition::Record { fields, .. } = context
                .definition_of(*record_type)
                .map_err(|_| bad(node.span))?
            else {
                return Err(bad(node.span));
            };
            let ty = context
                .ground_type(fields.get(*field).ok_or_else(|| bad(node.span))?.ty)
                .map_err(|_| bad(node.span))?;
            if stack.pop() != Some(InterfaceSort::Data(*record_type)) {
                return Err(bad(node.span));
            }
            if *action == crate::ast::FieldAction::Take {
                stack.push(InterfaceSort::Data(ty));
            } else if stack.pop() != Some(InterfaceSort::Data(ty)) {
                return Err(bad(node.span));
            }
        }
        NodeKind::FieldBorrow {
            record_type, field, ..
        } => {
            let crate::type_context::TypeDefinition::Record { fields, .. } = context
                .definition_of(*record_type)
                .map_err(|_| bad(node.span))?
            else {
                return Err(bad(node.span));
            };
            let ty = context
                .ground_type(fields.get(*field).ok_or_else(|| bad(node.span))?.ty)
                .map_err(|_| bad(node.span))?;
            if stack.pop() != Some(InterfaceSort::Data(*record_type)) {
                return Err(bad(node.span));
            }
            stack.push(InterfaceSort::Data(ty));
        }
        NodeKind::RecordGet { record_type, field } => {
            let crate::type_context::TypeDefinition::Record { fields, .. } = context
                .definition_of(*record_type)
                .map_err(|_| bad(node.span))?
            else {
                return Err(bad(node.span));
            };
            let field = fields.get(*field).ok_or_else(|| bad(node.span))?;
            if stack.pop() != Some(InterfaceSort::Data(*record_type)) {
                return Err(bad(node.span));
            }
            stack.push(InterfaceSort::Data(
                context.ground_type(field.ty).map_err(|_| bad(node.span))?,
            ));
        }
        NodeKind::OctetLiteral { ty, .. } => {
            stack.push(InterfaceSort::Data(*ty));
            local.direct = local
                .direct
                .union(EffectSet::singleton(Effect::Allocation))
                .union(EffectSet::singleton(Effect::Trap));
        }
        NodeKind::OctetOperation(op) => {
            for _ in 0..op.indices() {
                if stack.pop() != Some(InterfaceSort::Data(Type::I64)) {
                    return Err(bad(node.span));
                }
            }
            let input =
                crate::check::data_sort(stack.pop().ok_or_else(|| bad(node.span))?, node.span)?;
            if !crate::check::source_octet_matches(
                context,
                input,
                op.text_input(),
                environment.shared,
            ) {
                return Err(bad(node.span));
            }
            if let Some(ty) = crate::check::source_octet_output(context, *op, environment.shared)? {
                stack.push(InterfaceSort::Data(ty));
            }
            local.direct = local.direct.union(op.effects());
        }
        NodeKind::Push(value) => stack.push(InterfaceSort::Data(value.ty())),
        NodeKind::Let(name) => {
            bindings.insert(name.clone(), stack.pop().ok_or_else(|| bad(node.span))?);
        }
        NodeKind::ForeignCall(name) => {
            let f = declarations
                .get(name.as_str())
                .ok_or_else(|| bad(node.span))?;
            if f.kind != FunctionKind::ExternC {
                return Err(bad(node.span));
            }
            work.charge(f.inputs.len() + f.outputs.len(), node.span)?;
            source_call(f, environment, stack, node.span)?;
            local.direct = EffectSet::all();
        }
        NodeKind::Word(name) => {
            if let Some(ty) = bindings.get(name) {
                stack.push(*ty);
            } else if let Some(f) = declarations.get(name.as_str()) {
                if f.kind == FunctionKind::ExternC {
                    return Err(bad(node.span));
                }
                work.charge(f.inputs.len() + f.outputs.len(), node.span)?;
                source_call(f, environment, stack, node.span)?;
                local.calls.insert(name.clone());
            } else {
                let input = stack.last().copied();
                work.charge(context.len(), node.span)?;
                crate::check::builtin_with_context(
                    name,
                    stack,
                    node.span,
                    context,
                    environment.shared,
                )?;
                let effect = primitive_sort_effect(name, input).ok_or_else(|| {
                    err(
                        "EF001",
                        "primitive has no reviewed effect classification",
                        node.span,
                    )
                })?;
                local.direct = local.direct.union(effect);
            }
        }
        NodeKind::SharedMatch { .. }
        | NodeKind::VariantMatch { .. }
        | NodeKind::OctetWith { .. }
        | NodeKind::FieldWith { .. }
        | NodeKind::If { .. }
        | NodeKind::While { .. } => unreachable!("recursive source transfer"),
    }
    Ok(true)
}

#[inline(never)]
fn source_cpu(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    use crate::check::cpu_source_semantics::{cpu_match_rows_using, cpu_operation_stack_using};
    let NodeKind::Cpu(operation) = &node.kind else {
        unreachable!("CPU source dispatch");
    };
    local.direct = local.direct.union(cpu_source_direct_effects(operation));
    match operation {
        ast::CpuOperation::Match { kind, arms } => {
            let input = stack.pop().ok_or_else(|| bad(node.span))?;
            work.charge(environment.program.controls.len(), node.span)?;
            let arguments = cpu_match_rows_using(
                environment.program,
                environment.types,
                environment.instances,
                *kind,
                input,
                node.span,
            )?;
            if arms.len() != arguments.len() {
                return Err(bad(node.span));
            }
            let mut joined: Option<Vec<InterfaceSort>> = None;
            for (body, arguments) in arms.iter().zip(arguments) {
                work.charge(stack.len() + arguments.len(), node.span)?;
                charge_binding_copies(bindings, 1, work, node.span)?;
                let mut row = stack.clone();
                row.extend(arguments);
                if source_block(
                    body,
                    environment,
                    &mut row,
                    &mut bindings.clone(),
                    local,
                    work,
                    depth + 1,
                )? {
                    if let Some(previous) = &joined
                        && !environment.rows_equal(previous, &row, node.span)?
                    {
                        return Err(bad(node.span));
                    }
                    joined = Some(row);
                }
            }
            let Some(row) = joined else {
                return Ok(false);
            };
            *stack = row;
            Ok(true)
        }
        ast::CpuOperation::Scope { name, body } => {
            work.charge(name.len(), node.span)?;
            cpu_operation_stack_using(
                environment.program,
                environment.types,
                environment.instances,
                operation,
                stack,
                node.span,
            )?;
            charge_binding_copies(bindings, 1, work, node.span)?;
            source_block(
                body,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )
        }
        _ => {
            work.charge(
                environment.program.controls.len() + environment.types.len(),
                node.span,
            )?;
            let continuing = cpu_operation_stack_using(
                environment.program,
                environment.types,
                environment.instances,
                operation,
                stack,
                node.span,
            )?;
            if let ast::CpuOperation::Spawn { scope, worker } = operation {
                work.charge(
                    scope.len() + worker.callee.len() + worker.type_arguments.len(),
                    node.span,
                )?;
                let declared = if let Some(instances) = environment.instances {
                    let Some(InterfaceSort::Control(ast::ControlRef(index))) =
                        stack.last().copied()
                    else {
                        return Err(bad(node.span));
                    };
                    let Some(ast::ControlType::TaskSpawn(reference)) =
                        environment.program.controls.get(index)
                    else {
                        return Err(bad(node.span));
                    };
                    instances.record(reference, node.span)?.effects()
                } else {
                    let function = environment
                        .declarations
                        .get(worker.callee.as_str())
                        .ok_or_else(|| bad(node.span))?;
                    function.declared_effects.ok_or_else(|| bad(node.span))?
                };
                local.direct = local.direct.union(declared);
            }
            Ok(continuing)
        }
    }
}

#[inline(never)]
fn source_shared_match(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    let context = environment.types;
    match &node.kind {
        NodeKind::SharedMatch {
            operation,
            family,
            payload,
            success_body,
            failure_body,
        } => {
            let (input, _, success) = crate::check::shared_match_descriptor(
                context, *operation, *family, *payload, node.span,
            )?;
            if stack.pop() != Some(InterfaceSort::Data(input)) {
                return Err(bad(node.span));
            }
            local.direct = local
                .direct
                .union(shared_match_effects(*operation, *family));
            let prefix = stack.clone();
            let mut merged: Option<Vec<InterfaceSort>> = None;
            for (body, argument) in [
                (success_body, Some(success)),
                (
                    failure_body,
                    (*operation == ast::SharedMatchOperation::Unwrap).then_some(input),
                ),
            ] {
                let mut row = prefix.clone();
                if let Some(argument) = argument {
                    row.push(InterfaceSort::Data(argument));
                }
                let mut scope = bindings.clone();
                if source_block(
                    body,
                    environment,
                    &mut row,
                    &mut scope,
                    local,
                    work,
                    depth + 1,
                )? {
                    if let Some(previous) = &merged
                        && !environment.rows_equal(previous, &row, node.span)?
                    {
                        return Err(bad(node.span));
                    }
                    merged = Some(row);
                }
            }
            let Some(row) = merged else {
                return Ok(false);
            };
            *stack = row;
        }
        _ => unreachable!("shared source match dispatch"),
    }
    Ok(true)
}

#[inline(never)]
fn source_variant_match(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    let context = environment.types;
    match &node.kind {
        NodeKind::VariantMatch { union_type, arms } => {
            if stack.pop() != Some(InterfaceSort::Data(*union_type)) {
                return Err(bad(node.span));
            }
            let prefix = stack.clone();
            let mut joined: Option<Vec<InterfaceSort>> = None;
            for (tag, body) in arms {
                work.charge(prefix.len() + 1, node.span)?;
                let mut arm = prefix.clone();
                arm.push(InterfaceSort::Data(
                    context
                        .affine_variant_payload_type(*union_type, *tag)
                        .map_err(|_| bad(node.span))?,
                ));
                let live = source_block(
                    body,
                    environment,
                    &mut arm,
                    &mut bindings.clone(),
                    local,
                    work,
                    depth + 1,
                )?;
                if live {
                    if let Some(old) = &joined
                        && !environment.rows_equal(old, &arm, node.span)?
                    {
                        return Err(bad(node.span));
                    }
                    joined = Some(arm);
                }
            }
            if let Some(row) = joined {
                *stack = row;
            } else {
                return Ok(false);
            }
        }
        _ => unreachable!("nominal source match dispatch"),
    }
    Ok(true)
}

#[inline(never)]
fn source_octet_projection(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    let context = environment.types;
    match &node.kind {
        NodeKind::OctetWith { text, body } => {
            for _ in 0..2 {
                if stack.pop() != Some(InterfaceSort::Data(Type::I64)) {
                    return Err(bad(node.span));
                }
            }
            let ty = stack.pop().ok_or_else(|| bad(node.span))?;
            if !crate::check::source_octet_matches(
                context,
                crate::check::data_sort(ty, node.span)?,
                *text,
                environment.shared,
            ) {
                return Err(bad(node.span));
            }
            stack.push(ty);
            local.direct.insert(Effect::Trap);
            charge_binding_copies(bindings, 1, work, node.span)?;
            if !source_block(
                body,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )? {
                return Ok(false);
            }
        }
        _ => unreachable!("octet source projection dispatch"),
    }
    Ok(true)
}

#[inline(never)]
fn source_field_projection(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    let context = environment.types;
    match &node.kind {
        NodeKind::FieldWith {
            record_type,
            field,
            body,
            ..
        } => {
            let crate::type_context::TypeDefinition::Record { fields, .. } = context
                .definition_of(*record_type)
                .map_err(|_| bad(node.span))?
            else {
                return Err(bad(node.span));
            };
            let field_type = context
                .ground_type(fields.get(*field).ok_or_else(|| bad(node.span))?.ty)
                .map_err(|_| bad(node.span))?;
            if stack.pop() != Some(InterfaceSort::Data(*record_type)) {
                return Err(bad(node.span));
            }
            stack.push(InterfaceSort::Data(field_type));
            charge_binding_copies(bindings, 1, work, node.span)?;
            if !source_block(
                body,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )? {
                return Ok(false);
            }
        }
        _ => unreachable!("field source projection dispatch"),
    }
    Ok(true)
}

#[inline(never)]
fn source_if(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    match &node.kind {
        NodeKind::If {
            then_body,
            else_body,
        } => {
            if stack.pop() != Some(InterfaceSort::Data(Type::Bool)) {
                return Err(bad(node.span));
            }
            work.charge(stack.len(), node.span)?;
            charge_binding_copies(bindings, 2, work, node.span)?;
            let mut alternate = stack.clone();
            let continuing = source_block(
                then_body,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )?;
            let alternate_continuing = source_block(
                else_body,
                environment,
                &mut alternate,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )?;
            if continuing
                && alternate_continuing
                && !environment.rows_equal(stack, &alternate, node.span)?
            {
                return Err(bad(node.span));
            }
            if !continuing && alternate_continuing {
                *stack = alternate;
            } else if !continuing && !alternate_continuing {
                return Ok(false);
            }
        }
        _ => unreachable!("source if dispatch"),
    }
    Ok(true)
}

#[inline(never)]
fn source_while(
    node: &ast::Node,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    bindings: &mut BTreeMap<String, InterfaceSort>,
    local: &mut Local,
    work: &mut Work<'_>,
    depth: usize,
) -> Result<bool, Diagnostic> {
    match &node.kind {
        NodeKind::While { condition, body } => {
            work.charge(stack.len(), node.span)?;
            charge_binding_copies(bindings, 2, work, node.span)?;
            let before = stack.clone();
            let condition_continuing = source_block(
                condition,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )?;
            if !condition_continuing {
                return Ok(false);
            }
            if stack.pop() != Some(InterfaceSort::Data(Type::Bool))
                || !environment.rows_equal(stack, &before, node.span)?
            {
                return Err(bad(node.span));
            }
            let body_continuing = source_block(
                body,
                environment,
                stack,
                &mut bindings.clone(),
                local,
                work,
                depth + 1,
            )?;
            if body_continuing && !environment.rows_equal(stack, &before, node.span)? {
                return Err(bad(node.span));
            }
            if body_continuing {
                local.direct.insert(Effect::NonterminationPossible);
            } else {
                *stack = before;
            }
        }
        _ => unreachable!("source while dispatch"),
    }
    Ok(true)
}
// BTreeMap::clone copies every owned key, not merely its entry descriptor.
// Charge before either clone and fail partway through the scan if work expires.
fn charge_binding_copies(
    bindings: &BTreeMap<String, InterfaceSort>,
    copies: usize,
    work: &mut Work<'_>,
    span: Span,
) -> Result<(), Diagnostic> {
    for name in bindings.keys() {
        let cost = name
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_mul(copies))
            .ok_or_else(|| err("EF900", "effect binding-copy cost overflow", span))?;
        work.charge(cost, span)?;
    }
    Ok(())
}
/// Effect classification shared by concrete and rigid-template source checking.
/// Callers must independently validate the primitive's types and stack shape.
pub(crate) fn primitive_effect(name: &str, input: Type) -> Option<EffectSet> {
    primitive_sort_effect(name, Some(InterfaceSort::Data(input)))
}

fn primitive_sort_effect(name: &str, input: Option<InterfaceSort>) -> Option<EffectSet> {
    Some(match name {
        "buffer.new" => {
            EffectSet::singleton(Effect::Allocation).union(EffectSet::singleton(Effect::Trap))
        }
        "buffer.get" | "buffer.set" => EffectSet::singleton(Effect::Trap),
        "print" | "println" => {
            EffectSet::singleton(Effect::HostIo).union(EffectSet::singleton(Effect::Trap))
        }
        "/" | "%" | "<<" | ">>" if matches!(input, Some(InterfaceSort::Data(ty)) if ty.is_integer()) => {
            EffectSet::singleton(Effect::Trap)
        }
        "i32.cast" => cast_effect(input?, InterfaceSort::Data(Type::I32)),
        "i64.cast" => cast_effect(input?, InterfaceSort::Data(Type::I64)),
        "f32.cast" => cast_effect(input?, InterfaceSort::Data(Type::F32)),
        "f64.cast" => cast_effect(input?, InterfaceSort::Data(Type::F64)),
        "+" | "-" | "*" | "/" | "%" | "<<" | ">>" | "&" | "|" | "^" | "==" | "!=" | "<" | "<="
        | ">" | ">=" | "dup" | "swap" | "drop" | "over" | "rot" | "and" | "or" | "not" | "neg"
        | "buffer.len" | "buffer.drop" => EffectSet::empty(),
        _ => return None,
    })
}

fn source_call(
    f: &ast::Function,
    environment: &SourceEnvironment<'_>,
    stack: &mut Vec<InterfaceSort>,
    span: Span,
) -> Result<(), Diagnostic> {
    if stack.len() < f.inputs.len() {
        return Err(bad(span));
    }
    let start = stack.len() - f.inputs.len();
    if !environment.rows_equal(&stack[start..], &f.inputs, span)? {
        return Err(bad(span));
    }
    stack.truncate(start);
    stack.extend_from_slice(&f.outputs);
    Ok(())
}

/// Independently derive effects from concrete instructions and CFG/call cycles.
/// The ordinary KIR verifier must also validate types, SSA and ownership.
pub fn analyze_kir(
    program: &kir::Program,
    declared: &BTreeMap<String, EffectSet>,
    limits: &EffectLimits,
) -> Result<EffectReport, Diagnostic> {
    analyze_kir_inner(program, declared, limits, false, None)
}
pub(crate) fn analyze_shared_kir(
    program: &kir::Program,
    declared: &BTreeMap<String, EffectSet>,
    limits: &EffectLimits,
) -> Result<EffectReport, Diagnostic> {
    if !program.profile.is_shared() {
        return Err(err(
            "EF003",
            "shared effects require original-source profile",
            Span::default(),
        ));
    }
    analyze_kir_inner(program, declared, limits, true, None)
}
pub(crate) fn analyze_cpu_kir(
    program: &kir::Program,
    declared: &BTreeMap<String, EffectSet>,
    limits: &EffectLimits,
    instances: &WorkerInstances,
) -> Result<EffectReport, Diagnostic> {
    if !program.profile.is_cpu() {
        return Err(err(
            "EF003",
            "CPU effects require the CPU source profile",
            Span::default(),
        ));
    }
    instances.validate_tables(&program.types, &program.controls, Span::default())?;
    analyze_kir_inner(program, declared, limits, true, Some(instances))
}
fn analyze_kir_inner(
    program: &kir::Program,
    declared: &BTreeMap<String, EffectSet>,
    limits: &EffectLimits,
    shared: bool,
    instances: Option<&WorkerInstances>,
) -> Result<EffectReport, Diagnostic> {
    let mut work = Work::new(limits)?;
    if program.types.types.len() > 65_536 {
        return Err(err(
            "EF900",
            "effect descriptor inventory exhausted",
            Span::default(),
        ));
    }
    work.charge(program.types.types.len(), Span::default())?;
    if !shared
        && program
            .types
            .types
            .iter()
            .any(crate::type_context::TypeDefinition::is_shared_descriptor)
    {
        return Err(err(
            "EF003",
            "shared descriptors are unsupported in KIR effect analysis, including unused entries",
            Span::default(),
        ));
    }
    if program.functions.len() > limits.max_functions {
        return Err(err(
            "EF900",
            "effect function limit exhausted",
            Span::default(),
        ));
    }
    if declared.len() > program.functions.len() {
        return Err(bad(Span::default()));
    }
    for name in declared.keys() {
        work.charge(1 + name.len(), Span::default())?;
    }
    let mut locals = BTreeMap::new();
    for f in &program.functions {
        work.charge(1 + f.name.len(), Span::default())?;
        let mut local = Local {
            direct: EffectSet::empty(),
            calls: BTreeSet::new(),
            declared: declared.get(&f.name).copied(),
            span: Span::default(),
        };
        let mut ids = BTreeMap::new();
        for (i, b) in f.blocks.iter().enumerate() {
            work.tick(Span::default())?;
            if ids.insert(b.id, i).is_some() {
                return Err(bad(Span::default()));
            }
        }
        if !ids.contains_key(&f.entry) {
            return Err(bad(Span::default()));
        }
        let mut edges = vec![Vec::new(); f.blocks.len()];
        for (i, b) in f.blocks.iter().enumerate() {
            if !program.profile.is_cpu()
                && matches!(
                    b.terminator,
                    kir::Terminator::CpuInvoke { .. } | kir::Terminator::CpuFailure { .. }
                )
            {
                return Err(err(
                    "EF003",
                    "CPU exceptional edges require the CPU effect-analysis profile",
                    Span::default(),
                ));
            }
            if matches!(b.terminator, kir::Terminator::Trap { .. }) {
                work.tick(Span::default())?;
                local.direct.insert(Effect::Trap);
            }
            for edge in b.terminator.edges() {
                work.tick(Span::default())?;
                edges[i].push(*ids.get(&edge.target).ok_or_else(|| bad(Span::default()))?);
            }
            for (instruction_index, instruction) in b.semantic_instructions().enumerate() {
                work.tick(instruction.span)?;
                use kir::InstructionKind::*;
                let effect = match &instruction.kind {
                    Cpu(operation) if program.profile.is_cpu() => {
                        use kir::CpuInstruction as Cpu;
                        match operation {
                            Cpu::ScopeEnter { .. } | Cpu::ChannelNew { .. } => {
                                EffectSet::singleton(Effect::Allocation)
                                    .union(EffectSet::singleton(Effect::Trap))
                            }
                            Cpu::ScopeDrain { .. } | Cpu::Join { .. } | Cpu::WaitCancelled => {
                                EffectSet::singleton(Effect::NonterminationPossible)
                            }
                            Cpu::Spawn { worker, .. } => {
                                work.charge(
                                    worker.callee.len()
                                        + worker.type_arguments.len()
                                        + program.functions.len(),
                                    instruction.span,
                                )?;
                                let symbol = if let Some(instances) = instances {
                                    instances.resolve_symbol(worker, instruction.span)?
                                } else {
                                    if !worker.type_arguments.is_empty()
                                        || program
                                            .source_interfaces
                                            .get(&worker.callee)
                                            .is_some_and(|interface| {
                                                interface.signature_origin
                                                    == ast::SignatureOrigin::Specialized
                                            })
                                    {
                                        return Err(err(
                                            "EF001",
                                            "generic CPU worker requires exact instance provenance",
                                            instruction.span,
                                        ));
                                    }
                                    worker.callee.as_str()
                                };
                                if !program
                                    .functions
                                    .iter()
                                    .any(|function| function.name == symbol)
                                {
                                    return Err(bad(instruction.span));
                                }
                                let bound = declared.get(symbol).copied().ok_or_else(|| {
                                    err(
                                        "EF001",
                                        "CPU worker requires declared effects",
                                        instruction.span,
                                    )
                                })?;
                                if let Some(instances) = instances
                                    && instances.record(worker, instruction.span)?.effects()
                                        != bound
                                {
                                    return Err(err(
                                        "EF001",
                                        "CPU worker declared effects differ from its exact instance",
                                        instruction.span,
                                    ));
                                }
                                EffectSet::singleton(Effect::Allocation)
                                    .union(EffectSet::singleton(Effect::Trap))
                                    .union(bound)
                            }
                            Cpu::Channel { operation, .. } => {
                                use ast::CpuChannelOperation::*;
                                match operation {
                                    SenderFork => EffectSet::singleton(Effect::Allocation)
                                        .union(EffectSet::singleton(Effect::Trap)),
                                    Send | Receive => EffectSet::singleton(Effect::Trap).union(
                                        EffectSet::singleton(Effect::NonterminationPossible),
                                    ),
                                    TrySend | TryReceive | SenderClose | ReceiverClose => {
                                        EffectSet::singleton(Effect::Trap)
                                    }
                                }
                            }
                            Cpu::ErrorPropagate { .. } | Cpu::Trap => {
                                let terminal_invoke = matches!(
                                    &b.terminator,
                                    kir::Terminator::CpuInvoke { operation, normal: None, .. }
                                        if std::ptr::eq(operation, instruction)
                                );
                                if !terminal_invoke
                                    && (instruction_index + 1 != b.instructions.len()
                                        || !matches!(b.terminator, kir::Terminator::Trap { .. }))
                                {
                                    return Err(err(
                                        "EF001",
                                        "CPU error propagation has a normal successor",
                                        instruction.span,
                                    ));
                                }
                                EffectSet::singleton(Effect::Trap)
                            }
                            Cpu::Atomic { operation, .. } => cpu_atomic_effects(*operation),
                            Cpu::CaptureAcquire { .. }
                            | Cpu::CaptureRelease { .. }
                            | Cpu::CaptureHandoff { .. }
                            | Cpu::OutcomeUnpack { .. }
                            | Cpu::ControlMove { .. }
                            | Cpu::ControlBorrow { .. }
                            | Cpu::ControlAdopt { .. }
                            | Cpu::ControlEnd { .. }
                            | Cpu::Cancel { .. }
                            | Cpu::Cancelled { .. }
                            | Cpu::OutcomeBoundary { .. }
                            | Cpu::FuelOnly
                            | Cpu::ScopeExit { .. }
                            | Cpu::RegionRetire { .. } => EffectSet::empty(),
                        }
                    }
                    Cpu(_) => {
                        return Err(err(
                            "EF003",
                            "CPU instructions require the CPU effect-analysis profile",
                            instruction.span,
                        ));
                    }
                    SharedNew { .. } if shared => shared_effects(
                        ast::SharedOperation::New,
                        crate::type_context::SharedHandleFamily::LocalStrong,
                    ),
                    SharedRetain { input, .. }
                    | SharedDowngrade { input, .. }
                    | WeakRetain { input, .. }
                    | SharedUpgrade { input, .. }
                        if shared =>
                    {
                        let family = match program.types.types.get(
                            match crate::check::data_sort(input.ty, instruction.span)? {
                                Type::Defined(index) => index,
                                _ => return Err(bad(instruction.span)),
                            },
                        ) {
                            Some(crate::type_context::TypeDefinition::LocalShared { .. }) => {
                                crate::type_context::SharedHandleFamily::LocalStrong
                            }
                            Some(crate::type_context::TypeDefinition::LocalWeak { .. }) => {
                                crate::type_context::SharedHandleFamily::LocalWeak
                            }
                            Some(crate::type_context::TypeDefinition::AtomicShared { .. }) => {
                                crate::type_context::SharedHandleFamily::AtomicStrong
                            }
                            Some(crate::type_context::TypeDefinition::AtomicWeak { .. }) => {
                                crate::type_context::SharedHandleFamily::AtomicWeak
                            }
                            _ => return Err(bad(instruction.span)),
                        };
                        shared_effects(ast::SharedOperation::Retain, family)
                    }
                    SharedUnwrap { .. }
                    | WeakEmpty { .. }
                    | SharedPayloadBorrow { .. }
                    | SharedDrop { .. }
                    | VariantPayloadBorrow { .. }
                        if shared =>
                    {
                        EffectSet::empty()
                    }
                    SharedNew { .. }
                    | SharedRetain { .. }
                    | SharedDowngrade { .. }
                    | SharedUpgrade { .. }
                    | SharedUnwrap { .. }
                    | WeakEmpty { .. }
                    | WeakRetain { .. }
                    | SharedPayloadBorrow { .. }
                    | SharedDrop { .. }
                    | VariantPayloadBorrow { .. } => {
                        return Err(err(
                            "EF003",
                            "shared binding primitives require original-source effect authority",
                            instruction.span,
                        ));
                    }
                    OctetLiteral { .. } => EffectSet::singleton(Effect::Allocation)
                        .union(EffectSet::singleton(Effect::Trap)),
                    OctetProjectBegin { .. } => EffectSet::singleton(Effect::Trap),
                    OctetProjectEnd { .. } => EffectSet::empty(),
                    OctetOperation { operation, .. } => operation.effects(),
                    BufferNew { .. } => EffectSet::singleton(Effect::Allocation)
                        .union(EffectSet::singleton(Effect::Trap)),
                    BufferGet { .. } | BufferSet { .. } => EffectSet::singleton(Effect::Trap),
                    Print { .. } => EffectSet::singleton(Effect::HostIo)
                        .union(EffectSet::singleton(Effect::Trap)),
                    ForeignCall { .. } => EffectSet::all(),
                    Call { callee, .. } => {
                        work.charge(callee.len(), instruction.span)?;
                        local.calls.insert(callee.clone());
                        EffectSet::empty()
                    }
                    Binary { op, left, .. } => binary_effect(*op, left.ty),
                    Cast { input, output } => cast_effect(input.ty, output.ty),
                    OwnerRecordConstruct { .. }
                    | OwnerFieldTake { .. }
                    | OwnerFieldInit { .. }
                    | OwnerFieldReplace { .. }
                    | OwnerMove { .. }
                    | OwnerDrop { .. }
                    | OwnerRecordField { .. }
                    | FieldProjectBegin { .. }
                    | FieldProjectEnd { .. }
                    | ViewBorrow { .. }
                    | ViewMove { .. }
                    | ViewEnd { .. }
                    | ViewAdopt { .. }
                    | BufferMove { .. }
                    | BufferLen { .. }
                    | BufferDrop { .. }
                    | Constant { .. }
                    | Unary { .. }
                    | RecordConstruct { .. }
                    | RecordField { .. }
                    | VariantConstruct { .. }
                    | VariantTest { .. }
                    | VariantPayload { .. } => EffectSet::empty(),
                };
                local.direct = local.direct.union(effect);
            }
        }
        if !cyclic_nodes(&edges, &mut work)?.is_empty() {
            local.direct.insert(Effect::NonterminationPossible);
        }
        if locals.insert(f.name.clone(), local).is_some() {
            return Err(bad(Span::default()));
        }
    }
    if declared.keys().any(|name| !locals.contains_key(name)) {
        return Err(err(
            "EF001",
            "effect declaration names missing KIR function",
            Span::default(),
        ));
    }
    finish(locals, &mut work)
}
/// Compare semantic summaries; source and IR work counters intentionally differ.
pub fn validate_consistency(source: &EffectReport, kir: &EffectReport) -> Result<(), Diagnostic> {
    if source.functions != kir.functions {
        return Err(err(
            "EF003",
            "source and concrete KIR effect summaries disagree",
            Span::default(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod cpu_effect_tests {
    use super::*;

    #[test]
    fn numeric_atomic_effects_keep_direct_and_retry_contracts_distinct() {
        use ast::CpuAtomicOperation::*;
        let allocation_trap =
            EffectSet::singleton(Effect::Allocation).union(EffectSet::singleton(Effect::Trap));
        let retry = EffectSet::singleton(Effect::NonterminationPossible);
        assert_eq!(cpu_atomic_effects(New), allocation_trap);
        for operation in [
            Load,
            Store,
            Exchange,
            CompareExchange,
            CompareExchangeWeak,
            FetchAdd,
            FetchSub,
            FetchAnd,
            FetchOr,
            FetchXor,
            FetchNot,
        ] {
            assert_eq!(
                cpu_atomic_effects(operation),
                EffectSet::empty(),
                "{operation:?}"
            );
        }
        for operation in [FetchMul, FetchNeg] {
            assert_eq!(cpu_atomic_effects(operation), retry, "{operation:?}");
        }
        for operation in [FetchDiv, FetchRem, FetchShl, FetchShr] {
            assert_eq!(
                cpu_atomic_effects(operation),
                retry.union(EffectSet::singleton(Effect::Trap)),
                "{operation:?}"
            );
        }
    }

    fn node(kind: NodeKind) -> ast::Node {
        ast::Node {
            kind,
            span: Span::default(),
        }
    }

    fn function(name: &str, inputs: Vec<InterfaceSort>, body: ast::Block) -> ast::Function {
        ast::Function {
            name: name.into(),
            kind: FunctionKind::Word,
            params: vec![],
            input_modes: vec![ast::ParameterMode::Take; inputs.len()],
            inputs,
            outputs: vec![],
            result_loans: vec![],
            body,
            span: Span::default(),
            signature_origin: ast::SignatureOrigin::Explicit,
            declared_effects: Some(EffectSet::all()),
        }
    }

    #[test]
    fn source_cpu_match_checks_later_arms_after_a_terminal_arm() {
        let worker = ast::WorkerReference {
            callee: "worker".into(),
            type_arguments: vec![],
            span: Span::default(),
        };
        let program = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![
                ast::ControlType::TaskOutcome(worker),
                ast::ControlType::TaskError,
            ],
            type_origins: vec![],
            functions: vec![
                function("worker", vec![], vec![]),
                function(
                    "main",
                    vec![InterfaceSort::Control(ast::ControlRef(0))],
                    vec![node(NodeKind::Cpu(ast::CpuOperation::Match {
                        kind: ast::CpuMatchKind::TaskOutcome,
                        arms: vec![
                            vec![node(NodeKind::Trap)],
                            vec![
                                node(NodeKind::Push(ast::Literal::I64(1))),
                                node(NodeKind::Word("println".into())),
                                node(NodeKind::Trap),
                            ],
                            vec![node(NodeKind::Cpu(ast::CpuOperation::ErrorPropagate))],
                        ],
                    }))],
                ),
            ],
        };
        let report =
            analyze_source(&program, &EffectLimits::default()).expect("CPU source effects");
        let main = &report.functions["main"];
        assert!(main.body.contains(Effect::HostIo));
        assert!(main.body.contains(Effect::Trap));
    }

    #[test]
    fn source_spawn_keeps_worker_declared_upper_bound() {
        let mut worker = function("worker", vec![], vec![]);
        worker.declared_effects = Some(EffectSet::singleton(Effect::HostIo));
        let reference = ast::WorkerReference {
            callee: "worker".into(),
            type_arguments: vec![],
            span: Span::default(),
        };
        let program = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![ast::ControlType::TaskSpawn(reference)],
            type_origins: vec![],
            functions: vec![
                worker,
                function(
                    "main",
                    vec![],
                    vec![
                        node(NodeKind::Push(ast::Literal::I64(1))),
                        node(NodeKind::Cpu(ast::CpuOperation::Scope {
                            name: "scope".into(),
                            body: vec![
                                node(NodeKind::Cpu(ast::CpuOperation::Spawn {
                                    scope: "scope".into(),
                                    worker: ast::WorkerReferenceExpr {
                                        callee: "worker".into(),
                                        type_arguments: vec![],
                                        span: Span::default(),
                                    },
                                })),
                                node(NodeKind::Trap),
                            ],
                        })),
                    ],
                ),
            ],
        };
        let report = analyze_source(&program, &EffectLimits::default()).expect("CPU spawn effects");
        let effects = report.functions["main"].body;
        for effect in [
            Effect::Allocation,
            Effect::Trap,
            Effect::NonterminationPossible,
            Effect::HostIo,
        ] {
            assert!(effects.contains(effect), "{effect:?}");
        }
    }

    #[test]
    fn source_and_cpu_kir_derive_scope_effects_independently() {
        let data = InterfaceSort::Data(Type::I64);
        let mut source_function = function(
            "scope_effect",
            vec![data],
            vec![node(NodeKind::Cpu(ast::CpuOperation::Scope {
                name: "region".into(),
                body: vec![],
            }))],
        );
        source_function.input_modes = vec![ast::ParameterMode::Copy];
        let source = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![],
            type_origins: vec![],
            functions: vec![source_function],
        };
        let limit = kir::Value {
            id: kir::ValueId(0),
            ty: data,
        };
        let program = kir::Program {
            types: source.types.clone(),
            controls: vec![],
            profile: crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            source_interfaces: BTreeMap::from([(
                "scope_effect".into(),
                kir::SourceInterface {
                    signature_origin: ast::SignatureOrigin::Explicit,
                    declared_effects: Some(EffectSet::all()),
                    export_allowed: false,
                },
            )]),
            functions: vec![kir::Function {
                name: "scope_effect".into(),
                inputs: vec![data],
                input_modes: vec![ast::ParameterMode::Copy],
                outputs: vec![],
                result_loans: vec![],
                entry: kir::BlockId(0),
                source_names: BTreeMap::new(),
                blocks: vec![kir::BasicBlock {
                    id: kir::BlockId(0),
                    parameters: vec![limit],
                    instructions: vec![
                        kir::Instruction {
                            kind: kir::InstructionKind::Cpu(kir::CpuInstruction::ScopeEnter {
                                region: 1,
                                parent: None,
                                limit,
                                prefix: vec![],
                            }),
                            span: Span::default(),
                        },
                        kir::Instruction {
                            kind: kir::InstructionKind::Cpu(kir::CpuInstruction::ScopeDrain {
                                region: 1,
                            }),
                            span: Span::default(),
                        },
                        kir::Instruction {
                            kind: kir::InstructionKind::Cpu(kir::CpuInstruction::ScopeExit {
                                region: 1,
                                prefix: vec![],
                                escaping: vec![],
                            }),
                            span: Span::default(),
                        },
                    ],
                    terminator: kir::Terminator::Return(vec![]),
                }],
            }],
        };
        let declared = BTreeMap::from([("scope_effect".into(), EffectSet::all())]);
        let limits = EffectLimits::default();
        let context =
            crate::type_context::TypeContext::validate(&source.types, &Default::default())
                .expect("data context");
        let workers = WorkerInstances::from_parts(
            &source,
            &context,
            &[],
            &[],
            &crate::source::Limits::default(),
        )
        .expect("exact concrete worker records");
        let source_effects =
            analyze_cpu_source(&source, &limits, &workers).expect("source scope effects");
        let kir_effects =
            analyze_cpu_kir(&program, &declared, &limits, &workers).expect("CPU KIR scope effects");
        validate_consistency(&source_effects, &kir_effects)
            .expect("independent CPU effect agreement");
    }

    #[test]
    fn generic_worker_arguments_require_exact_instance_provenance() {
        let program = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![],
            type_origins: vec![],
            functions: vec![function("worker", vec![], vec![])],
        };
        let context =
            crate::type_context::TypeContext::validate(&program.types, &Default::default())
                .expect("data context");
        let worker = ast::WorkerReference {
            callee: "worker".into(),
            type_arguments: vec![Type::I64],
            span: Span::default(),
        };
        assert!(
            crate::check::cpu_source_semantics::checked_worker(
                &program,
                &context,
                &worker,
                Span::default(),
            )
            .is_err()
        );
    }

    #[test]
    fn normalized_control_equality_uses_exact_family_not_raw_index() {
        let program = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![
                ast::ControlType::TaskError,
                ast::ControlType::TaskError,
                ast::ControlType::Sender(Type::I64),
                ast::ControlType::Receiver(Type::I64),
            ],
            type_origins: vec![],
            functions: vec![],
        };
        let context =
            crate::type_context::TypeContext::validate(&program.types, &Default::default())
                .expect("data context");
        let workers = WorkerInstances::from_parts(
            &program,
            &context,
            &[],
            &[],
            &crate::source::Limits::default(),
        )
        .expect("control sort records");
        let sort = |index| InterfaceSort::Control(ast::ControlRef(index));
        assert!(
            workers
                .sorts_equal(sort(0), sort(1), Span::default())
                .expect("same control family")
        );
        assert!(
            !workers
                .sorts_equal(sort(2), sort(3), Span::default())
                .expect("distinct endpoint families")
        );
        assert!(
            !workers
                .sorts_equal(sort(0), InterfaceSort::Data(Type::I64), Span::default())
                .expect("data and control stay distinct")
        );
    }

    #[test]
    fn cpu_invoke_embedded_trap_is_not_dropped_from_effects() {
        let source = ast::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![],
            type_origins: vec![],
            functions: vec![function("main", vec![], vec![node(NodeKind::Trap)])],
        };
        let mut blocks = vec![kir::BasicBlock {
            id: kir::BlockId(0),
            parameters: vec![],
            instructions: vec![],
            terminator: kir::Terminator::CpuInvoke {
                operation: kir::Instruction {
                    kind: kir::InstructionKind::Cpu(kir::CpuInstruction::Trap),
                    span: Span::default(),
                },
                normal: None,
                failed: kir::Edge {
                    target: kir::BlockId(1),
                    arguments: vec![],
                },
                cancelled: None,
                domain: kir::Edge {
                    target: kir::BlockId(2),
                    arguments: vec![],
                },
            },
        }];
        for (id, kind) in [
            (1, kir::CpuFailureKind::Ordinary),
            (2, kir::CpuFailureKind::Domain),
        ] {
            blocks.push(kir::BasicBlock {
                id: kir::BlockId(id),
                parameters: vec![],
                instructions: vec![],
                terminator: kir::Terminator::CpuFailure {
                    boundary: kir::BlockId(0),
                    kind,
                    inout_roots: vec![],
                },
            });
        }
        let program = kir::Program {
            types: source.types.clone(),
            controls: vec![],
            profile: crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            source_interfaces: BTreeMap::from([(
                "main".into(),
                kir::SourceInterface {
                    signature_origin: ast::SignatureOrigin::Explicit,
                    declared_effects: Some(EffectSet::all()),
                    export_allowed: false,
                },
            )]),
            functions: vec![kir::Function {
                name: "main".into(),
                inputs: vec![],
                input_modes: vec![],
                outputs: vec![],
                result_loans: vec![],
                entry: kir::BlockId(0),
                blocks,
                source_names: BTreeMap::new(),
            }],
        };
        let limits = EffectLimits::default();
        let declared = BTreeMap::from([("main".into(), EffectSet::all())]);
        let effects = analyze_kir(&program, &declared, &limits).expect("embedded CPU trap");
        assert_eq!(
            effects.functions["main"].body,
            EffectSet::singleton(Effect::Trap)
        );
        let mut old_profile = program;
        old_profile.profile = crate::check::LanguageProfile::Legacy;
        assert!(analyze_kir(&old_profile, &declared, &limits).is_err());
    }

    #[test]
    fn cpu_implicit_fuel_and_retirement_do_not_widen_declared_effects() {
        let edge = |target| kir::Edge {
            target: kir::BlockId(target),
            arguments: vec![],
        };
        let program = kir::Program {
            types: crate::type_context::RawTypeTable::legacy(),
            controls: vec![],
            profile: crate::check::LanguageProfile::CpuConcurrencyExperiment0,
            source_interfaces: BTreeMap::from([(
                "main".into(),
                kir::SourceInterface {
                    signature_origin: ast::SignatureOrigin::Explicit,
                    declared_effects: Some(EffectSet::empty()),
                    export_allowed: false,
                },
            )]),
            functions: vec![kir::Function {
                name: "main".into(),
                inputs: vec![],
                input_modes: vec![],
                outputs: vec![],
                result_loans: vec![],
                entry: kir::BlockId(0),
                source_names: BTreeMap::new(),
                blocks: vec![
                    kir::BasicBlock {
                        id: kir::BlockId(0),
                        parameters: vec![],
                        instructions: vec![],
                        terminator: kir::Terminator::CpuInvoke {
                            operation: kir::Instruction {
                                kind: kir::InstructionKind::Cpu(kir::CpuInstruction::FuelOnly),
                                span: Span::default(),
                            },
                            normal: Some(edge(1)),
                            failed: edge(2),
                            cancelled: None,
                            domain: edge(2),
                        },
                    },
                    kir::BasicBlock {
                        id: kir::BlockId(1),
                        parameters: vec![],
                        instructions: vec![kir::Instruction {
                            kind: kir::InstructionKind::Cpu(kir::CpuInstruction::RegionRetire {
                                boundary: kir::CpuLexicalBoundary::Function,
                                inventory: vec![],
                            }),
                            span: Span::default(),
                        }],
                        terminator: kir::Terminator::Return(vec![]),
                    },
                    kir::BasicBlock {
                        id: kir::BlockId(2),
                        parameters: vec![],
                        instructions: vec![],
                        terminator: kir::Terminator::CpuFailure {
                            boundary: kir::BlockId(0),
                            kind: kir::CpuFailureKind::Domain,
                            inout_roots: vec![],
                        },
                    },
                ],
            }],
        };
        let declared = BTreeMap::from([("main".into(), EffectSet::empty())]);
        let report = analyze_kir(&program, &declared, &EffectLimits::default())
            .expect("implicit domain fuel and retirement authorization stay effect-neutral");
        assert_eq!(report.functions["main"].body, EffectSet::empty());
    }
}
