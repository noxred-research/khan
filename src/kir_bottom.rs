//! Nonexecuting, original-source-bound continuation declarations.
use super::*;

/// A declaration graph must never be mistaken for a resumable resource graph.
pub(crate) enum CpuOmittedArtifact<'s> {
    Live(Box<CpuOmittedRegion<'s>>),
    Bottom(Box<CpuBottomDescriptor<'s>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CpuBottomDefinition {
    Input {
        ordinal: usize,
    },
    BlockParameter {
        block: BlockId,
        ordinal: usize,
    },
    Operation {
        block: BlockId,
        instruction: usize,
        full_output_ordinal: usize,
    },
    Open {
        row: usize,
        ordinal: usize,
    },
    Algebra {
        source_node: usize,
        full_output_ordinal: usize,
    },
}

/// These labels belong only to a declaration graph. They are not storage IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct CpuBottomVariable {
    ordinal: usize,
}

impl CpuBottomVariable {
    fn row(ordinal: usize) -> Self {
        Self { ordinal }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum CpuBottomSort {
    Exact(InterfaceSort),
    CopyAlternatives,
}

#[derive(Clone, Debug)]
pub(crate) struct CpuBottomTerm {
    pub(crate) definition: CpuBottomDefinition,
    pub(crate) sort: CpuBottomSort,
    pub(crate) value: Option<Value>,
    pub(crate) roles: Vec<CpuCheckpointValueRole>,
}

#[derive(Clone, Debug)]
pub(crate) enum CpuBottomRow {
    Empty,
    Open {
        source_row: usize,
        dead: bool,
    },
    Push {
        prefix: usize,
        variable: CpuBottomVariable,
    },
}

/// A proof-only continuation after an original no-normal terminal. This is not
/// a KIR edge and cannot become a normal execution successor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CpuBottomContinuation {
    pub(crate) source_node: usize,
    pub(crate) from: BlockId,
    pub(crate) instruction_boundary: usize,
    pub(crate) target: BlockId,
}

/// Preserve every original row and rigid sort identity. No representative data
/// type, finite owner shape, or runtime value stands in for an open row.
#[derive(Default)]
pub(crate) struct CpuBottomRowPlan {
    rows: BTreeMap<usize, CpuBottomRow>,
    nodes: BTreeMap<usize, usize>,
    terms: Vec<CpuBottomTerm>,
    continuations: Vec<CpuBottomContinuation>,
}

impl CpuBottomRowPlan {
    pub(crate) fn continuations(&self) -> &[CpuBottomContinuation] {
        &self.continuations
    }

    fn row(
        &mut self,
        authority: &crate::check::CpuSourceAuthority<'_>,
        root: usize,
        context: &crate::type_context::TypeContext,
        budget: &mut SourceMappingBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut pending = vec![(root, false)];
        let mut visiting = BTreeSet::new();
        while let Some((row, expanded)) = pending.pop() {
            if self.rows.contains_key(&row) {
                continue;
            }
            budget.charge(1, 128, span)?;
            let result = match authority.row_fact(row)? {
                crate::check::CpuNodeRowFact::Empty => CpuBottomRow::Empty,
                crate::check::CpuNodeRowFact::Open { dead, .. } => CpuBottomRow::Open {
                    source_row: row,
                    dead: *dead,
                },
                crate::check::CpuNodeRowFact::Push { prefix, sort } => {
                    if !self.rows.contains_key(prefix) {
                        if expanded || !visiting.insert(row) {
                            return Err(error(
                                "K001",
                                "CPU bottom row proof contains a cycle",
                                span,
                            ));
                        }
                        pending.push((row, true));
                        pending.push((*prefix, false));
                        continue;
                    }
                    let sort = match &**sort {
                        crate::check::CpuNodeSortFact::Exact(sort) => CpuBottomSort::Exact(*sort),
                        crate::check::CpuNodeSortFact::DataAlternatives { types, .. } => {
                            if types.is_empty() {
                                return Err(error(
                                    "K001",
                                    "CPU bottom Copy variable has an empty domain",
                                    span,
                                ));
                            }
                            budget.charge(types.len(), 0, span)?;
                            for ty in types {
                                if !context
                                    .capabilities_of(*ty)
                                    .map_err(|cause| error("K006", cause.to_string(), span))?
                                    .copy
                                {
                                    return Err(error(
                                        "K001",
                                        "CPU bottom unresolved data variable is not universally Copy",
                                        span,
                                    ));
                                }
                            }
                            CpuBottomSort::CopyAlternatives
                        }
                    };
                    let variable = CpuBottomVariable::row(self.terms.len());
                    self.terms.push(CpuBottomTerm {
                        definition: CpuBottomDefinition::Open { row, ordinal: 0 },
                        sort,
                        value: None,
                        roles: Vec::new(),
                    });
                    CpuBottomRow::Push {
                        prefix: *prefix,
                        variable,
                    }
                }
            };
            visiting.remove(&row);
            self.rows.insert(row, result);
        }
        Ok(())
    }

    fn node(
        &mut self,
        source_function: usize,
        node_id: usize,
        node: &ast::Node,
        authority: &crate::check::CpuSourceAuthority<'_>,
        context: &crate::type_context::TypeContext,
        budget: &mut SourceMappingBudget,
    ) -> Result<(), Diagnostic> {
        let facts = authority.node_types(source_function, node)?;
        self.row(authority, facts.before, context, budget, node.span)?;
        self.row(authority, facts.after, context, budget, node.span)?;
        budget.charge(1, 64, node.span)?;
        self.nodes.insert(node_id, facts.after);
        Ok(())
    }
}

pub(super) struct CpuBottomBuilderState {
    source_function: usize,
    rows: CpuBottomRowPlan,
    free: BTreeMap<ValueId, CpuBottomTerm>,
    copy_locals: BTreeMap<String, CpuBottomVariable>,
    floor_ordinals: BTreeMap<usize, usize>,
}

impl CpuBottomBuilderState {
    pub(super) fn new(source_function: usize) -> Self {
        Self {
            source_function,
            rows: CpuBottomRowPlan::default(),
            free: BTreeMap::new(),
            copy_locals: BTreeMap::new(),
            floor_ordinals: BTreeMap::new(),
        }
    }
    pub(super) fn remove_local(&mut self, name: &str) {
        self.copy_locals.remove(name);
    }
}

#[derive(Clone)]
enum BottomStackSlot {
    Exact(Value),
    Copy(CpuBottomVariable),
}
impl Builder<'_> {
    pub(super) fn cpu_install_snapshot(&mut self, snapshot: CpuLoweringSnapshot) {
        self.aliases = snapshot.aliases;
        self.retired = snapshot.retired;
        self.cleanup_owned = snapshot.cleanup_owned;
        self.borrowed_inputs = snapshot.borrowed_inputs;
        self.projected = snapshot.projected;
        self.retained = snapshot.retained;
        self.retained_parents = snapshot.retained_parents;
        self.octet_projected = snapshot.octet_projected;
        self.active_projections = snapshot.active_projections;
        self.source_projections = snapshot.source_projections;
        self.cpu_scopes = snapshot.cpu_scopes;
        self.cpu_captures = snapshot.cpu_captures;
        self.cpu_capture_values = snapshot.cpu_capture_values;
        self.cpu_inout_roots = snapshot.cpu_inout_roots;
        self.cpu_node_stack = snapshot.cpu_node_stack;
        self.cpu_node_locals = snapshot.cpu_node_locals;
        self.cpu_node_values = snapshot.cpu_node_values;
        self.cpu_cleanup = snapshot.cpu_cleanup;
        self.cpu_node_event = snapshot.cpu_node_event;
        self.cpu_enclosing_events = snapshot.cpu_enclosing_events;
        self.cpu_active_body = snapshot.cpu_active_body;
        self.cpu_body_phase = snapshot.cpu_body_phase;
        self.cpu_lexical_origins = snapshot.cpu_lexical_origins;
        self.cpu_lexical_stack = snapshot.cpu_lexical_stack;
        self.cpu_retirement_roles = snapshot.cpu_retirement_roles;
    }

    pub(super) fn cpu_bottom_continue(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &BTreeMap<String, Value>,
    ) -> Result<(), Diagnostic> {
        let source_node = node_id.ok_or_else(|| {
            error(
                "K001",
                "CPU bottom continuation has no original source node",
                node.span,
            )
        })?;
        let from = self.current;
        let instruction_boundary = self.blocks.get(from.0).and_then(|block| {
            matches!(&block.terminator, Some(Terminator::CpuInvoke { normal: None, operation, .. })
                if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. })))
                .then_some(block.instructions.len().saturating_add(1))
        }).ok_or_else(|| error("K001", "CPU bottom continuation is not after an authenticated terminal invocation", node.span))?;
        for value in stack.iter().copied() {
            if self.is_affine(value.ty)
                && !self.is_named(value, locals)
                && !self
                    .cleanup_owned
                    .iter()
                    .any(|old| self.origin(old.id) == self.origin(value.id))
            {
                self.cleanup_owned.push(value);
            }
        }
        stack.clear();
        let target = self.block_id(std::iter::empty())?;
        self.mapping_budget.charge(1, 64, node.span)?;
        let state = self.cpu_bottom.as_mut().ok_or_else(|| {
            error(
                "K001",
                "CPU bottom continuation lost its declaration lane",
                node.span,
            )
        })?;
        state.rows.continuations.push(CpuBottomContinuation {
            source_node,
            from,
            instruction_boundary,
            target,
        });
        self.current = target;
        Ok(())
    }

    pub(super) fn cpu_bottom_prepare(
        &mut self,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
    ) -> Result<bool, Diagnostic> {
        let Some(mut state) = self.cpu_bottom.take() else {
            return Ok(false);
        };
        let result = self.cpu_bottom_prepare_inner(&mut state, node, node_id, stack, locals);
        self.cpu_bottom = Some(state);
        result
    }
    fn cpu_bottom_primitive(
        &mut self,
        state: &mut CpuBottomBuilderState,
        node: &ast::Node,
        node_id: usize,
        primitive: crate::primitive::Primitive,
        logical: &mut Vec<BottomStackSlot>,
    ) -> Result<bool, Diagnostic> {
        use crate::primitive::Output;
        let transfer = primitive.transfer();
        let count = usize::from(transfer.inputs);
        if !logical
            .iter()
            .rev()
            .take(count)
            .any(|slot| matches!(slot, BottomStackSlot::Copy(_)))
        {
            return Ok(false);
        }
        if logical.len() < count {
            return Err(error(
                "K001",
                "CPU bottom primitive lost its complete input row",
                node.span,
            ));
        }
        let inputs = logical.split_off(logical.len() - count);
        for (ordinal, input) in inputs.iter().enumerate() {
            if let BottomStackSlot::Exact(value) = input
                && self.is_affine(value.ty)
            {
                let forwarded = transfer.outputs.iter()
                    .filter(|output| matches!(output, Output::Input(index) if usize::from(*index) == ordinal)).count();
                if forwarded != 1 {
                    return Err(error(
                        "K006",
                        "CPU bottom scalar algebra cannot consume or duplicate an affine operand",
                        node.span,
                    ));
                }
            }
        }
        let mut output_variables = Vec::new();
        let mut row = state.rows.nodes[&node_id];
        for _ in transfer.outputs {
            let Some(CpuBottomRow::Push { prefix, variable }) = state.rows.rows.get(&row) else {
                return Err(error(
                    "K001",
                    "CPU bottom primitive has no complete authenticated result row",
                    node.span,
                ));
            };
            output_variables.push(*variable);
            row = *prefix;
        }
        output_variables.reverse();
        self.mapping_budget.charge(
            inputs.len().saturating_add(output_variables.len()),
            output_variables.len().saturating_mul(128),
            node.span,
        )?;
        for (full_output_ordinal, (output, variable)) in
            transfer.outputs.iter().zip(output_variables).enumerate()
        {
            match output {
                Output::Input(index) => {
                    let input = inputs.get(usize::from(*index)).ok_or_else(|| {
                        error(
                            "K001",
                            "CPU bottom primitive references an absent source operand",
                            node.span,
                        )
                    })?;
                    logical.push(input.clone());
                }
                Output::Scalar => match &state.rows.terms[variable.ordinal].sort {
                    CpuBottomSort::CopyAlternatives => {
                        logical.push(BottomStackSlot::Copy(variable))
                    }
                    CpuBottomSort::Exact(sort) => {
                        let ty = data_sort(*sort, node.span)?;
                        if !self
                            .type_context
                            .capabilities_of(ty)
                            .map_err(|cause| error("K006", cause.to_string(), node.span))?
                            .copy
                        {
                            return Err(error(
                                "K001",
                                "CPU bottom scalar result is not universally Copy data",
                                node.span,
                            ));
                        }
                        // This is an exact declaration label for a proved
                        // scalar result, not an instruction, scalar bits, or a
                        // representative of a polymorphic operand.
                        let value = self.value(ty)?;
                        state.free.insert(
                            value.id,
                            CpuBottomTerm {
                                definition: CpuBottomDefinition::Algebra {
                                    source_node: node_id,
                                    full_output_ordinal,
                                },
                                sort: CpuBottomSort::Exact(value.ty),
                                value: Some(value),
                                roles: Vec::new(),
                            },
                        );
                        logical.push(BottomStackSlot::Exact(value));
                    }
                },
                Output::BufferOwner => {
                    return Err(error(
                        "K001",
                        "CPU bottom owner construction requires exact canonical operands",
                        node.span,
                    ));
                }
            }
        }
        Ok(true)
    }

    fn cpu_bottom_prepare_inner(
        &mut self,
        state: &mut CpuBottomBuilderState,
        node: &ast::Node,
        node_id: Option<usize>,
        stack: &mut Vec<Value>,
        locals: &mut BTreeMap<String, Value>,
    ) -> Result<bool, Diagnostic> {
        let node_id = node_id.ok_or_else(|| {
            error(
                "K001",
                "CPU bottom algebra has no original source node",
                node.span,
            )
        })?;
        let authority = self.cpu.ok_or_else(|| {
            error(
                "K001",
                "CPU bottom algebra lacks source type authority",
                node.span,
            )
        })?;
        state.rows.node(
            state.source_function,
            node_id,
            node,
            authority,
            self.type_context,
            self.mapping_budget,
        )?;
        let facts = authority.node_types(state.source_function, node)?;
        let mut suffix = Vec::new();
        let mut row = facts.before;
        let floor = loop {
            self.mapping_budget.charge(1, 64, node.span)?;
            match state.rows.rows.get(&row) {
                Some(CpuBottomRow::Push { prefix, variable }) => {
                    suffix.push(*variable);
                    row = *prefix;
                }
                Some(CpuBottomRow::Open {
                    source_row, dead, ..
                }) => {
                    if !dead {
                        return Err(error(
                            "K001",
                            "CPU bottom declaration cannot invent an ordinary open-row operand",
                            node.span,
                        ));
                    }
                    break Some(*source_row);
                }
                Some(CpuBottomRow::Empty) => break None,
                None => {
                    return Err(error(
                        "K001",
                        "CPU bottom row plan lost an authenticated prefix",
                        node.span,
                    ));
                }
            }
        };
        let mut logical = Vec::new();
        for variable in suffix {
            let term = &state.rows.terms[variable.ordinal];
            match &term.sort {
                CpuBottomSort::CopyAlternatives => logical.push(BottomStackSlot::Copy(variable)),
                CpuBottomSort::Exact(sort) => {
                    let sort = canonical_sort(self.cpu, *sort, node.span)?;
                    let value = if let Some(value) = stack.pop() {
                        if value.ty != sort {
                            return Err(error(
                                "K001",
                                "CPU bottom declaration changes an existing operand sort",
                                node.span,
                            ));
                        }
                        value
                    } else {
                        let floor = floor.ok_or_else(|| {
                            error(
                                "K001",
                                "CPU bottom missing operand has no authenticated dead-row floor",
                                node.span,
                            )
                        })?;
                        let ordinal = state.floor_ordinals.entry(floor).or_default();
                        let definition = CpuBottomDefinition::Open {
                            row: floor,
                            ordinal: *ordinal,
                        };
                        *ordinal = ordinal.checked_add(1).ok_or_else(|| {
                            error("K900", "CPU bottom floor namespace exhausted", node.span)
                        })?;
                        let value = self.value(sort)?;
                        state.free.insert(
                            value.id,
                            CpuBottomTerm {
                                definition,
                                sort: CpuBottomSort::Exact(sort),
                                value: Some(value),
                                roles: Vec::new(),
                            },
                        );
                        value
                    };
                    logical.push(BottomStackSlot::Exact(value));
                }
            }
        }
        logical.reverse();
        self.mapping_budget.charge(
            logical.len().saturating_mul(3),
            logical.len().saturating_mul(96),
            node.span,
        )?;
        let handled = match &node.kind {
            NodeKind::Let(name) if matches!(logical.last(), Some(BottomStackSlot::Copy(_))) => {
                let Some(BottomStackSlot::Copy(variable)) = logical.pop() else {
                    return Err(error(
                        "K001",
                        "CPU bottom Copy binding lost its exact variable",
                        node.span,
                    ));
                };
                locals.remove(name);
                state.copy_locals.insert(name.clone(), variable);
                true
            }
            NodeKind::Let(name) => {
                state.copy_locals.remove(name);
                false
            }
            NodeKind::Word(name) if state.copy_locals.contains_key(name) => {
                logical.push(BottomStackSlot::Copy(state.copy_locals[name]));
                true
            }
            NodeKind::Word(name) => {
                if let Some(primitive) = crate::primitive::Primitive::parse(name) {
                    self.cpu_bottom_primitive(state, node, node_id, primitive, &mut logical)?
                } else {
                    false
                }
            }
            _ => false,
        };
        for slot in &logical {
            if let BottomStackSlot::Exact(value) = slot {
                stack.push(*value);
            }
        }
        if handled {
            return Ok(true);
        }
        if logical
            .iter()
            .any(|slot| matches!(slot, BottomStackSlot::Copy(_)))
        {
            let exact_suffix = logical
                .iter()
                .rev()
                .take_while(|slot| matches!(slot, BottomStackSlot::Exact(_)))
                .count();
            let mut after_row = state.rows.nodes[&node_id];
            let mut after_exact = 0usize;
            while let Some(CpuBottomRow::Push { prefix, variable }) =
                state.rows.rows.get(&after_row)
            {
                match &state.rows.terms[variable.ordinal].sort {
                    CpuBottomSort::Exact(_) => after_exact += 1,
                    CpuBottomSort::CopyAlternatives => break,
                }
                after_row = *prefix;
            }
            if exact_suffix == 0
                && after_exact == 0
                && !matches!(node.kind, NodeKind::Push(_) | NodeKind::Trap)
            {
                return Err(error(
                    "K001",
                    "CPU bottom symbolic operand requires a supported universal Copy algebra operation",
                    node.span,
                ));
            }
        }
        Ok(false)
    }
}

pub(super) struct CpuBottomCleanupFragment {
    pub(super) blocks: Vec<BuildingBlock>,
    pub(super) entry: BlockId,
    pub(super) resume: BlockId,
    pub(super) semantic_sites: BTreeMap<(BlockId, usize), usize>,
    pub(super) semantic_ordinals: BTreeMap<(BlockId, usize), u32>,
    pub(super) retirement_ranges: BTreeMap<(BlockId, usize), CpuRetirementRange>,
    pub(super) cfg_origins: BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
}

/// Copy only the canonical cleanup between a genuine call's normal declaration
/// entry and its exact post-word phase. No call, allocation, owner producer, or
/// source operation is inferred or replayed from syntax.
#[allow(clippy::too_many_arguments)]
pub(super) fn clone_call_cleanup(
    base: &Function,
    start: BlockId,
    end: (BlockId, usize),
    first: BlockId,
    source_sites: &BTreeMap<(BlockId, usize), usize>,
    source_ordinals: &BTreeMap<(BlockId, usize), u32>,
    source_ranges: &BTreeMap<(BlockId, usize), CpuRetirementRange>,
    source_cfg: &BTreeMap<CpuOriginalCfgRole, CpuCfgEmission>,
    budget: &mut SourceMappingBudget,
    span: Span,
) -> Result<CpuBottomCleanupFragment, Diagnostic> {
    fn cleanup_cost(
        instruction: &Instruction,
        budget: &mut SourceMappingBudget,
    ) -> Result<(), Diagnostic> {
        let operands = match &instruction.kind {
            InstructionKind::ViewAdopt { .. }
            | InstructionKind::ViewEnd { .. }
            | InstructionKind::BufferDrop { .. }
            | InstructionKind::OwnerDrop { .. }
            | InstructionKind::FieldProjectEnd { .. }
            | InstructionKind::OctetProjectEnd { .. } => 2,
            InstructionKind::Cpu(
                operation @ (CpuInstruction::ControlAdopt { .. }
                | CpuInstruction::ControlEnd { .. }
                | CpuInstruction::CaptureRelease { .. }
                | CpuInstruction::ScopeDrain { .. }
                | CpuInstruction::ScopeExit { .. }
                | CpuInstruction::RegionRetire { .. }),
            ) => operation.arity().0,
            _ => {
                return Err(error(
                    "K001",
                    "CPU post-call cleanup contains a new or unrelated producer",
                    instruction.span,
                ));
            }
        };
        budget.charge(
            operands.saturating_add(1),
            std::mem::size_of::<Instruction>().saturating_add(operands.saturating_mul(128)),
            instruction.span,
        )
    }
    fn edge_target(
        edge: &mut Edge,
        ids: &BTreeMap<BlockId, BlockId>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        edge.target = *ids.get(&edge.target).ok_or_else(|| {
            error(
                "K001",
                "CPU cleanup edge leaves its authenticated canonical fragment",
                span,
            )
        })?;
        Ok(())
    }
    fn remap_terminator(
        original: &Terminator,
        ids: &BTreeMap<BlockId, BlockId>,
        span: Span,
    ) -> Result<Terminator, Diagnostic> {
        let mut terminator = original.clone();
        match &mut terminator {
            Terminator::CpuInvoke {
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => {
                for edge in normal
                    .iter_mut()
                    .chain(std::iter::once(failed))
                    .chain(cancelled.iter_mut())
                    .chain(std::iter::once(domain))
                {
                    edge_target(edge, ids, span)?;
                }
            }
            Terminator::CpuFailure { boundary, .. } => {
                *boundary = *ids.get(boundary).ok_or_else(|| {
                    error(
                        "K001",
                        "CPU cleanup failure lost its exact invoking operation",
                        span,
                    )
                })?;
            }
            Terminator::TagSwitch { cases, .. } => {
                for (_, edge) in cases {
                    edge_target(edge, ids, span)?;
                }
            }
            Terminator::Jump(edge) => edge_target(edge, ids, span)?,
            Terminator::Branch {
                then_edge,
                else_edge,
                ..
            } => {
                edge_target(then_edge, ids, span)?;
                edge_target(else_edge, ids, span)?;
            }
            Terminator::Return(_) | Terminator::Trap { .. } => {
                return Err(error(
                    "K001",
                    "CPU cleanup prefix reaches a function exit before its exact post-word phase",
                    span,
                ));
            }
        }
        Ok(terminator)
    }
    if first.0 < base.blocks.len() {
        return Err(error(
            "K001",
            "CPU cleanup clone would overwrite its historical source graph",
            span,
        ));
    }
    if base
        .blocks
        .get(end.0.0)
        .is_none_or(|block| block.id != end.0 || end.1 > block.instructions.len())
    {
        return Err(error(
            "K001",
            "CPU cleanup endpoint is not its exact original post-word instruction phase",
            span,
        ));
    }
    let mut seen = BTreeSet::new();
    let mut pending = vec![start];
    seen.insert(start);
    while let Some(id) = pending.pop() {
        budget.charge(1, 128, span)?;
        let block = base
            .blocks
            .get(id.0)
            .filter(|block| block.id == id)
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU post-call cleanup names a foreign canonical block",
                    span,
                )
            })?;
        let limit = if id == end.0 {
            end.1
        } else {
            block.instructions.len()
        };
        budget.charge(
            block.parameters.len(),
            block
                .parameters
                .len()
                .saturating_mul(std::mem::size_of::<Value>()),
            span,
        )?;
        for instruction in &block.instructions[..limit] {
            cleanup_cost(instruction, budget)?;
        }
        if id == end.0 {
            continue;
        }
        if let Terminator::CpuInvoke { operation, .. } = &block.terminator {
            cleanup_cost(operation, budget)?;
        }
        let mut visit = |edge: &Edge| -> Result<(), Diagnostic> {
            budget.charge(
                edge.arguments.len().saturating_add(1),
                edge.arguments
                    .len()
                    .saturating_mul(std::mem::size_of::<Value>())
                    .saturating_add(32),
                span,
            )?;
            if seen.insert(edge.target) {
                pending.push(edge.target);
            }
            Ok(())
        };
        match &block.terminator {
            Terminator::CpuInvoke {
                normal,
                failed,
                cancelled,
                domain,
                ..
            } => {
                for edge in normal
                    .iter()
                    .chain(std::iter::once(failed))
                    .chain(cancelled.iter())
                    .chain(std::iter::once(domain))
                {
                    visit(edge)?;
                }
            }
            Terminator::TagSwitch { cases, .. } => {
                for (_, edge) in cases {
                    visit(edge)?;
                }
            }
            Terminator::Jump(edge) => visit(edge)?,
            Terminator::Branch {
                then_edge,
                else_edge,
                ..
            } => {
                visit(then_edge)?;
                visit(else_edge)?;
            }
            Terminator::CpuFailure { .. } => {}
            Terminator::Return(_) | Terminator::Trap { .. } => {
                return Err(error(
                    "K001",
                    "CPU post-call cleanup does not end at its authenticated source phase",
                    span,
                ));
            }
        }
    }
    if !seen.contains(&end.0) {
        return Err(error(
            "K001",
            "CPU post-call cleanup cannot reach its original post-word phase",
            span,
        ));
    }
    let count = seen.len();
    if first.0.checked_add(count).is_none_or(|end| end > 16384) {
        return Err(error(
            "K900",
            "CPU cleanup declaration block budget exhausted",
            span,
        ));
    }
    budget.charge(count.saturating_mul(3), count.saturating_mul(192), span)?;
    let order = std::iter::once(start).chain(seen.iter().copied().filter(|id| *id != start));
    let ids: BTreeMap<_, _> = order
        .enumerate()
        .map(|(ordinal, original)| (original, BlockId(first.0 + ordinal)))
        .collect();
    let mut blocks = Vec::new();
    blocks.try_reserve_exact(count).map_err(|_| {
        error(
            "K900",
            "CPU cleanup declaration block allocation failed",
            span,
        )
    })?;
    blocks.resize_with(count, || BuildingBlock {
        parameters: Vec::new(),
        instructions: Vec::new(),
        terminator: None,
    });
    let mut semantic_sites = BTreeMap::new();
    let mut semantic_ordinals = BTreeMap::new();
    for (original_id, copied_id) in &ids {
        let original = &base.blocks[original_id.0];
        let limit = if *original_id == end.0 {
            end.1
        } else {
            original.instructions.len()
        };
        let copied = &mut blocks[copied_id.0 - first.0];
        if *original_id != start {
            copied.parameters.clone_from(&original.parameters);
        }
        copied
            .instructions
            .extend_from_slice(&original.instructions[..limit]);
        if *original_id != end.0 {
            copied.terminator = Some(remap_terminator(&original.terminator, &ids, span)?);
        }
        let semantic_count = limit.saturating_add(usize::from(
            *original_id != end.0 && matches!(original.terminator, Terminator::CpuInvoke { .. }),
        ));
        for instruction in 0..semantic_count {
            let old_site = (*original_id, instruction);
            let new_site = (*copied_id, instruction);
            match (source_sites.get(&old_site), source_ordinals.get(&old_site)) {
                (Some(node), Some(event)) => {
                    budget.charge(2, 96, span)?;
                    semantic_sites.insert(new_site, *node);
                    semantic_ordinals.insert(new_site, *event);
                }
                (None, None) => {}
                _ => {
                    return Err(error(
                        "K001",
                        "CPU cleanup clone lost its original constructor event",
                        span,
                    ));
                }
            }
        }
    }
    let mut retirement_ranges = BTreeMap::new();
    for (marker, range) in source_ranges {
        let Some(block) = ids.get(&marker.0) else {
            continue;
        };
        if marker.0 == end.0 && marker.1 >= end.1 {
            continue;
        }
        let phase = |phase: (BlockId, usize)| -> Result<(BlockId, usize), Diagnostic> {
            let block = *ids.get(&phase.0).ok_or_else(|| {
                error(
                    "K001",
                    "CPU cleanup clone splits an authenticated retirement span",
                    span,
                )
            })?;
            if phase.0 == end.0 && phase.1 > end.1 {
                return Err(error(
                    "K001",
                    "CPU cleanup clone truncates an authenticated retirement span",
                    span,
                ));
            }
            Ok((block, phase.1))
        };
        budget.charge(1, 96, span)?;
        retirement_ranges.insert(
            (*block, marker.1),
            CpuRetirementRange {
                entry: phase(range.entry)?,
                end: phase(range.end)?,
            },
        );
    }
    let resume = *ids.get(&end.0).ok_or_else(|| {
        error(
            "K001",
            "CPU cleanup clone lost its open post-word declaration phase",
            span,
        )
    })?;
    let cfg_origins = super::copy_original_cfg_fragment(base, end, &ids, source_cfg, budget, span)?;
    Ok(CpuBottomCleanupFragment {
        blocks,
        entry: first,
        resume,
        semantic_sites,
        semantic_ordinals,
        retirement_ranges,
        cfg_origins,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CpuBottomBoundary {
    NoNormalCall {
        receipts: Vec<crate::ownership::CpuNoNormalCallReceipt>,
    },
    TerminalInvoke {
        block: BlockId,
        instruction: usize,
    },
    ExcludedAlternative {
        receipt: crate::resources::CpuExcludedAlternativeReceipt,
    },
}

/// Only the producer can construct this binding. It authenticates declarations,
/// not a normal successor, completion, capture lease, or native storage permit.
#[derive(Clone, Debug)]
pub(crate) struct CpuBottomSourceBinding {
    invocation: Arc<()>,
    artifact: Arc<()>,
    source_function: usize,
    function: usize,
    node: usize,
    #[cfg(test)]
    original_blocks: usize,
    historical_blocks: usize,
}

impl CpuBottomSourceBinding {
    pub(crate) fn source_function(&self) -> usize {
        self.source_function
    }
    #[cfg(test)]
    pub(crate) fn original_block_count(&self) -> usize {
        self.original_blocks
    }
    pub(crate) fn historical_block_count(&self) -> usize {
        self.historical_blocks
    }
    pub(crate) fn matches_descriptor(&self, descriptor: &CpuBottomDescriptor<'_>) -> bool {
        Arc::ptr_eq(&self.invocation, &descriptor.region.source_invocation)
            && Arc::ptr_eq(&self.artifact, &descriptor.region.identity)
            && self.source_function == descriptor.source_function()
            && self.function == descriptor.function()
            && self.node == descriptor.source_node()
            && self.historical_blocks == descriptor.region.historical_blocks
    }
}

pub(crate) struct CpuBottomDescriptor<'s> {
    region: CpuOmittedRegion<'s>,
    context: CpuContinuationContext,
    boundary: CpuBottomBoundary,
    free_terms: Vec<CpuBottomTerm>,
    rows: CpuBottomRowPlan,
}

impl CpuBottomDescriptor<'_> {
    pub(crate) fn source_function(&self) -> usize {
        self.region.source_function
    }
    pub(crate) fn function(&self) -> usize {
        self.region.function
    }
    pub(crate) fn source_node(&self) -> usize {
        self.region.seed_node
    }
    pub(crate) fn actual(&self) -> &crate::ownership::ResourceCursor {
        &self.region.seed.checkpoint().cursor
    }
    pub(crate) fn checkpoint(&self) -> &TrapCheckpoint {
        self.region.seed.checkpoint()
    }
    pub(crate) fn context(&self) -> &CpuContinuationContext {
        &self.context
    }

    pub(crate) fn graph(&self) -> &Function {
        &self.region.graph
    }
    pub(crate) fn entry(&self) -> BlockId {
        self.region.entry
    }
    pub(crate) fn free_terms(&self) -> &[CpuBottomTerm] {
        &self.free_terms
    }
    pub(crate) fn row_plan(&self) -> &CpuBottomRowPlan {
        &self.rows
    }
    pub(crate) fn covered_nodes(&self) -> &BTreeSet<usize> {
        &self.region.covered_nodes
    }
    pub(crate) fn construction_work(&self) -> usize {
        self.region.construction_work
    }
    pub(crate) fn construction_bytes(&self) -> usize {
        self.region.construction_bytes
    }
    pub(crate) fn cpu_semantic_registry(&self) -> Arc<CpuSemanticRegistry> {
        self.region.cpu_semantic_registry()
    }

    #[cfg(test)]
    /// Conditional checking authority only; never a live selected outcome.
    pub(crate) fn excluded_alternative(
        &self,
    ) -> Option<&crate::resources::CpuExcludedAlternativeReceipt> {
        match &self.boundary {
            CpuBottomBoundary::ExcludedAlternative { receipt } => Some(receipt),
            _ => None,
        }
    }

    #[cfg(test)]
    /// Every correlated actual case must identify this same original call.
    /// The returned declaration row is not a normal result or an owner.
    pub(crate) fn no_normal_call(&self) -> Option<((usize, BlockId, usize), &Instruction)> {
        let CpuBottomBoundary::NoNormalCall { receipts } = &self.boundary else {
            return None;
        };
        let first = receipts.first()?;
        let site = first.site();
        if receipts
            .iter()
            .any(|receipt| receipt.site() != site || receipt.callee() != first.callee())
        {
            return None;
        }
        let call = self.graph().blocks.get(site.1)?.instruction_at(site.2)?;
        matches!(call.kind, InstructionKind::Call { .. })
            .then_some(((site.0, BlockId(site.1), site.2), call))
    }

    /// Absent original producers are not generally conditional outputs. Only
    /// this exact sealed call's complete ordered result declarations qualify.
    #[cfg(test)]
    pub(crate) fn no_normal_output(&self, value: ValueId) -> Option<CpuBottomDefinition> {
        let ((_, block, instruction), call) = self.no_normal_call()?;
        let InstructionKind::Call { outputs, .. } = &call.kind else {
            return None;
        };
        outputs
            .iter()
            .position(|output| output.id == value)
            .map(|full_output_ordinal| CpuBottomDefinition::Operation {
                block,
                instruction,
                full_output_ordinal,
            })
    }

    pub(crate) fn validate(
        &self,
        lowering: &SourceLowering<'_>,
        ir: &VerifiedProgram,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut crate::ownership::CursorBudget,
    ) -> Result<CpuBottomSourceBinding, Diagnostic> {
        lowering.validate_ir_binding(ir)?;
        let span = lowering
            .functions
            .get(&self.source_function())
            .and_then(|mapping| mapping.nodes.get(self.source_node()))
            .map_or(Span::default(), |node| node.span);
        if !std::ptr::eq(lowering.program, authority.program())
            || !Arc::ptr_eq(&lowering.source_invocation, &self.region.source_invocation)
        {
            return Err(error(
                "K001",
                "CPU bottom declaration belongs to another source invocation",
                span,
            ));
        }
        let original = ir.program.functions.get(self.function()).ok_or_else(|| {
            error(
                "K001",
                "CPU bottom declaration names no original KIR function",
                span,
            )
        })?;
        let mapping = lowering
            .functions
            .get(&self.source_function())
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU bottom declaration names no original source function",
                    span,
                )
            })?;
        if original.name != mapping.function.name
            || self.graph().inputs != original.inputs
            || self.graph().outputs != original.outputs
            || self.graph().input_modes != original.input_modes
            || self.graph().result_loans != original.result_loans
            || !self.graph().blocks.starts_with(&original.blocks)
            || self.region.historical_blocks < original.blocks.len()
            || self.region.historical_blocks > self.entry().0
            || self.region.historical_blocks >= self.graph().blocks.len()
            || !self.region.entry_bindings.is_empty()
            || !self
                .graph()
                .blocks
                .get(self.entry().0)
                .is_some_and(|block| block.parameters.is_empty())
        {
            return Err(error(
                "K001",
                "CPU bottom declaration changed its original interface or created live entry bindings",
                span,
            ));
        }
        budget
            .charge_metadata(self.free_terms.len(), 0, 0)
            .map_err(|cause| error(cause.code, cause.message, span))?;
        for term in &self.free_terms {
            match term.definition {
                CpuBottomDefinition::Open { row, .. } => {
                    if !matches!(
                        authority.row_fact(row)?,
                        crate::check::CpuNodeRowFact::Open { dead: true, .. }
                    ) {
                        return Err(error(
                            "K001",
                            "CPU bottom free operand is not from its original dead-row floor",
                            span,
                        ));
                    }
                }
                CpuBottomDefinition::Algebra {
                    source_node,
                    full_output_ordinal,
                } => {
                    let source = mapping.nodes.get(source_node).copied().ok_or_else(|| {
                        error(
                            "K001",
                            "CPU bottom scalar declaration has a foreign producer",
                            span,
                        )
                    })?;
                    let NodeKind::Word(name) = &source.kind else {
                        return Err(error(
                            "K001",
                            "CPU bottom scalar declaration has no original primitive",
                            source.span,
                        ));
                    };
                    let primitive = crate::primitive::Primitive::parse(name).ok_or_else(|| {
                        error(
                            "K001",
                            "CPU bottom scalar declaration producer is not a canonical primitive",
                            source.span,
                        )
                    })?;
                    let transfer = primitive.transfer();
                    if transfer.outputs.get(full_output_ordinal)
                        != Some(&crate::primitive::Output::Scalar)
                    {
                        return Err(error(
                            "K001",
                            "CPU bottom scalar declaration changes its full primitive output ordinal",
                            source.span,
                        ));
                    }
                    let mut row = authority.node_types(self.source_function(), source)?.after;
                    let mut sort = None;
                    for _ in full_output_ordinal..transfer.outputs.len() {
                        budget
                            .charge_metadata(1, 0, 0)
                            .map_err(|cause| error(cause.code, cause.message, source.span))?;
                        let crate::check::CpuNodeRowFact::Push {
                            prefix,
                            sort: current,
                        } = authority.row_fact(row)?
                        else {
                            return Err(error(
                                "K001",
                                "CPU bottom scalar declaration lost its entire original result row",
                                source.span,
                            ));
                        };
                        sort = Some(&**current);
                        row = *prefix;
                    }
                    let Some(crate::check::CpuNodeSortFact::Exact(expected)) = sort else {
                        return Err(error(
                            "K001",
                            "CPU bottom scalar label cannot represent an unresolved type variable",
                            source.span,
                        ));
                    };
                    let CpuBottomSort::Exact(actual) = term.sort else {
                        return Err(error(
                            "K001",
                            "CPU bottom scalar label changes its exact result sort",
                            source.span,
                        ));
                    };
                    if actual != *expected
                        || term.value.is_none_or(|value| value.ty != actual)
                        || !ir
                            .type_context()
                            .capabilities_of(data_sort(actual, source.span)?)
                            .map_err(|cause| error("K006", cause.to_string(), source.span))?
                            .copy
                    {
                        return Err(error(
                            "K001",
                            "CPU bottom scalar label lacks its exact Copy result proof",
                            source.span,
                        ));
                    }
                }
                CpuBottomDefinition::Input { .. }
                | CpuBottomDefinition::BlockParameter { .. }
                | CpuBottomDefinition::Operation { .. } => {}
            }
        }
        budget
            .charge_metadata(self.rows.continuations.len(), 0, 0)
            .map_err(|cause| error(cause.code, cause.message, span))?;
        for continuation in &self.rows.continuations {
            let source = mapping
                .nodes
                .get(continuation.source_node)
                .copied()
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU bottom continuation names a foreign source terminal",
                        span,
                    )
                })?;
            if authority
                .node_types(self.source_function(), source)?
                .continues
            {
                return Err(error(
                    "K001",
                    "CPU bottom conditional edge starts at an ordinary returning source node",
                    source.span,
                ));
            }
            let from = self
                .graph()
                .blocks
                .get(continuation.from.0)
                .filter(|block| block.id == continuation.from)
                .ok_or_else(|| {
                    error(
                        "K001",
                        "CPU bottom conditional edge has no original invocation block",
                        source.span,
                    )
                })?;
            if continuation.instruction_boundary != from.instructions.len().saturating_add(1)
                || !matches!(&from.terminator, Terminator::CpuInvoke { normal: None, operation, .. }
                    if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. })))
                || continuation.target.0 < self.entry().0
                || !self
                    .graph()
                    .blocks
                    .get(continuation.target.0)
                    .is_some_and(|block| {
                        block.id == continuation.target && block.parameters.is_empty()
                    })
            {
                return Err(error(
                    "K001",
                    "CPU bottom conditional edge changed its no-normal declaration boundary",
                    source.span,
                ));
            }
        }
        budget
            .charge_metadata(self.region.covered_nodes.len(), 0, 0)
            .map_err(|cause| error(cause.code, cause.message, span))?;
        for node in &self.region.covered_nodes {
            let source = mapping.nodes.get(*node).copied().ok_or_else(|| {
                error(
                    "K001",
                    "CPU bottom declaration has a foreign source node",
                    span,
                )
            })?;
            authority.node_types(self.source_function(), source)?;
        }
        let checkpoint = self.checkpoint();
        match &self.region.seed {
            CpuOmittedSeed::Original(actual) => {
                if !mapping
                    .cpu_sites
                    .values()
                    .chain(mapping.traps.values())
                    .chain(mapping.variant_entries.values())
                    .chain(mapping.cpu_calls.values())
                    .any(|known| std::ptr::eq(known, *actual))
                {
                    return Err(error(
                        "K001",
                        "CPU bottom checkpoint was not issued by the original Builder",
                        span,
                    ));
                }
            }
            CpuOmittedSeed::Hypothetical { invocation, .. } => {
                if !Arc::ptr_eq(invocation, &lowering.source_invocation) {
                    return Err(error(
                        "K001",
                        "CPU bottom hypothetical checkpoint belongs to another source invocation",
                        span,
                    ));
                }
            }
        }
        let registry = self.region.cpu_semantic_registry();
        match &self.boundary {
            CpuBottomBoundary::ExcludedAlternative { receipt } => {
                validate_excluded_boundary(
                    receipt,
                    &self.region.graph,
                    checkpoint,
                    self.function(),
                    self.source_function(),
                    self.source_node(),
                    mapping,
                    authority,
                    budget,
                    span,
                )?;
            }
            _ if bottom_boundary(
                &self.region.graph,
                checkpoint,
                self.function(),
                &registry,
                budget,
                span,
            )? != Some(self.boundary.clone()) =>
            {
                return Err(error(
                    "K001",
                    "CPU bottom boundary no longer matches its original nonexecuting phase",
                    span,
                ));
            }
            _ => {}
        }
        Ok(CpuBottomSourceBinding {
            invocation: Arc::clone(&self.region.source_invocation),
            artifact: Arc::clone(&self.region.identity),
            source_function: self.source_function(),
            function: self.function(),
            node: self.source_node(),
            #[cfg(test)]
            original_blocks: original.blocks.len(),
            historical_blocks: self.region.historical_blocks,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_excluded_boundary(
    receipt: &crate::resources::CpuExcludedAlternativeReceipt,
    graph: &Function,
    checkpoint: &TrapCheckpoint,
    function: usize,
    source_function: usize,
    source_node: usize,
    mapping: &SourceFunction<'_>,
    authority: &crate::check::CpuSourceAuthority<'_>,
    budget: &mut crate::ownership::CursorBudget,
    span: Span,
) -> Result<(), Diagnostic> {
    let source = mapping.nodes.get(source_node).ok_or_else(|| {
        error(
            "K001",
            "CPU excluded alternative has a foreign source node",
            span,
        )
    })?;
    let NodeKind::Cpu(ast::CpuOperation::Match { kind, arms }) = &source.kind else {
        return Err(error(
            "K001",
            "CPU excluded alternative is not an original control match",
            span,
        ));
    };
    authority.node_types(source_function, source)?;
    if checkpoint.kind != CpuCheckpointKind::Variant
        || *kind != receipt.kind()
        || receipt.alternative() >= arms.len()
        || checkpoint.stack.last() != Some(&receipt.input())
        || !receipt
            .matches_checkpoint(
                function,
                source_function,
                source_node,
                graph,
                checkpoint,
                budget,
            )
            .map_err(|cause| error(cause.code, cause.message, span))?
    {
        return Err(error(
            "K001",
            "CPU excluded alternative changed its exact producer, ordered pack or source checkpoint",
            span,
        ));
    }
    let rows = cpu_match_rows(
        authority,
        authority.source_types().context(),
        *kind,
        receipt.input().ty,
        span,
    )?;
    if rows.len() != arms.len() || rows[receipt.alternative()].as_slice() != receipt.outputs() {
        return Err(error(
            "K001",
            "CPU excluded alternative lost its complete original ordered result pack",
            span,
        ));
    }
    Ok(())
}

fn bottom_boundary(
    graph: &Function,
    checkpoint: &TrapCheckpoint,
    function: usize,
    registry: &CpuSemanticRegistry,
    budget: &mut crate::ownership::CursorBudget,
    span: Span,
) -> Result<Option<CpuBottomBoundary>, Diagnostic> {
    let block = graph
        .blocks
        .get(checkpoint.block.0)
        .filter(|block| block.id == checkpoint.block)
        .ok_or_else(|| {
            error(
                "K001",
                "CPU bottom boundary names no original Builder block",
                span,
            )
        })?;
    if checkpoint.kind == CpuCheckpointKind::Terminal {
        if checkpoint.instruction_boundary != block.instructions.len().saturating_add(1)
            || !matches!(&block.terminator, Terminator::CpuInvoke { normal: None, operation, .. }
                if matches!(operation.kind, InstructionKind::Cpu(CpuInstruction::Trap | CpuInstruction::ErrorPropagate { .. })))
        {
            return Err(error(
                "K001",
                "CPU bottom terminal lacks its genuine no-normal invocation",
                span,
            ));
        }
        return Ok(Some(CpuBottomBoundary::TerminalInvoke {
            block: block.id,
            instruction: block.instructions.len(),
        }));
    }
    let Some(receipts) = checkpoint
        .cursor
        .cpu_no_normal_call_receipts(budget)
        .map_err(|cause| error(cause.code, cause.message, span))?
    else {
        if !checkpoint.cursor.source_may_return() {
            return Err(error(
                "K001",
                "CPU nonreturn checkpoint lacks a sealed exact no-normal call receipt",
                span,
            ));
        }
        return Ok(None);
    };
    if receipts.is_empty() {
        return Err(error(
            "K001",
            "CPU no-normal call receipt has no correlated source case",
            span,
        ));
    }
    let continuation = checkpoint
        .call_continuation()
        .filter(|continuation| {
            checkpoint.kind == CpuCheckpointKind::CallContinuation
                && continuation.matches_checkpoint(
                    graph,
                    checkpoint.block,
                    checkpoint.instruction_boundary,
                    &checkpoint.stack,
                )
        })
        .ok_or_else(|| {
            error(
                "K001",
                "CPU no-normal receipt lost its earliest genuine post-call checkpoint",
                span,
            )
        })?;
    let first = &receipts[0];
    for receipt in &receipts {
        let (caller, block, instruction) = receipt.site();
        let call = graph
            .blocks
            .get(block)
            .and_then(|block| block.instruction_at(instruction))
            .ok_or_else(|| {
                error(
                    "K001",
                    "CPU no-normal receipt has no original source call instruction",
                    span,
                )
            })?;
        let InstructionKind::Call { callee, .. } = &call.kind else {
            return Err(error(
                "K001",
                "CPU no-normal receipt does not name a genuine source call",
                span,
            ));
        };
        if caller != function
            || receipt.site() != first.site()
            || receipt.callee() != first.callee()
            || continuation.call_site() != (BlockId(block), instruction)
            || registry
                .functions
                .get(&receipt.callee())
                .is_none_or(|record| record.name != *callee)
        {
            return Err(error(
                "K001",
                "CPU no-normal receipt names another source caller or callee",
                span,
            ));
        }
    }
    Ok(Some(CpuBottomBoundary::NoNormalCall { receipts }))
}

fn bottom_definitions(
    graph: &Function,
    budget: &mut SourceMappingBudget,
    span: Span,
) -> Result<BTreeMap<ValueId, (Value, CpuBottomDefinition)>, Diagnostic> {
    let mut definitions = BTreeMap::new();
    let entry = graph
        .blocks
        .get(graph.entry.0)
        .ok_or_else(|| error("K001", "CPU bottom original function has no entry", span))?;
    for (ordinal, value) in entry.parameters.iter().copied().enumerate() {
        budget.charge(1, 96, span)?;
        definitions.insert(value.id, (value, CpuBottomDefinition::Input { ordinal }));
    }
    // Invoke outputs are operation declarations, never synthetic block inputs.
    for block in &graph.blocks {
        for (instruction, operation) in block.semantic_instructions().enumerate() {
            for (full_output_ordinal, value) in operation.kind.outputs().into_iter().enumerate() {
                budget.charge(1, 96, span)?;
                let definition = CpuBottomDefinition::Operation {
                    block: block.id,
                    instruction,
                    full_output_ordinal,
                };
                if definitions.insert(value.id, (value, definition)).is_some() {
                    return Err(error(
                        "K001",
                        "CPU bottom operation redeclares an original value",
                        span,
                    ));
                }
            }
        }
    }
    for block in &graph.blocks {
        for (ordinal, value) in block.parameters.iter().copied().enumerate() {
            budget.charge(1, 96, span)?;
            if let Some((known, _)) = definitions.get(&value.id) {
                if known.ty != value.ty {
                    return Err(error(
                        "K001",
                        "CPU bottom parameter changes an operation output sort",
                        span,
                    ));
                }
            } else {
                definitions.insert(
                    value.id,
                    (
                        value,
                        CpuBottomDefinition::BlockParameter {
                            block: block.id,
                            ordinal,
                        },
                    ),
                );
            }
        }
    }
    Ok(definitions)
}

impl<'a> SourceLowering<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_cpu_omitted_region<'s>(
        &'s self,
        base: &Function,
        mapping: &SourceFunction<'a>,
        source_function: usize,
        function: usize,
        node: usize,
        semantic_sites: &BTreeMap<(BlockId, usize), usize>,
        semantic_ordinals: &BTreeMap<(BlockId, usize), u32>,
        semantic_registry: &Arc<CpuSemanticRegistry>,
        seed: CpuOmittedSeed<'s>,
        excluded: Option<crate::resources::CpuExcludedAlternativeReceipt>,
        context: &crate::type_context::TypeContext,
        signatures: &BTreeMap<String, crate::check::Signature>,
        limits: &crate::source::Limits,
        authority: &crate::check::CpuSourceAuthority<'_>,
        budget: &mut SourceMappingBudget,
    ) -> Result<CpuOmittedArtifact<'s>, Diagnostic> {
        let initial_work = budget.nodes;
        let initial_bytes = budget.bytes;
        let source = mapping.nodes.get(node).copied().ok_or_else(|| {
            error(
                "K001",
                "CPU omitted checkpoint lacks its original node",
                mapping.function.span,
            )
        })?;
        authority.node_types(source_function, source)?;
        let mut boundary_budget = crate::ownership::CursorBudget::new(
            budget.max_nodes,
            budget.max_nodes.saturating_mul(8),
            budget.max_bytes,
        );
        let boundary = if let Some(receipt) = excluded {
            validate_excluded_boundary(
                &receipt,
                base,
                seed.checkpoint(),
                function,
                source_function,
                node,
                mapping,
                authority,
                &mut boundary_budget,
                source.span,
            )?;
            let (work, bytes) = receipt
                .copy_cost()
                .map_err(|cause| error(cause.code, cause.message, source.span))?;
            budget.charge(work.saturating_add(1), bytes, source.span)?;
            Some(CpuBottomBoundary::ExcludedAlternative { receipt })
        } else {
            bottom_boundary(
                base,
                seed.checkpoint(),
                function,
                semantic_registry,
                &mut boundary_budget,
                source.span,
            )?
        };
        if let Some(CpuBottomBoundary::NoNormalCall { receipts }) = &boundary {
            budget.charge(
                receipts.len(),
                receipts.len().saturating_mul(256),
                source.span,
            )?;
        }
        let mut region = self.build_cpu_omitted_graph(
            base,
            mapping,
            source_function,
            function,
            node,
            semantic_sites,
            semantic_ordinals,
            semantic_registry,
            seed,
            context,
            signatures,
            limits,
            authority,
            budget,
            boundary.is_some(),
        )?;
        let Some(boundary) = boundary else {
            return Ok(CpuOmittedArtifact::Live(Box::new(region)));
        };
        let state = region.bottom.take().ok_or_else(|| {
            error(
                "K001",
                "CPU bottom graph lost its declaration algebra",
                source.span,
            )
        })?;
        let mut rows = state.rows;
        for node_id in &region.covered_nodes {
            rows.node(
                source_function,
                *node_id,
                mapping.nodes[*node_id],
                authority,
                context,
                budget,
            )?;
        }
        let definitions = bottom_definitions(&region.graph, budget, source.span)?;
        let mut terms = BTreeMap::<ValueId, CpuBottomTerm>::new();
        let checkpoint = region.seed.checkpoint();
        let snapshot = checkpoint.cpu_snapshot.as_ref().ok_or_else(|| {
            error(
                "K001",
                "CPU bottom lacks its original Builder role snapshot",
                source.span,
            )
        })?;
        let values = checkpoint
            .locals
            .values()
            .chain(&checkpoint.stack)
            .chain(&checkpoint.cleanup_owned)
            .copied()
            .map(|value| (None, value))
            .chain(
                snapshot
                    .role_values()
                    .map(|(role, value)| (Some(role), value)),
            );
        for (role, value) in values {
            budget.charge(1, 128, source.span)?;
            let (known, definition) = definitions.get(&value.id).ok_or_else(|| {
                error(
                    "K001",
                    "CPU bottom free declaration has no original producer",
                    source.span,
                )
            })?;
            if known.ty != value.ty {
                return Err(error(
                    "K001",
                    "CPU bottom free declaration changes its original sort",
                    source.span,
                ));
            }
            let term = terms.entry(value.id).or_insert_with(|| CpuBottomTerm {
                definition: *definition,
                sort: CpuBottomSort::Exact(value.ty),
                value: Some(value),
                roles: Vec::new(),
            });
            if let Some(role) = role
                && !term.roles.contains(&role)
            {
                term.roles.push(role);
            }
        }
        terms.extend(state.free);
        let mut context_budget = crate::ownership::CursorBudget::new(
            budget.max_nodes,
            budget.max_nodes.saturating_mul(8),
            budget.max_bytes,
        );
        let original_context = region
            .seed_context(&mut context_budget)
            .map_err(|cause| error(cause.code, cause.message, source.span))?;
        let (context_work, context_bytes) = original_context
            .copy_cost()
            .map_err(|cause| error(cause.code, cause.message, source.span))?;
        budget.charge(context_work, context_bytes, source.span)?;
        region.construction_work = budget.nodes.saturating_sub(initial_work);
        region.construction_bytes = budget.bytes.saturating_sub(initial_bytes);
        Ok(CpuOmittedArtifact::Bottom(Box::new(CpuBottomDescriptor {
            region,
            context: original_context,
            boundary,
            free_terms: terms.into_values().collect(),
            rows,
        })))
    }
}
