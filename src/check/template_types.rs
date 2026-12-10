//! Exact original type occurrences for one registered universal source job.
//! Imports transport type facts only; they create no resource or loan authority.
use super::*;
use crate::check::CpuOriginalHelperResultTypePermit;
use crate::check::CpuTemplateSourceFacts;
use crate::infer::{CpuFrozenTypeProjection, FrozenRow, FrozenRows, FrozenSortImport};
use std::sync::Arc;

// The frozen DAG is shared; diagnostic formatting never expands it.
pub(crate) struct CpuOriginalJobInterface {
    source: usize,
    declaration: usize,
    rows: Arc<FrozenRows>,
    substitution: crate::infer::FrozenSubstitution,
    parameters: Vec<Ty>,
    parameter_imports: Vec<FrozenSortImport>,
    inputs: Vec<FrozenSortImport>,
    outputs: Vec<FrozenSortImport>,
    modes: Vec<ParameterMode>,
    relations: Vec<Option<crate::ast::ResultLoan>>,
    effects: Option<crate::effects::EffectSet>,
}

impl std::fmt::Debug for CpuOriginalJobInterface {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("CpuOriginalJobInterface")
            .field("declaration", &self.declaration)
            .field("parameters", &self.parameters)
            .field("parameter_imports", &self.parameter_imports)
            .field("inputs", &self.inputs)
            .field("outputs", &self.outputs)
            .field("modes", &self.modes)
            .field("relations", &self.relations)
            .field("effects", &self.effects)
            .finish()
    }
}

impl PartialEq for CpuOriginalJobInterface {
    fn eq(&self, other: &Self) -> bool {
        fn same(left: &[FrozenSortImport], right: &[FrozenSortImport]) -> bool {
            left.len() == right.len()
                && left.iter().zip(right).all(|(a, b)| {
                    a.source_index() == b.source_index()
                        && a.same_source_sort(b)
                        && a.sort() == b.sort()
                })
        }
        self.source == other.source
            && self.declaration == other.declaration
            && Arc::ptr_eq(&self.rows, &other.rows)
            && self.parameters == other.parameters
            && self.substitution == other.substitution
            && same(&self.parameter_imports, &other.parameter_imports)
            && same(&self.inputs, &other.inputs)
            && same(&self.outputs, &other.outputs)
            && self.modes == other.modes
            && self.relations == other.relations
            && self.effects == other.effects
    }
}
impl Eq for CpuOriginalJobInterface {}

impl CpuOriginalJobInterface {
    pub(crate) fn source_matches(&self, source: &SourceProgram) -> bool {
        // The private constructor validates the immutable frozen context once.
        self.source == source as *const SourceProgram as usize
    }
    pub(crate) fn rows(&self) -> &Arc<FrozenRows> {
        &self.rows
    }
    pub(crate) fn declaration(&self) -> usize {
        self.declaration
    }
    pub(crate) fn substitution(&self) -> &crate::infer::FrozenSubstitution {
        &self.substitution
    }
    pub(crate) fn parameter_imports(&self) -> &[FrozenSortImport] {
        &self.parameter_imports
    }
    pub(crate) fn input_imports(&self) -> &[FrozenSortImport] {
        &self.inputs
    }
    pub(crate) fn output_imports(&self) -> &[FrozenSortImport] {
        &self.outputs
    }
    pub(crate) fn modes(&self) -> &[ParameterMode] {
        &self.modes
    }
    pub(crate) fn relations(&self) -> &[Option<crate::ast::ResultLoan>] {
        &self.relations
    }
    pub(crate) fn effects(&self) -> Option<crate::effects::EffectSet> {
        self.effects
    }
    pub(crate) fn comparison_work(&self) -> usize {
        self.parameters
            .len()
            .saturating_add(self.parameter_imports.len())
            .saturating_add(self.inputs.len())
            .saturating_add(self.outputs.len())
            .saturating_add(self.modes.len())
            .saturating_add(self.relations.iter().fold(1usize, |n, relation| {
                n.saturating_add(
                    relation
                        .as_ref()
                        .map_or(1, |relation| relation.path.len().saturating_add(3)),
                )
            }))
    }
}

pub(super) struct CpuFrozenJobImports {
    interface: std::rc::Rc<CpuOriginalJobInterface>,
    binders: Vec<(BinderId, Ty)>,
    cache: BTreeMap<usize, Ty>,
}

pub(super) struct CpuFrozenRowCheck {
    pub(super) source: usize,
    pub(super) declaration: usize,
    pub(super) row: usize,
    pub(super) open_prefix: Option<(crate::infer::Row, usize, bool)>,
    pub(super) sorts: Vec<FrozenSortImport>,
}

impl CpuFrozenJobImports {
    pub(super) fn new(
        source: &SourceProgram,
        facts: &CpuTemplateSourceFacts<'_>,
        signature: &CallSignature,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<Self, Diagnostic> {
        if !facts.rows().matches_source_context(source) {
            return Err(error(
                "original Job types belong to another source context",
                span,
            ));
        }
        let declaration = signature.declaration;
        let parameters = &signature.parameters;
        let bounds = match source.declarations.get(declaration) {
            Some(Declaration::Function(_)) if parameters.is_empty() => &[][..],
            Some(Declaration::GenericWord(word)) if word.binders.len() == parameters.len() => {
                word.binders.as_slice()
            }
            Some(_) => {
                return Err(error(
                    "original Job has the wrong ordered generic arguments",
                    span,
                ));
            }
            None => return Err(error("original Job declaration is absent", span)),
        };
        let decl = u32::try_from(declaration)
            .map_err(|_| error("original Job declaration exceeds binder namespace", span))?;
        let bytes = parameters
            .len()
            .checked_mul(std::mem::size_of::<(BinderId, Ty)>())
            .ok_or_else(|| error("original Job substitution size overflow", span))?;
        budget
            .charge_metadata(parameters.len().saturating_add(1), parameters.len(), bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let mut binders = Vec::new();
        binders
            .try_reserve_exact(parameters.len())
            .map_err(|_| error("original Job substitution reservation failed", span))?;
        for (ordinal, (parameter, bound)) in parameters.iter().zip(bounds).enumerate() {
            let binder = BinderId {
                declaration: decl,
                ordinal: u8::try_from(ordinal)
                    .map_err(|_| error("original Job binder exceeds source namespace", span))?,
            };
            if facts.rows().binder_bounds().get(&binder) != Some(&bound.bounds) {
                return Err(error(
                    "original Job binder lacks its exact frozen source bounds",
                    span,
                ));
            }
            for capability in bound.bounds.facts() {
                if !solver.proves_capability(*parameter, capability, span)? {
                    return Err(error(
                        "original Job substitution does not prove every source bound",
                        span,
                    ));
                }
            }
            binders.push((binder, *parameter));
        }
        let rows = facts.retained_rows();
        let substitution = solver.frozen_substitution(&rows, &binders, span)?;
        let mut cache = BTreeMap::new();
        let interface = facts.function_types(source, declaration)?;
        if interface.inputs().len() != signature.inputs.len()
            || interface.outputs().len() != signature.outputs.len()
            || interface.parameter_sorts().len() != parameters.len()
        {
            return Err(error(
                "registered Job omits part of its original interface",
                span,
            ));
        }
        let parameter_imports = Self::import_interface(
            &rows,
            &binders,
            &mut cache,
            interface.parameter_sorts(),
            parameters,
            solver,
            budget,
            span,
        )?;
        let inputs = Self::import_interface(
            &rows,
            &binders,
            &mut cache,
            interface.inputs(),
            &signature.inputs,
            solver,
            budget,
            span,
        )?;
        let outputs = Self::import_interface(
            &rows,
            &binders,
            &mut cache,
            interface.outputs(),
            &signature.outputs,
            solver,
            budget,
            span,
        )?;
        for (ordinal, mode) in signature.modes.iter().enumerate() {
            if interface.input_mode(ordinal) != Some(*mode) {
                return Err(error(
                    "registered Job changes its original input mode",
                    span,
                ));
            }
        }
        for (ordinal, relation) in signature.relations.iter().enumerate() {
            if interface.result_loan(ordinal) != relation.as_ref() {
                return Err(error(
                    "registered Job changes its original result loan",
                    span,
                ));
            }
        }
        let effects = match &source.declarations[declaration] {
            Declaration::Function(function) => function.declared_effects,
            Declaration::GenericWord(word) => Some(word.declared_effects),
        };
        fn retain<T: Clone>(
            values: &[T],
            budget: &mut o::CursorBudget,
            span: Span,
        ) -> Result<Vec<T>, Diagnostic> {
            let bytes = values
                .len()
                .checked_mul(std::mem::size_of::<T>())
                .ok_or_else(|| error("original Job interface metadata overflow", span))?;
            budget
                .charge_metadata(values.len(), values.len(), bytes)
                .map_err(|cause| cursor_error(cause, span))?;
            let mut retained = Vec::new();
            retained
                .try_reserve_exact(values.len())
                .map_err(|_| error("original Job interface reservation failed", span))?;
            retained.extend_from_slice(values);
            Ok(retained)
        }
        for relation in signature.relations.iter().flatten() {
            budget
                .charge_metadata(
                    relation.path.len(),
                    relation.path.len(),
                    relation
                        .path
                        .len()
                        .saturating_mul(std::mem::size_of::<LoanPathStep>()),
                )
                .map_err(|cause| cursor_error(cause, span))?;
        }
        let parameters = retain(parameters, budget, span)?;
        let modes = retain(&signature.modes, budget, span)?;
        let relations = retain(&signature.relations, budget, span)?;
        budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<CpuOriginalJobInterface>()
                    .saturating_add(2 * std::mem::size_of::<usize>()),
            )
            .map_err(|cause| cursor_error(cause, span))?;
        Ok(Self {
            interface: std::rc::Rc::new(CpuOriginalJobInterface {
                source: source as *const SourceProgram as usize,
                declaration,
                rows,
                substitution,
                parameters,
                parameter_imports,
                inputs,
                outputs,
                modes,
                relations,
                effects,
            }),
            binders,
            cache,
        })
    }

    fn source_matches(&self, source: &SourceProgram, declaration: usize) -> bool {
        self.interface.source_matches(source) && self.interface.declaration == declaration
    }

    pub(super) fn original_interface(&self) -> &std::rc::Rc<CpuOriginalJobInterface> {
        &self.interface
    }

    fn import(
        &mut self,
        index: usize,
        solver: &mut Solver,
        span: Span,
    ) -> Result<FrozenSortImport, Diagnostic> {
        solver.frozen_sort_import_instantiated(
            &self.interface.rows,
            index,
            &mut self.cache,
            &self.binders,
            span,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn import_interface(
        rows: &Arc<FrozenRows>,
        binders: &[(BinderId, Ty)],
        cache: &mut BTreeMap<usize, Ty>,
        original: &[usize],
        actual: &[Ty],
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<Vec<FrozenSortImport>, Diagnostic> {
        let bytes = original
            .len()
            .checked_mul(std::mem::size_of::<FrozenSortImport>())
            .ok_or_else(|| error("original interface import size overflow", span))?;
        budget
            .charge_metadata(original.len(), original.len(), bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let mut witnesses = Vec::new();
        witnesses
            .try_reserve_exact(original.len())
            .map_err(|_| error("original interface import reservation failed", span))?;
        for (index, actual) in original.iter().zip(actual) {
            let witness =
                solver.frozen_sort_import_instantiated(rows, *index, cache, binders, span)?;
            if !solver.matches_frozen_import(rows, &witness, *actual, span)? {
                return Err(error(
                    "registered Job differs from its original substituted interface",
                    span,
                ));
            }
            witnesses.push(witness);
        }
        Ok(witnesses)
    }

    fn check_row(
        &mut self,
        row: usize,
        values: &mut [Value],
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<CpuFrozenRowCheck, Diagnostic> {
        let mut current = row;
        let mut count = 0usize;
        let mut open_prefix = None;
        let mut remaining = values.len();
        loop {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            match self.interface.rows.rows().get(current).copied() {
                Some(FrozenRow::Push { prefix, .. }) => {
                    remaining = remaining.checked_sub(1).ok_or_else(|| {
                        error("source stack lacks an original frozen row operand", span)
                    })?;
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| error("original frozen row length overflow", span))?;
                    current = prefix;
                }
                Some(FrozenRow::Empty) if remaining == 0 => break,
                Some(FrozenRow::Empty) => {
                    return Err(error("source stack exceeds its original closed row", span));
                }
                Some(FrozenRow::Open { identity, dead }) => {
                    open_prefix = Some((identity, remaining, dead));
                    break;
                }
                None => {
                    return Err(error(
                        "original row is outside its frozen source graph",
                        span,
                    ));
                }
            }
        }
        let bytes = count
            .checked_mul(std::mem::size_of::<FrozenSortImport>())
            .ok_or_else(|| error("original row import size overflow", span))?;
        budget
            .charge_metadata(count, count, bytes)
            .map_err(|cause| cursor_error(cause, span))?;
        let mut sorts = Vec::new();
        sorts
            .try_reserve_exact(count)
            .map_err(|_| error("original row import reservation failed", span))?;
        current = row;
        let mut position = values.len();
        while let Some(FrozenRow::Push { prefix, sort }) =
            self.interface.rows.rows().get(current).copied()
        {
            position -= 1;
            let witness = self.import(sort, solver, span)?;
            let value = &mut values[position];
            let actual = match value.ty {
                Some(actual) => actual,
                None if matches!(value.data, Data::Copy)
                    && solver.proves_copy(witness.sort(), span)? =>
                {
                    // Attach the exact original type, not a scalar definition,
                    // owner, representative type, or executable permission.
                    value.ty = Some(witness.sort());
                    witness.sort()
                }
                None => {
                    return Err(error(
                        "source operand lacks its original inferred type",
                        span,
                    ));
                }
            };
            if !solver.matches_frozen_import(&self.interface.rows, &witness, actual, span)? {
                return Err(error(
                    "source operand differs from its original Job substitution",
                    span,
                ));
            }
            sorts.push(witness);
            current = prefix;
        }
        sorts.reverse();
        Ok(CpuFrozenRowCheck {
            source: self.interface.source,
            declaration: self.interface.declaration,
            row,
            open_prefix,
            sorts,
        })
    }

    fn bind_value_original_type(
        &self,
        value: &mut Value,
        root: FrozenSortImport,
        projection: &mut Vec<CpuFrozenTypeProjection>,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if projection.len() >= 128 {
            return Err(error(
                "original value type projection depth exhausted",
                span,
            ));
        }
        let actual = value
            .ty
            .ok_or_else(|| error("original value lacks its inferred source type", span))?;
        let binding = solver.frozen_bottom_type_binding(
            Arc::clone(&self.interface.rows),
            root,
            projection,
            actual,
            budget,
            span,
        )?;
        if let Some(previous) = &value.original_type {
            solver.require_same_frozen_bottom_type(previous, &binding, span)?;
        }
        budget
            .charge_metadata(1, 1, 2 * std::mem::size_of::<usize>())
            .map_err(|cause| cursor_error(cause, span))?;
        value.original_type = Some(std::rc::Rc::new(binding));
        if let Data::Record(fields) = &mut value.data {
            for (ordinal, field) in fields.iter_mut().enumerate() {
                budget
                    .charge_metadata(1, 1, std::mem::size_of::<CpuFrozenTypeProjection>())
                    .map_err(|cause| cursor_error(cause, span))?;
                projection
                    .try_reserve(1)
                    .map_err(|_| error("original field type path reservation failed", span))?;
                projection.push(CpuFrozenTypeProjection::RecordField(ordinal));
                let result =
                    self.bind_value_original_type(field, root, projection, solver, budget, span);
                projection.pop();
                result?;
            }
        }
        Ok(())
    }

    pub(super) fn annotate_interface(
        &self,
        values: &mut [Value],
        output: bool,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let roots = if output {
            &self.interface.outputs
        } else {
            &self.interface.inputs
        };
        if values.len() != roots.len() {
            return Err(error(
                "source values do not cover their exact original interface",
                span,
            ));
        }
        let mut projection = Vec::new();
        for (value, root) in values.iter_mut().zip(roots) {
            self.bind_value_original_type(value, *root, &mut projection, solver, budget, span)?;
        }
        Ok(())
    }

    pub(super) fn annotate_original_row(
        &mut self,
        row: usize,
        values: &mut [Value],
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<CpuFrozenRowCheck, Diagnostic> {
        let checked = self.check_row(row, values, solver, budget, span)?;
        let base = values
            .len()
            .checked_sub(checked.sorts.len())
            .ok_or_else(|| error("original value witness exceeds its checked row", span))?;
        let mut projection = Vec::new();
        for (value, root) in values[base..].iter_mut().zip(checked.sorts.iter().copied()) {
            self.bind_value_original_type(value, root, &mut projection, solver, budget, span)?;
        }
        Ok(checked)
    }

    fn authorized_helper_result_import(
        &mut self,
        source: &SourceProgram,
        facts: &CpuTemplateSourceFacts<'_>,
        permit: &CpuOriginalHelperResultTypePermit,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<FrozenSortImport, Diagnostic> {
        if !permit.matches_source(source)
            || !self.source_matches(source, self.interface.declaration)
            || !std::ptr::eq(self.interface.rows.as_ref(), facts.rows())
        {
            return Err(error("helper result crosses its original frozen Job", span));
        }
        facts.node_types(source, self.interface.declaration, permit.original_node())?;
        let original = facts.node_types(source, self.interface.declaration, permit.row_node())?;
        let mut row = if permit.row_is_after() {
            original.after
        } else {
            original.before
        };
        let mut depth = permit.after_depth();
        let sort = loop {
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|cause| cursor_error(cause, span))?;
            let Some(FrozenRow::Push { prefix, sort }) =
                self.interface.rows.rows().get(row).copied()
            else {
                return Err(error(
                    "authorized helper result is outside its original typed row",
                    span,
                ));
            };
            if depth == 0 {
                break sort;
            }
            depth -= 1;
            row = prefix;
        };
        self.import(sort, solver, span)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn annotate_helper_result(
        &mut self,
        source: &SourceProgram,
        facts: &CpuTemplateSourceFacts<'_>,
        permit: &CpuOriginalHelperResultTypePermit,
        value: &mut Value,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let witness =
            self.authorized_helper_result_import(source, facts, permit, solver, budget, span)?;
        let actual = match value.ty {
            Some(actual) => actual,
            None if matches!(value.data, Data::Copy)
                && solver.proves_copy(witness.sort(), span)? =>
            {
                value.ty = Some(witness.sort());
                witness.sort()
            }
            None => {
                return Err(error(
                    "helper result lacks its actual inferred source type",
                    span,
                ));
            }
        };
        if !solver.matches_frozen_import(&self.interface.rows, &witness, actual, span)? {
            return Err(error(
                "helper result differs from its exact original row substitution",
                span,
            ));
        }
        self.bind_value_original_type(value, witness, &mut Vec::new(), solver, budget, span)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn annotate_node(
        &mut self,
        source: &SourceProgram,
        facts: &CpuTemplateSourceFacts<'_>,
        node: &Node,
        values: &mut [Value],
        after: bool,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
    ) -> Result<CpuFrozenRowCheck, Diagnostic> {
        if !self.source_matches(source, self.interface.declaration)
            || !std::ptr::eq(self.interface.rows.as_ref(), facts.rows())
        {
            return Err(error(
                "source node crosses its original frozen Job",
                node.span,
            ));
        }
        let original = facts.node_types(source, self.interface.declaration, node)?;
        self.annotate_original_row(
            if after {
                original.after
            } else {
                original.before
            },
            values,
            solver,
            budget,
            node.span,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn annotate_block(
        &mut self,
        source: &SourceProgram,
        facts: &CpuTemplateSourceFacts<'_>,
        block: &Block,
        values: &mut [Value],
        after: bool,
        solver: &mut Solver,
        budget: &mut o::CursorBudget,
        span: Span,
    ) -> Result<CpuFrozenRowCheck, Diagnostic> {
        if !self.source_matches(source, self.interface.declaration)
            || !std::ptr::eq(self.interface.rows.as_ref(), facts.rows())
        {
            return Err(error("source block crosses its original frozen Job", span));
        }
        let original = facts.block_types(source, self.interface.declaration, block, span)?;
        self.annotate_original_row(
            if after {
                original.after
            } else {
                original.before
            },
            values,
            solver,
            budget,
            span,
        )
    }
}

impl Lower<'_> {
    pub(super) fn annotate_original_job_interface(
        &mut self,
        index: usize,
        values: &mut [Value],
        output: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if self.source_facts.is_none() {
            return Ok(());
        }
        let imports = self.jobs[index].imports.as_ref().ok_or_else(|| {
            error(
                "original CPU interface lost its registered Job imports",
                span,
            )
        })?;
        imports.annotate_interface(values, output, &mut self.solver, &mut self.budget, span)?;
        Ok(())
    }

    /// Root/global form: only valid before an original input context exists.
    pub(super) fn annotate_original_job_node(
        &mut self,
        world: &mut World,
        node: &Node,
        after: bool,
    ) -> Result<Option<CpuFrozenRowCheck>, Diagnostic> {
        let Some(index) = self.cpu_evaluating else {
            return if self.source_facts.is_some() {
                Err(error(
                    "original CPU node lacks its registered Job",
                    node.span,
                ))
            } else {
                Ok(None)
            };
        };
        self.annotate_original_job_node_for_job(world, index, node, after)
    }

    /// Annotates against the explicitly supplied registered Job (the actual
    /// callee/context Job), never the ambient evaluator Job.
    pub(super) fn annotate_original_job_node_for_job(
        &mut self,
        world: &mut World,
        job: usize,
        node: &Node,
        after: bool,
    ) -> Result<Option<CpuFrozenRowCheck>, Diagnostic> {
        let Some(facts) = self.source_facts else {
            return Ok(None);
        };
        let imports = self
            .jobs
            .get_mut(job)
            .and_then(|job| job.imports.as_mut())
            .ok_or_else(|| error("original CPU Job lost its frozen type imports", node.span))?;
        imports
            .annotate_node(
                self.source,
                facts,
                node,
                &mut world.stack,
                after,
                &mut self.solver,
                &mut self.budget,
            )
            .map(Some)
    }

    pub(super) fn annotate_original_helper_result(
        &mut self,
        permit: &CpuOriginalHelperResultTypePermit,
        value: &mut Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let index = self
            .cpu_evaluating
            .ok_or_else(|| error("original helper result lacks its registered Job", span))?;
        self.annotate_original_helper_result_for_job(permit, index, value, span)
    }

    pub(super) fn annotate_original_helper_result_for_job(
        &mut self,
        permit: &CpuOriginalHelperResultTypePermit,
        job: usize,
        value: &mut Value,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let facts = self
            .source_facts
            .ok_or_else(|| error("original helper result lacks its frozen source facts", span))?;
        let imports = self
            .jobs
            .get_mut(job)
            .and_then(|job| job.imports.as_mut())
            .ok_or_else(|| error("original helper result lost its frozen Job imports", span))?;
        imports.annotate_helper_result(
            self.source,
            facts,
            permit,
            value,
            &mut self.solver,
            &mut self.budget,
            span,
        )
    }

    /// Checks an actual stack against the exact original block entry or completion row.
    pub(super) fn annotate_original_job_block(
        &mut self,
        values: &mut [Value],
        block: &Block,
        after: bool,
        span: Span,
    ) -> Result<Option<CpuFrozenRowCheck>, Diagnostic> {
        let Some(index) = self.cpu_evaluating else {
            return if self.source_facts.is_some() {
                Err(error("original CPU block lacks its registered Job", span))
            } else {
                Ok(None)
            };
        };
        self.annotate_original_job_block_for_job(values, index, block, after, span)
    }

    pub(super) fn annotate_original_job_block_for_job(
        &mut self,
        values: &mut [Value],
        job: usize,
        block: &Block,
        after: bool,
        span: Span,
    ) -> Result<Option<CpuFrozenRowCheck>, Diagnostic> {
        let Some(facts) = self.source_facts else {
            return Ok(None);
        };
        let imports = self
            .jobs
            .get_mut(job)
            .and_then(|job| job.imports.as_mut())
            .ok_or_else(|| error("original CPU Job lost its frozen type imports", span))?;
        imports
            .annotate_block(
                self.source,
                facts,
                block,
                values,
                after,
                &mut self.solver,
                &mut self.budget,
                span,
            )
            .map(Some)
    }
}
