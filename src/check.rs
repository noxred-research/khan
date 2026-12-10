use crate::infer::{INTEGER, NUMERIC, Row, SCALAR, Solver, Ty};
use crate::primitive::Primitive;
use crate::{
    ast::*,
    source::{Diagnostic, Limits, Span},
};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) mod cpu_control_relations;
mod shared_templates;
pub(crate) use shared_templates::{
    CpuOriginalCompletedBlock, CpuOriginalHelperResultTypePermit, CpuOriginalInputContext,
    CpuOriginalJobInterface, CpuOriginalJointBoundary, CpuOriginalJointTypes,
    CpuOriginalLexicalBindingRole, CpuOriginalNodeAdmission, CpuOriginalNodeId,
    CpuOriginalOrdinaryCleanupSource, CpuOriginalOrdinaryCleanupValue,
    CpuOriginalSharedValueLayout, CpuSourceControlExecutedOperation,
    CpuSourceControlSuccessfulStep, CpuSourceOutputControlCustody, CpuSourceReturnPacket,
    CpuSourceUniversalKDomain, CpuSymbolicAggregateInputSource,
    CpuSymbolicBottomSourceCallArguments, CpuSymbolicBottomSourceControlCommit,
    CpuSymbolicDescriptorSourceCallTransport, CpuSymbolicEntryStorageBindingsSource,
    CpuSymbolicExecutedSourceEvent, CpuSymbolicExternalJobContract,
    CpuSymbolicInheritedAggregateInputSource, CpuSymbolicPayloadProjectionSource,
    CpuSymbolicQueueValue, CpuSymbolicSourceEntryPermit, CpuSymbolicSourceEntrySite,
    CpuSymbolicSourceExitSite, CpuSymbolicSourceNodePermit, CpuSymbolicSourceValueRecipe,
    CpuSymbolicTypedEntryHeaderSource, CpuSymbolicWholeHelperBindingSource,
    CpuWholeHelperInvocation, SourceBottomControl, SourceBottomCurrentCheckpoint,
};
#[path = "cpu_source_semantics.rs"]
pub(crate) mod cpu_source_semantics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageProfile {
    Legacy,
    RowEffectsExperiment0,
    AnnotatedGenericsExperiment0,
    DataTypesExperiment0,
    TextBytesExperiment0,
    ActiveVariantsExperiment0,
    TextVariantsExperiment0,
    TextViewsExperiment0,
    TextViewsVariantsExperiment0,
    ReturnedLoansExperiment0,
    SharedOwnershipExperiment0,
    CpuConcurrencyExperiment0,
}

impl LanguageProfile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::RowEffectsExperiment0 => "row-effects-experiment-0",
            Self::AnnotatedGenericsExperiment0 => "annotated-generics-experiment-0",
            Self::DataTypesExperiment0 => "data-types-experiment-0",
            Self::TextBytesExperiment0 => "text-bytes-experiment-0",
            Self::TextViewsExperiment0 => "text-views-experiment-0",
            Self::TextViewsVariantsExperiment0 => "text-views-variants-experiment-0",
            Self::ActiveVariantsExperiment0 => "active-variants-reference-v1",
            Self::TextVariantsExperiment0 => "text-variants-experiment-0",
            Self::ReturnedLoansExperiment0 => "returned-loans-experiment-0",
            Self::SharedOwnershipExperiment0 => "shared-ownership-experiment-0",
            Self::CpuConcurrencyExperiment0 => "cpu-concurrency-experiment-0",
        }
    }

    pub fn is_data(self) -> bool {
        matches!(
            self,
            Self::DataTypesExperiment0
                | Self::SharedOwnershipExperiment0
                | Self::ReturnedLoansExperiment0
                | Self::TextBytesExperiment0
                | Self::TextViewsExperiment0
                | Self::TextViewsVariantsExperiment0
                | Self::ActiveVariantsExperiment0
                | Self::TextVariantsExperiment0
        )
    }
    pub fn is_text_bytes(self) -> bool {
        matches!(
            self,
            Self::TextBytesExperiment0
                | Self::SharedOwnershipExperiment0
                | Self::ReturnedLoansExperiment0
                | Self::TextVariantsExperiment0
                | Self::TextViewsExperiment0
                | Self::TextViewsVariantsExperiment0
        )
    }

    pub fn is_text_views(self) -> bool {
        matches!(
            self,
            Self::TextViewsExperiment0
                | Self::SharedOwnershipExperiment0
                | Self::TextViewsVariantsExperiment0
                | Self::ReturnedLoansExperiment0
        )
    }

    pub fn is_active_variants(self) -> bool {
        matches!(
            self,
            Self::ActiveVariantsExperiment0
                | Self::SharedOwnershipExperiment0
                | Self::TextVariantsExperiment0
                | Self::TextViewsVariantsExperiment0
        )
    }
    pub fn is_combined(self) -> bool {
        matches!(
            self,
            Self::TextVariantsExperiment0
                | Self::TextViewsVariantsExperiment0
                | Self::SharedOwnershipExperiment0
        )
    }
    pub fn is_experimental(self) -> bool {
        self != Self::Legacy
    }
    pub fn is_returned_loans(self) -> bool {
        matches!(
            self,
            Self::ReturnedLoansExperiment0 | Self::SharedOwnershipExperiment0
        )
    }
    pub fn is_shared(self) -> bool {
        self == Self::SharedOwnershipExperiment0
    }
    pub fn is_cpu(self) -> bool {
        self == Self::CpuConcurrencyExperiment0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub inputs: Vec<InterfaceSort>,
    pub outputs: Vec<InterfaceSort>,
    pub modes: Vec<ParameterMode>,
    pub result_loans: Vec<Option<ResultLoan>>,
}

/// Compiler-private static source facts, not runtime domain/capture permission.
pub(crate) struct CpuSourceAuthority<'a> {
    program: &'a std::sync::Arc<Program>,
    source: &'a std::sync::Arc<SourceProgram>,
    source_types: &'a std::sync::Arc<crate::shared_source_types::SourceTypes>,
    workers: &'a std::sync::Arc<cpu_source_semantics::WorkerInstances>,
    typed_sites: &'a std::sync::Arc<CpuTypedSourceFacts>,
    expansion: &'a std::sync::Arc<crate::generics::CpuBoundExpansion>,
}
impl CpuSourceAuthority<'_> {
    pub(crate) fn program(&self) -> &Program {
        self.program
    }
    pub(crate) fn source(&self) -> &SourceProgram {
        self.source
    }
    pub(crate) fn source_types(&self) -> &crate::shared_source_types::SourceTypes {
        self.source_types
    }
    pub(crate) fn original_expansion(&self) -> &crate::generics::CpuBoundExpansion {
        self.expansion
    }
    pub(crate) fn same_original_authority(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(self.program, other.program)
            && std::sync::Arc::ptr_eq(self.source, other.source)
            && std::sync::Arc::ptr_eq(self.workers, other.workers)
            && std::sync::Arc::ptr_eq(self.source_types, other.source_types)
            && std::sync::Arc::ptr_eq(self.typed_sites, other.typed_sites)
            && std::sync::Arc::ptr_eq(self.expansion, other.expansion)
    }
    pub(crate) fn workers(&self) -> &cpu_source_semantics::WorkerInstances {
        self.workers
    }
    pub(crate) fn node_types(
        &self,
        function: usize,
        node: &Node,
    ) -> Result<&CpuNodeTypeFacts, Diagnostic> {
        self.typed_sites
            .nodes
            .get(&(function, node as *const Node as usize))
            .ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "node has no exact source-bound CPU type facts",
                    node.span,
                )
            })
    }
    pub(crate) fn row_fact(&self, row: usize) -> Result<&CpuNodeRowFact, Diagnostic> {
        self.typed_sites.rows.get(row).ok_or_else(|| {
            Diagnostic::new(
                "CPU001",
                "CPU typed row is outside its original source proof",
                Span::default(),
            )
        })
    }
    pub(crate) fn retain(&self) -> std::sync::Arc<RetainedCpuSourceAuthority> {
        std::sync::Arc::new(RetainedCpuSourceAuthority {
            program: std::sync::Arc::clone(self.program),
            source: std::sync::Arc::clone(self.source),
            source_types: std::sync::Arc::clone(self.source_types),
            workers: std::sync::Arc::clone(self.workers),
            typed_sites: std::sync::Arc::clone(self.typed_sites),
            expansion: std::sync::Arc::clone(self.expansion),
        })
    }
}
#[derive(Debug)]
pub(crate) struct RetainedCpuSourceAuthority {
    program: std::sync::Arc<Program>,
    source: std::sync::Arc<SourceProgram>,
    source_types: std::sync::Arc<crate::shared_source_types::SourceTypes>,
    workers: std::sync::Arc<cpu_source_semantics::WorkerInstances>,
    typed_sites: std::sync::Arc<CpuTypedSourceFacts>,
    expansion: std::sync::Arc<crate::generics::CpuBoundExpansion>,
}
impl RetainedCpuSourceAuthority {
    pub(crate) fn original_source(&self) -> &SourceProgram {
        &self.source
    }
    pub(crate) fn authority(&self) -> CpuSourceAuthority<'_> {
        CpuSourceAuthority {
            program: &self.program,
            source: &self.source,
            source_types: &self.source_types,
            workers: &self.workers,
            typed_sites: &self.typed_sites,
            expansion: &self.expansion,
        }
    }
}
struct CpuSourceContext {
    source: std::sync::Arc<SourceProgram>,
    source_types: std::sync::Arc<crate::shared_source_types::SourceTypes>,
    workers: std::sync::Arc<cpu_source_semantics::WorkerInstances>,
    expansion: std::sync::Arc<crate::generics::CpuExpansion>,
}

#[derive(Debug)]
pub(crate) enum CpuNodeSortFact {
    Exact(InterfaceSort),
    DataAlternatives { types: Vec<Type> },
}
#[derive(Debug)]
pub(crate) enum CpuNodeRowFact {
    Empty,
    Open {
        dead: bool,
    },
    Push {
        prefix: usize,
        sort: std::sync::Arc<CpuNodeSortFact>,
    },
}
#[derive(Debug)]
pub(crate) struct CpuNodeTypeFacts {
    pub(crate) before: usize,
    pub(crate) after: usize,
    pub(crate) continues: bool,
}
#[derive(Debug)]
struct CpuTypedSourceFacts {
    nodes: BTreeMap<(usize, usize), CpuNodeTypeFacts>,
    rows: Vec<CpuNodeRowFact>,
}

pub(crate) struct CpuTemplateFunctionFacts<'source> {
    declaration: &'source Declaration,
    rows: std::sync::Arc<crate::infer::FrozenRows>,
    inputs: std::ops::Range<usize>,
    outputs: std::ops::Range<usize>,
    parameters: std::ops::Range<usize>,
}

impl CpuTemplateFunctionFacts<'_> {
    pub(crate) fn inputs(&self) -> &[usize] {
        &self.rows.sort_roots()[self.inputs.clone()]
    }

    pub(crate) fn outputs(&self) -> &[usize] {
        &self.rows.sort_roots()[self.outputs.clone()]
    }

    pub(crate) fn parameter_sorts(&self) -> &[usize] {
        &self.rows.sort_roots()[self.parameters.clone()]
    }

    pub(crate) fn input_mode(&self, ordinal: usize) -> Option<ParameterMode> {
        let sort = *self.inputs().get(ordinal)?;
        match self.declaration {
            Declaration::Function(function)
                if function.signature_origin == SignatureOrigin::Inferred =>
            {
                Some(
                    if self.rows.sorts()[sort]
                        .capabilities()
                        .contains(TypeConstraint::Copy)
                    {
                        ParameterMode::Copy
                    } else {
                        ParameterMode::Take
                    },
                )
            }
            Declaration::Function(function) => function.input_modes.get(ordinal).copied(),
            Declaration::GenericWord(word) => word.input_modes.get(ordinal).copied(),
        }
    }

    pub(crate) fn result_loan(&self, ordinal: usize) -> Option<&ResultLoan> {
        self.outputs().get(ordinal)?;
        match self.declaration {
            Declaration::Function(function) => function.result_loans.get(ordinal)?.as_ref(),
            Declaration::GenericWord(word) => word.result_loans.get(ordinal)?.as_ref(),
        }
    }
}

pub(crate) struct CpuTemplateSourceFacts<'source> {
    source: &'source SourceProgram,
    nodes: BTreeMap<(usize, usize), CpuNodeTypeFacts>,
    blocks: BTreeMap<(usize, usize), CpuNodeTypeFacts>,
    rows: std::sync::Arc<crate::infer::FrozenRows>,
    functions: BTreeMap<usize, CpuTemplateFunctionFacts<'source>>,
}

impl CpuTemplateSourceFacts<'_> {
    pub(crate) fn node_types(
        &self,
        source: &SourceProgram,
        declaration: usize,
        node: &Node,
    ) -> Result<&CpuNodeTypeFacts, Diagnostic> {
        if !std::ptr::eq(self.source, source) {
            return Err(Diagnostic::new(
                "CPU001",
                "template type facts belong to another original source",
                node.span,
            ));
        }
        self.nodes
            .get(&(declaration, node as *const Node as usize))
            .ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "template node lacks original universal type facts",
                    node.span,
                )
            })
    }

    /// Exact solved rows at a block's entry and completion, including empty blocks.
    /// The key is the original `Vec` object address, so distinct empty blocks stay distinct.
    pub(crate) fn block_types(
        &self,
        source: &SourceProgram,
        declaration: usize,
        block: &Block,
        span: Span,
    ) -> Result<&CpuNodeTypeFacts, Diagnostic> {
        if !std::ptr::eq(self.source, source) {
            return Err(Diagnostic::new(
                "CPU001",
                "template block facts belong to another original source",
                span,
            ));
        }
        self.blocks
            .get(&(declaration, block as *const Block as usize))
            .ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "template block lacks original universal type facts",
                    span,
                )
            })
    }

    pub(crate) fn rows(&self) -> &crate::infer::FrozenRows {
        &self.rows
    }

    pub(crate) fn retained_rows(&self) -> std::sync::Arc<crate::infer::FrozenRows> {
        std::sync::Arc::clone(&self.rows)
    }

    pub(crate) fn function_types(
        &self,
        source: &SourceProgram,
        declaration: usize,
    ) -> Result<&CpuTemplateFunctionFacts<'_>, Diagnostic> {
        if !std::ptr::eq(self.source, source) {
            return Err(Diagnostic::new(
                "CPU001",
                "function type facts belong to another original source",
                Span::default(),
            ));
        }
        self.functions.get(&declaration).ok_or_else(|| {
            Diagnostic::new(
                "CPU001",
                "source declaration lacks its original solved interface",
                Span::default(),
            )
        })
    }
}

fn freeze_cpu_template_nodes<'source>(
    solver: &mut Solver,
    raw: BTreeMap<(usize, usize), CpuRawNodeTypes>,
    raw_blocks: BTreeMap<(usize, usize), CpuRawNodeTypes>,
    source: &'source SourceProgram,
    signatures: &BTreeMap<String, SymbolicSignature>,
    generic_signatures: &BTreeMap<usize, (SymbolicSignature, Vec<Ty>)>,
    budget: &mut crate::ownership::CursorBudget,
) -> Result<CpuTemplateSourceFacts<'source>, Diagnostic> {
    let span = Span::default();
    let sites = raw
        .len()
        .checked_add(raw_blocks.len())
        .ok_or_else(|| Diagnostic::new("CPU900", "template typed site count overflow", span))?;
    let count = sites
        .checked_mul(2)
        .ok_or_else(|| Diagnostic::new("CPU900", "template typed row count overflow", span))?;
    let bytes = count
        .checked_mul(std::mem::size_of::<Row>())
        .and_then(|bytes| {
            sites
                .checked_mul(std::mem::size_of::<((usize, usize), CpuNodeTypeFacts)>())
                .and_then(|nodes| bytes.checked_add(nodes))
        })
        .ok_or_else(|| Diagnostic::new("CPU900", "template typed row metadata overflow", span))?;
    budget
        .charge_metadata(count, count, bytes)
        .map_err(|error| Diagnostic::new(error.code, error.message, span))?;
    let mut roots = Vec::new();
    roots
        .try_reserve_exact(count)
        .map_err(|_| Diagnostic::new("CPU900", "template typed row allocation failed", span))?;
    for row in raw.values().chain(raw_blocks.values()) {
        roots.push(row.before);
        roots.push(row.after);
    }
    let interface_count = signatures
        .len()
        .checked_add(generic_signatures.len())
        .ok_or_else(|| Diagnostic::new("CPU900", "source interface count overflow", span))?;
    let parameter_count =
        generic_signatures
            .values()
            .try_fold(0usize, |count, (_, parameters)| {
                count.checked_add(parameters.len()).ok_or_else(|| {
                    Diagnostic::new("CPU900", "source parameter sort count overflow", span)
                })
            })?;
    let sort_count = signatures
        .values()
        .chain(generic_signatures.values().map(|(signature, _)| signature))
        .try_fold(parameter_count, |count, signature| {
            count
                .checked_add(signature.inputs.len())
                .and_then(|count| count.checked_add(signature.outputs.len()))
                .ok_or_else(|| {
                    Diagnostic::new("CPU900", "source function sort count overflow", span)
                })
        })?;
    let function_bytes = std::mem::size_of::<(
        usize,
        &Declaration,
        std::ops::Range<usize>,
        std::ops::Range<usize>,
        std::ops::Range<usize>,
    )>() + std::mem::size_of::<(usize, CpuTemplateFunctionFacts<'_>)>();
    let bytes = sort_count
        .checked_mul(std::mem::size_of::<Ty>())
        .and_then(|bytes| {
            interface_count
                .checked_mul(function_bytes)
                .and_then(|more| bytes.checked_add(more))
        })
        .ok_or_else(|| Diagnostic::new("CPU900", "source function type metadata overflow", span))?;
    let entries = interface_count
        .checked_mul(2)
        .and_then(|count| count.checked_add(sort_count))
        .ok_or_else(|| Diagnostic::new("CPU900", "source function type count overflow", span))?;
    budget
        .charge_metadata(entries, entries, bytes)
        .map_err(|error| Diagnostic::new(error.code, error.message, span))?;
    let mut sorts = Vec::new();
    sorts
        .try_reserve_exact(sort_count)
        .map_err(|_| Diagnostic::new("CPU900", "source function sort allocation failed", span))?;
    let mut functions = Vec::new();
    functions.try_reserve_exact(interface_count).map_err(|_| {
        Diagnostic::new(
            "CPU900",
            "source function interface allocation failed",
            span,
        )
    })?;
    for (declaration, item) in source.declarations.iter().enumerate() {
        let (signature, span) = match item {
            Declaration::Function(function) => (signatures.get(&function.name), function.span),
            Declaration::GenericWord(word) => (
                generic_signatures
                    .get(&declaration)
                    .map(|(signature, _)| signature),
                word.span,
            ),
        };
        let signature = signature.ok_or_else(|| {
            Diagnostic::new("CPU001", "source declaration has no solved interface", span)
        })?;
        let start = sorts.len();
        for marker in signature.inputs.iter().chain(&signature.outputs) {
            sorts.push(match *marker {
                TyMarker::Concrete(sort) => solver.known_interface(sort, span)?,
                TyMarker::Variable(sort) => sort,
            });
        }
        let split = start + signature.inputs.len();
        let end = sorts.len();
        if let Some((_, parameters)) = generic_signatures.get(&declaration) {
            sorts.extend_from_slice(parameters);
        }
        functions.push((
            declaration,
            item,
            start..split,
            split..end,
            end..sorts.len(),
        ));
    }
    let rows = solver.freeze_rows(&roots, &sorts, budget, span)?;
    if !rows.matches_source_context(source)
        || rows.row_roots().len() != count
        || rows.sort_roots().len() != sort_count
        || functions.len() != interface_count
        || functions.len() != source.declarations.len()
    {
        return Err(Diagnostic::new(
            "CPU001",
            "universal typed rows lost their original source context",
            span,
        ));
    }
    budget
        .charge_metadata(
            1,
            1,
            std::mem::size_of::<crate::infer::FrozenRows>() + 2 * std::mem::size_of::<usize>(),
        )
        .map_err(|error| Diagnostic::new(error.code, error.message, span))?;
    let rows = std::sync::Arc::new(rows);
    let mut nodes = BTreeMap::new();
    for (ordinal, (site, raw)) in raw.into_iter().enumerate() {
        nodes.insert(
            site,
            CpuNodeTypeFacts {
                before: rows.row_roots()[ordinal * 2],
                after: rows.row_roots()[ordinal * 2 + 1],
                continues: raw.continues,
            },
        );
    }
    let offset = nodes.len();
    let mut blocks = BTreeMap::new();
    for (ordinal, (site, raw)) in raw_blocks.into_iter().enumerate() {
        let ordinal = offset + ordinal;
        blocks.insert(
            site,
            CpuNodeTypeFacts {
                before: rows.row_roots()[ordinal * 2],
                after: rows.row_roots()[ordinal * 2 + 1],
                continues: raw.continues,
            },
        );
    }
    let functions = functions
        .into_iter()
        .map(|(index, declaration, inputs, outputs, parameters)| {
            (
                index,
                CpuTemplateFunctionFacts {
                    declaration,
                    rows: std::sync::Arc::clone(&rows),
                    inputs,
                    outputs,
                    parameters,
                },
            )
        })
        .collect();
    Ok(CpuTemplateSourceFacts {
        source,
        nodes,
        blocks,
        rows,
        functions,
    })
}
#[derive(Clone, Copy)]
struct CpuRawNodeTypes {
    before: Row,
    after: Row,
    continues: bool,
}

fn freeze_cpu_node_types(
    solver: &mut Solver,
    raw: BTreeMap<(usize, usize), CpuRawNodeTypes>,
    limits: &Limits,
) -> Result<CpuTypedSourceFacts, Diagnostic> {
    fn freeze_row(
        solver: &mut Solver,
        row: Row,
        rows: &mut Vec<CpuNodeRowFact>,
        indices: &mut BTreeMap<Row, usize>,
        sorts: &mut BTreeMap<Ty, std::sync::Arc<CpuNodeSortFact>>,
        budget: &mut crate::ownership::CursorBudget,
        pending: &mut Vec<(Row, bool)>,
    ) -> Result<usize, Diagnostic> {
        let span = Span::default();
        if let Some(&index) = indices.get(&row) {
            return Ok(index);
        }
        pending
            .try_reserve(1)
            .map_err(|_| Diagnostic::new("CPU900", "CPU row work allocation failed", span))?;
        pending.push((row, false));
        let mut visiting = BTreeSet::new();
        while let Some((current, expanded)) = pending.pop() {
            if indices.contains_key(&current) {
                continue;
            }
            budget
                .charge_metadata(1, 0, 0)
                .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
            let fact = match solver.row_step(current, span)? {
                crate::infer::RowStep::Empty => CpuNodeRowFact::Empty,
                crate::infer::RowStep::Open { identity: _, dead } => CpuNodeRowFact::Open { dead },
                crate::infer::RowStep::Push { prefix, sort } => {
                    let Some(&prefix_id) = indices.get(&prefix) else {
                        if expanded || !visiting.insert(current) {
                            return Err(Diagnostic::new(
                                "CPU001",
                                "cyclic CPU source type row",
                                span,
                            ));
                        }
                        pending.try_reserve(2).map_err(|_| {
                            Diagnostic::new("CPU900", "CPU row work allocation failed", span)
                        })?;
                        pending.push((current, true));
                        pending.push((prefix, false));
                        continue;
                    };
                    let sort = solver.sort_identity(sort, span)?;
                    let sort = if let Some(fact) = sorts.get(&sort) {
                        std::sync::Arc::clone(fact)
                    } else {
                        let fact = match solver.resolve_sort(sort, span) {
                            Ok(sort) => CpuNodeSortFact::Exact(sort),
                            Err(error) if matches!(error.code, "G003" | "I901") => {
                                let types = solver.possible_types(sort, span)?;
                                if types.is_empty() {
                                    return Err(Diagnostic::new(
                                        "CPU001",
                                        "empty CPU source data alternatives",
                                        span,
                                    ));
                                }
                                budget
                                    .charge_metadata(
                                        types.len(),
                                        types.len(),
                                        types.len().saturating_mul(std::mem::size_of::<Type>()),
                                    )
                                    .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
                                CpuNodeSortFact::DataAlternatives { types }
                            }
                            Err(error) => return Err(error),
                        };
                        budget
                            .charge_metadata(1, 1, std::mem::size_of::<CpuNodeSortFact>())
                            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
                        let fact = std::sync::Arc::new(fact);
                        sorts.insert(sort, std::sync::Arc::clone(&fact));
                        fact
                    };
                    CpuNodeRowFact::Push {
                        prefix: prefix_id,
                        sort,
                    }
                }
            };
            visiting.remove(&current);
            budget
                .charge_metadata(
                    1,
                    1,
                    std::mem::size_of::<CpuNodeRowFact>() + std::mem::size_of::<(Row, usize)>(),
                )
                .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
            let index = rows.len();
            rows.try_reserve(1)
                .map_err(|_| Diagnostic::new("CPU900", "CPU typed row allocation failed", span))?;
            rows.push(fact);
            indices.insert(current, index);
        }
        indices
            .get(&row)
            .copied()
            .ok_or_else(|| Diagnostic::new("CPU001", "CPU source row did not freeze", span))
    }
    let mut budget = crate::ownership::CursorBudget::new(
        limits.max_steps,
        limits.max_tokens.saturating_mul(8),
        crate::kir::VerificationLimits::default().max_metadata_bytes,
    );
    let mut facts = CpuTypedSourceFacts {
        nodes: BTreeMap::new(),
        rows: Vec::new(),
    };
    let mut indices = BTreeMap::new();
    let mut sorts = BTreeMap::new();
    let mut pending = Vec::new();
    for (site, raw) in raw {
        let before = freeze_row(
            solver,
            raw.before,
            &mut facts.rows,
            &mut indices,
            &mut sorts,
            &mut budget,
            &mut pending,
        )?;
        let after = freeze_row(
            solver,
            raw.after,
            &mut facts.rows,
            &mut indices,
            &mut sorts,
            &mut budget,
            &mut pending,
        )?;
        budget
            .charge_metadata(
                1,
                1,
                std::mem::size_of::<CpuNodeTypeFacts>() + std::mem::size_of::<(usize, usize)>(),
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, Span::default()))?;
        facts.nodes.insert(
            site,
            CpuNodeTypeFacts {
                before,
                after,
                continues: raw.continues,
            },
        );
    }
    Ok(facts)
}

fn register_cpu_control_sorts(
    program: &Program,
    cpu: &CpuSourceContext,
    solver: &mut Solver,
) -> Result<(), Diagnostic> {
    use crate::infer::SymbolicControlHead as H;
    use cpu_source_semantics::{NormalizedControl as C, NormalizedInterfaceSort as S, WorkerKey};
    let ordinal = |key: &WorkerKey| -> Result<u32, Diagnostic> {
        if let Some(declaration) = key.declaration {
            return Ok(declaration);
        }
        cpu.source
            .declarations
            .iter()
            .position(|declaration| match declaration {
                Declaration::Function(function) => function.name == key.name,
                Declaration::GenericWord(word) => word.name == key.name,
            })
            .and_then(|index| u32::try_from(index).ok())
            .ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "worker has no authenticated original declaration",
                    Span::default(),
                )
            })
    };
    for index in 0..program.controls.len() {
        let S::Control(control) = cpu
            .workers
            .normalize_sort(InterfaceSort::Control(ControlRef(index)), Span::default())?
        else {
            return Err(Diagnostic::new(
                "CPU001",
                "control table normalized to data",
                Span::default(),
            ));
        };
        let (head, arguments) = match control {
            C::Task(key) => (
                H::Task {
                    declaration: ordinal(&key)?,
                },
                key.arguments,
            ),
            C::TaskSpawn(key) => (
                H::TaskSpawn {
                    declaration: ordinal(&key)?,
                },
                key.arguments,
            ),
            C::TaskOutcome(key) => (
                H::TaskOutcome {
                    declaration: ordinal(&key)?,
                },
                key.arguments,
            ),
            C::Sender(payload) => (H::Sender, vec![payload]),
            C::Receiver(payload) => (H::Receiver, vec![payload]),
            C::ChannelSend(payload) => (H::ChannelSend, vec![payload]),
            C::ChannelReceive(payload) => (H::ChannelReceive, vec![payload]),
            C::TaskError => (H::TaskError, vec![]),
        };
        let arguments = arguments
            .into_iter()
            .map(|ty| solver.concrete(ty, Span::default()))
            .collect::<Result<Vec<_>, _>>()?;
        solver.bind_control(ControlRef(index), head, &arguments, Span::default())?;
    }
    Ok(())
}

/// A checked program exposes immutable public views. To transform it, consume
/// the certificate with `into_program`, edit the AST, and run `check` again.
///
/// ```compile_fail
/// let mut checked = khan::compile("fn main() {}").unwrap();
/// checked.program.functions.clear();
/// ```
///
/// ```compile_fail
/// let original = khan::compile("fn main() {}").unwrap();
/// let checked = khan::check::CheckedProgram {
///     program: khan::ast::Program { functions: vec![], types: khan::type_context::RawTypeTable::legacy(), type_origins: vec![] },
///     signatures: std::collections::BTreeMap::new(),
///     typed_ir: khan::kir::lower(&original).unwrap(),
///     profile: khan::check::LanguageProfile::Legacy,
///     effects: None,
///     generic_provenance: None,
///     source_witness: None,
///     jit_leaf_module_origin: false,
/// };
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedProgram {
    pub(crate) program: std::sync::Arc<Program>,
    pub(crate) signatures: BTreeMap<String, Signature>,
    pub(crate) typed_ir: crate::kir::VerifiedProgram,
    pub(crate) join_transfers: crate::kir::JoinTransferMasks,
    pub(crate) field_actions: crate::kir::FieldActionAuthorities,
    pub(crate) profile: LanguageProfile,
    pub(crate) effects: Option<crate::effects::EffectReport>,
    pub(crate) generic_provenance: Option<crate::generics::GenericProvenance>,
    pub(crate) source_witness: Option<std::sync::Arc<crate::source_witness::SourceWitness>>,
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    pub(crate) reference_shared_schemas: crate::eval::shared::SharedSchemaCache,
    // The standalone leaf JIT cannot reconstruct package visibility from a
    // flattened Legacy program. Package compilation mints this private marker;
    // cloning preserves it, while consuming and rechecking the AST discards it.
    pub(crate) jit_leaf_module_origin: bool,
}

impl CheckedProgram {
    pub(crate) fn field_actions(&self) -> &crate::kir::FieldActionAuthorities {
        &self.field_actions
    }
    pub(crate) fn join_transfers(&self) -> &crate::kir::JoinTransferMasks {
        &self.join_transfers
    }
    pub fn type_context(&self) -> &crate::type_context::TypeContext {
        self.typed_ir.type_context()
    }
    pub(crate) fn source_witness(&self) -> Option<&crate::source_witness::SourceWitness> {
        self.source_witness.as_deref()
    }
    pub(crate) fn bind_cpu_original_source(&mut self) -> Result<(), Diagnostic> {
        if !self.profile.is_cpu()
            || self
                .generic_provenance
                .as_ref()
                .map(|provenance| provenance.profile())
                != Some(self.profile)
        {
            return Err(Diagnostic::new(
                "CPU001",
                "CPU original-source binding requires finalized CPU provenance",
                Span::default(),
            ));
        }
        let witness = self.source_witness.as_ref().ok_or_else(|| {
            Diagnostic::new(
                "CPU001",
                "CPU original-source binding requires the finalized original-source witness",
                Span::default(),
            )
        })?;
        self.typed_ir
            .bind_cpu_original_source(self.program.as_ref(), std::sync::Arc::clone(witness))
    }
    pub fn generics(&self) -> Option<&crate::generics::GenericProvenance> {
        self.generic_provenance.as_ref()
    }
    pub fn profile(&self) -> LanguageProfile {
        self.profile
    }
    pub fn effects(&self) -> Option<&crate::effects::EffectReport> {
        self.effects.as_ref()
    }
    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn signatures(&self) -> &BTreeMap<String, Signature> {
        &self.signatures
    }
    pub fn into_program(self) -> Program {
        let Self {
            program, typed_ir, ..
        } = self;
        drop(typed_ir);
        match std::sync::Arc::try_unwrap(program) {
            Ok(program) => program,
            Err(program) => (*program).clone(),
        }
    }
    pub fn resource_ir(&self) -> &crate::resources::VerifiedResources {
        self.typed_ir.resource_ir()
    }
}

pub fn check(program: Program, limits: &Limits) -> Result<CheckedProgram, Diagnostic> {
    check_with_profile(program, limits, LanguageProfile::Legacy)
}

pub fn check_with_profile(
    program: Program,
    limits: &Limits,
    profile: LanguageProfile,
) -> Result<CheckedProgram, Diagnostic> {
    if profile.is_cpu() {
        return Err(Diagnostic::new(
            "CPU001",
            "CPU profile requires original-source checking authority",
            Span::default(),
        ));
    }
    if profile.is_shared() {
        return Err(Diagnostic::new(
            "DT001",
            "shared profile requires original-source checking authority",
            Span::default(),
        ));
    }
    if !(profile.is_text_bytes() || profile.is_cpu())
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::OwnedText
                    | crate::type_context::TypeDefinition::OwnedBytes
            )
        })
    {
        return Err(Diagnostic::new(
            "TX001",
            "unsupported owning Text/Bytes without the text-bytes experiment",
            Span::default(),
        ));
    }

    check_profile(program, limits, profile, None, None).map_err(|mut error| {
        if profile == LanguageProfile::Legacy && error.code == "I900" {
            error.code = "E0200";
        }
        error
    })
}

pub(crate) fn check_source_with_types(
    program: Program,
    limits: &Limits,
    profile: LanguageProfile,
    source: &crate::shared_source_types::SourceTypes,
) -> Result<CheckedProgram, Diagnostic> {
    if !profile.is_shared() || !source.context().matches_raw_table(&program.types) {
        return Err(Diagnostic::new(
            "DT001",
            "shared source authority does not match the source profile and exact type table",
            Span::default(),
        ));
    }
    #[cfg(any(target_family = "wasm", not(target_has_atomic = "ptr")))]
    return Err(Diagnostic::new(
        "DT001",
        "shared source reference execution is unavailable on this host",
        Span::default(),
    ));
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    {
        let authority = crate::shared_source_types::SharedAffineAuthority::new(
            source,
            source.roots(),
            &crate::kir::VerificationLimits::default(),
        )?;
        let checked = check_profile(program, limits, profile, Some(&authority), None)?;
        checked
            .reference_shared_schemas
            .prepare_source(&checked, limits)?;
        Ok(checked)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_cpu_source_with_types(
    emitted: crate::generics::CpuExpandedProgram,
    limits: &Limits,
    profile: LanguageProfile,
    source_types: crate::shared_source_types::SourceTypes,
    templates: &[crate::generics::TemplateProvenance],
    instances: &[crate::generics::InstanceProvenance],
    source_identity: &crate::generics::SourceIdentity,
    source_sha256: &str,
) -> Result<CheckedProgram, Diagnostic> {
    let (program, expansion) = emitted.into_parts();
    let source = expansion.source();
    if !profile.is_cpu()
        || source.profile != profile
        || !source_types.is_cpu_source()
        || !source_types.context().matches_raw_table(&program.types)
    {
        return Err(Diagnostic::new(
            "CPU001",
            "CPU source facts do not match exact source profile and data table",
            Span::default(),
        ));
    }
    let mut workers = cpu_source_semantics::WorkerInstances::from_parts(
        &program,
        source_types.context(),
        templates,
        instances,
        limits,
    )?;
    workers.bind_original_source(source_identity, source_sha256);
    let cpu = CpuSourceContext {
        source: std::sync::Arc::clone(source),
        source_types: std::sync::Arc::new(source_types),
        workers: std::sync::Arc::new(workers),
        expansion,
    };
    check_profile(program, limits, profile, None, Some(&cpu))
}

/// Extract data at a checker boundary. Controls never enter data descriptors.
pub(crate) fn data_sort(sort: impl Into<InterfaceSort>, span: Span) -> Result<Type, Diagnostic> {
    sort.into()
        .data()
        .ok_or_else(|| Diagnostic::new("CPU001", "control sort is not an ordinary data type", span))
}

fn sort_is_copy(context: &crate::type_context::TypeContext, sort: InterfaceSort) -> bool {
    sort.data()
        .and_then(|ty| crate::check::data_capabilities_of(context, ty).ok())
        .is_some_and(|caps| caps.copy)
}

pub(crate) fn data_type(
    sort: impl Into<InterfaceSort>,
) -> Result<Type, crate::type_context::TypeContextError> {
    sort.into()
        .data()
        .ok_or(crate::type_context::TypeContextError::ControlInData)
}

pub(crate) fn data_capabilities_of(
    context: &crate::type_context::TypeContext,
    sort: impl Into<InterfaceSort>,
) -> Result<crate::type_context::Capabilities, crate::type_context::TypeContextError> {
    context.capabilities_of(data_type(sort)?)
}

pub(crate) fn data_definition_of(
    context: &crate::type_context::TypeContext,
    sort: impl Into<InterfaceSort>,
) -> Result<&crate::type_context::TypeDefinition, crate::type_context::TypeContextError> {
    context.definition_of(data_type(sort)?)
}

pub(crate) fn data_type_id_of(
    context: &crate::type_context::TypeContext,
    sort: impl Into<InterfaceSort>,
) -> Result<crate::type_context::TypeId, crate::type_context::TypeContextError> {
    context.type_id_of(data_type(sort)?)
}
pub(crate) fn type_context_error(
    error: crate::type_context::TypeContextError,
    span: Span,
) -> Diagnostic {
    let code = if matches!(
        error,
        crate::type_context::TypeContextError::BudgetExceeded { .. }
            | crate::type_context::TypeContextError::InvalidLimits
    ) {
        "DT900"
    } else {
        "DT001"
    };
    Diagnostic::new(code, error.to_string(), span)
}
fn validate_function_interface(
    function: &Function,
    limits: &Limits,
    context: &crate::type_context::TypeContext,
    profile: LanguageProfile,
) -> Result<(), Diagnostic> {
    if profile.is_cpu() && function.kind == FunctionKind::ExternC {
        return Err(Diagnostic::new(
            "F004",
            "CPU source does not admit foreign imports or callbacks",
            function.span,
        ));
    }
    if profile.is_cpu()
        && function.name == "main"
        && function
            .inputs
            .iter()
            .chain(&function.outputs)
            .any(|sort| !sort.is_scalar())
    {
        return Err(Diagnostic::new(
            "CPU001",
            "CPU external main inputs and results must use the scalar ABI",
            function.span,
        ));
    }
    if function.input_modes.len() != function.inputs.len()
        || (function.kind != FunctionKind::Word
            && !function
                .params
                .iter()
                .map(|p| p.mode)
                .eq(function.input_modes.iter().copied()))
    {
        return Err(Diagnostic::new(
            "E0209",
            "incomplete or inconsistent input-mode metadata",
            function.span,
        ));
    }
    if function.result_loans.len() != function.outputs.len() {
        return Err(Diagnostic::new(
            "RL001",
            "incomplete result relationship metadata",
            function.span,
        ));
    }
    if function.inputs.len() > limits.max_stack_items.min(65_536)
        || function.outputs.len() > limits.max_stack_items.min(65_536)
        || function.params.len() > limits.max_stack_items.min(65_536)
    {
        return Err(Diagnostic::new(
            "E0200",
            "signature stack limit exceeded",
            function.span,
        ));
    }
    for &sort in function.inputs.iter().chain(&function.outputs) {
        match sort {
            InterfaceSort::Data(ty) => {
                context
                    .type_id_of(ty)
                    .map_err(|e| type_context_error(e, function.span))?;
            }
            InterfaceSort::Control(_) if profile.is_cpu() => {}
            InterfaceSort::Control(_) => {
                data_sort(sort, function.span)?;
            }
        }
    }
    for parameter in &function.params {
        if let InterfaceSort::Data(ty) = parameter.ty {
            context
                .type_id_of(ty)
                .map_err(|e| type_context_error(e, parameter.span))?;
        } else if !profile.is_cpu() {
            data_sort(parameter.ty, parameter.span)?;
        }
    }
    let consistent = match function.kind {
        FunctionKind::Fn | FunctionKind::ExternC => function
            .params
            .iter()
            .map(|p| p.ty)
            .eq(function.inputs.iter().copied()),
        FunctionKind::Word => function.params.is_empty(),
    };
    if !consistent {
        return Err(Diagnostic::new(
            "E0209",
            "function interface disagrees with its declaration kind or parameters",
            function.span,
        ));
    }
    if function.kind == FunctionKind::ExternC {
        crate::c_abi::validate_foreign_interface(
            &function.name,
            &function.inputs,
            &function.outputs,
        )?;
        if !function.body.is_empty() {
            return Err(Diagnostic::new(
                "F001",
                "extern C declarations cannot have bodies",
                function.span,
            ));
        }
    }
    if let Some(parameter) = function.params.iter().find(|p| {
        p.ty.data()
            .map_or(!profile.is_cpu() || p.mode == ParameterMode::Copy, |ty| {
                crate::check::data_capabilities_of(context, ty).map_or(true, |caps| {
                    !parameter_mode_compatible(
                        caps.copy,
                        p.mode,
                        profile.is_shared() || profile.is_cpu(),
                    )
                })
            })
    }) {
        return Err(Diagnostic::new(
            "E0209",
            "parameter mode is incompatible with its type",
            parameter.span,
        ));
    }
    if function.kind == FunctionKind::Word
        && function
            .inputs
            .iter()
            .zip(&function.input_modes)
            .any(|(&ty, &mode)| {
                ty.data()
                    .map_or(!profile.is_cpu() || mode == ParameterMode::Copy, |ty| {
                        crate::check::data_capabilities_of(context, ty).map_or(true, |caps| {
                            !parameter_mode_compatible(
                                caps.copy,
                                mode,
                                profile.is_shared() || profile.is_cpu(),
                            )
                        })
                    })
            })
    {
        return Err(Diagnostic::new(
            "E0209",
            "word input mode is incompatible with its type",
            function.span,
        ));
    }
    Ok(())
}

pub(crate) fn parameter_mode_compatible(
    copy: bool,
    mode: ParameterMode,
    shared_source: bool,
) -> bool {
    if copy {
        mode == ParameterMode::Copy || shared_source && mode == ParameterMode::Take
    } else {
        mode != ParameterMode::Copy
    }
}

/// Independently revalidate normalized contracts, including unused declarations.
pub(crate) fn validate_result_loans(
    function: &Function,
    limits: &Limits,
    context: &crate::type_context::TypeContext,
    profile: LanguageProfile,
) -> Result<(), Diagnostic> {
    let fail = |message| Diagnostic::new("RL004", message, function.span);
    if function.result_loans.len() != function.outputs.len()
        || function.input_modes.len() != function.inputs.len()
    {
        return Err(fail("incomplete returned loan signature"));
    }
    if !(profile.is_returned_loans() || profile.is_cpu())
        && (function.result_loans.iter().any(Option::is_some)
            || function.kind == FunctionKind::Word
                && function
                    .input_modes
                    .iter()
                    .any(|mode| matches!(mode, ParameterMode::In | ParameterMode::InOut)))
    {
        return Err(fail("returned loans require returned-loans-experiment-0"));
    }
    if function.result_loans.iter().any(Option::is_some)
        && (function.kind == FunctionKind::ExternC
            || function.signature_origin == SignatureOrigin::Inferred
            || function.params.iter().any(|p| p.name.contains('.')))
    {
        return Err(fail(
            "returned loans require an explicit synchronous signature with undotted parameters",
        ));
    }
    if profile.is_returned_loans() || profile.is_cpu() {
        for (&ty, &mode) in function.inputs.iter().zip(&function.input_modes) {
            if matches!(mode, ParameterMode::In | ParameterMode::InOut)
                && ty.data().is_some()
                && !supported_loan_type(context, data_sort(ty, function.span)?)?
            {
                return Err(fail("unsupported borrowed input type"));
            }
        }
    }
    let mut work = 0usize;
    for (output, loan) in function.outputs.iter().zip(&function.result_loans) {
        let Some(loan) = loan else { continue };
        work = work
            .checked_add(loan.path.len().saturating_add(1))
            .filter(|work| *work <= limits.max_steps)
            .ok_or_else(|| fail("returned loan signature work exceeded"))?;
        if loan.path.len() >= limits.max_depth.min(128) {
            return Err(fail("returned loan path depth exceeded"));
        }
        if matches!(output, InterfaceSort::Control(_)) {
            let input = function
                .inputs
                .get(loan.input)
                .ok_or_else(|| fail("returned control input ordinal is invalid"))?;
            let input_mode = function.input_modes[loan.input];
            if !profile.is_cpu()
                || !matches!(input, InterfaceSort::Control(_))
                || !loan.path.is_empty()
                || !matches!(input_mode, ParameterMode::In | ParameterMode::InOut)
                || !matches!(loan.mode, ParameterMode::In | ParameterMode::InOut)
                || input_mode == ParameterMode::In && loan.mode != ParameterMode::In
            {
                return Err(fail(
                    "returned control loan requires its whole explicit input and exact permission",
                ));
            }
            continue;
        }
        let mut projected = data_sort(
            *function
                .inputs
                .get(loan.input)
                .ok_or_else(|| fail("returned loan input ordinal is invalid"))?,
            function.span,
        )?;
        let input_mode = function.input_modes[loan.input];
        if !matches!(input_mode, ParameterMode::In | ParameterMode::InOut)
            || !matches!(loan.mode, ParameterMode::In | ParameterMode::InOut)
            || input_mode == ParameterMode::In && loan.mode != ParameterMode::In
            || !supported_loan_type(context, projected)?
        {
            return Err(fail("returned loan source or permission is unsupported"));
        }
        for &step in &loan.path {
            projected = match step {
                LoanPathStep::RecordField(field) => {
                    let crate::type_context::TypeDefinition::Record { fields, .. } =
                        crate::check::data_definition_of(context, projected)
                            .map_err(|e| type_context_error(e, function.span))?
                    else {
                        return Err(fail("returned loan path requires a nominal record"));
                    };
                    context
                        .ground_type(
                            fields
                                .get(field)
                                .ok_or_else(|| fail("returned loan field ordinal is invalid"))?
                                .ty,
                        )
                        .map_err(|e| type_context_error(e, function.span))?
                }
                LoanPathStep::SharedPayload { family }
                    if (profile.is_shared() || profile.is_cpu())
                        && loan.mode == ParameterMode::In =>
                {
                    let payload = match (
                        family,
                        crate::check::data_definition_of(context, projected)
                            .map_err(|e| type_context_error(e, function.span))?,
                    ) {
                        (
                            crate::type_context::SharedHandleFamily::LocalStrong,
                            crate::type_context::TypeDefinition::LocalShared { payload },
                        )
                        | (
                            crate::type_context::SharedHandleFamily::AtomicStrong,
                            crate::type_context::TypeDefinition::AtomicShared { payload },
                        ) => *payload,
                        _ => {
                            return Err(fail(
                                "returned payload path requires its exact strong family",
                            ));
                        }
                    };
                    context
                        .ground_type(payload)
                        .map_err(|e| type_context_error(e, function.span))?
                }
                _ => {
                    return Err(fail(
                        "shared payload returned loans require immutable source-sharing admission",
                    ));
                }
            };
        }
        if InterfaceSort::Data(projected) != *output
            || !supported_loan_type(context, projected)?
            || loan.mode == ParameterMode::InOut
                && (source_octet_matches(
                    context,
                    projected,
                    true,
                    profile.is_shared() || profile.is_cpu(),
                ) || source_octet_matches(
                    context,
                    projected,
                    false,
                    profile.is_shared() || profile.is_cpu(),
                ))
        {
            return Err(fail("returned loan result type or permission is invalid"));
        }
    }
    for (at, loan) in function.result_loans.iter().enumerate() {
        let Some(loan) = loan else { continue };
        for other in function.result_loans[..at].iter().flatten() {
            work = work
                .checked_add(
                    loan.path
                        .len()
                        .min(other.path.len())
                        .saturating_mul(2)
                        .saturating_add(1),
                )
                .filter(|work| *work <= limits.max_steps)
                .ok_or_else(|| fail("returned loan overlap work exceeded"))?;
            if loan.input == other.input
                && (loan.path.starts_with(&other.path) || other.path.starts_with(&loan.path))
                && (loan.mode == ParameterMode::InOut || other.mode == ParameterMode::InOut)
            {
                return Err(fail("returned loan results have conflicting footprints"));
            }
        }
    }
    Ok(())
}

pub(crate) fn supported_loan_type(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
) -> Result<bool, Diagnostic> {
    let ty = data_sort(ty, Span::default())?;
    if crate::check::data_capabilities_of(context, ty)
        .map_err(|e| type_context_error(e, Span::default()))?
        .copy
    {
        return Ok(false);
    }
    if context.has_shared_descriptors()
        && matches!(
            context.definition_of(ty),
            Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
        )
    {
        return Ok(true);
    }
    Ok(matches!(
        context
            .definition_of(ty)
            .map_err(|e| type_context_error(e, Span::default()))?,
        crate::type_context::TypeDefinition::Primitive(Type::BufferI64)
            | crate::type_context::TypeDefinition::Record { .. }
            | crate::type_context::TypeDefinition::LocalShared { .. }
            | crate::type_context::TypeDefinition::LocalWeak { .. }
            | crate::type_context::TypeDefinition::AtomicShared { .. }
            | crate::type_context::TypeDefinition::AtomicWeak { .. }
            | crate::type_context::TypeDefinition::OwnedText
            | crate::type_context::TypeDefinition::OwnedBytes
            | crate::type_context::TypeDefinition::ProcessAtomic { .. }
            | crate::type_context::TypeDefinition::ThreadAtomic { .. }
    ))
}

// Source checking selects this adapter only after source-profile admission.
// Keep the public legacy-storage query closed to shared descriptors.
fn source_executable_owner(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
    shared: bool,
    span: Span,
) -> Result<bool, Diagnostic> {
    let ty = data_sort(ty, span)?;
    if !shared {
        return context
            .executable_owner(ty)
            .map_err(|e| type_context_error(e, span));
    }
    if crate::check::data_capabilities_of(context, ty)
        .map_err(|e| type_context_error(e, span))?
        .copy
    {
        return Ok(false);
    }
    // Validate every selected shape, including records with nested sum fields.
    // Shared and weak edges terminate expansion, preserving recursive nominals.
    context
        .affine_ownership_alternatives(ty, Default::default())
        .map_err(|e| type_context_error(e, span))?;
    Ok(true)
}

// These adapters are used only after the caller selects the source-checking
// path. Public octet metadata APIs retain their shared-descriptor refusal.
pub(crate) fn source_octet_matches(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
    text: bool,
    shared: bool,
) -> bool {
    let Some(ty) = ty.into().data() else {
        return false;
    };
    if !shared {
        return crate::octets::matches_type(context, ty, text);
    }
    matches!(
        (context.definition_of(ty), text),
        (Ok(crate::type_context::TypeDefinition::OwnedText), true)
            | (Ok(crate::type_context::TypeDefinition::OwnedBytes), false)
    )
}

pub(crate) fn source_octet_type(
    context: &crate::type_context::TypeContext,
    text: bool,
    shared: bool,
) -> Result<Type, Diagnostic> {
    if !shared {
        return crate::octets::find_type(context, text);
    }
    (0..context.len())
        .find_map(|index| {
            let ty = Type::Defined(index);
            source_octet_matches(context, ty, text, true).then_some(ty)
        })
        .ok_or_else(|| Diagnostic::new("TX001", "text/bytes descriptor is absent", Span::default()))
}

pub(crate) fn source_octet_output(
    context: &crate::type_context::TypeContext,
    operation: crate::octets::Operation,
    shared: bool,
) -> Result<Option<Type>, Diagnostic> {
    if !shared {
        return operation.output_type(context);
    }
    if operation == crate::octets::Operation::TextPrint {
        return Ok(None);
    }
    Ok(Some(match operation.output_text() {
        Some(text) => source_octet_type(context, text, true)?,
        None => Type::I64,
    }))
}

pub(crate) fn shared_intrinsic(
    family: crate::type_context::SharedHandleFamily,
) -> crate::constructors::Intrinsic {
    use crate::type_context::SharedHandleFamily::*;
    match family {
        LocalStrong => crate::constructors::Intrinsic::LocalShared,
        LocalWeak => crate::constructors::Intrinsic::LocalWeak,
        AtomicStrong => crate::constructors::Intrinsic::AtomicShared,
        AtomicWeak => crate::constructors::Intrinsic::AtomicWeak,
    }
}

pub(crate) fn shared_intrinsic_type(
    context: &crate::type_context::TypeContext,
    intrinsic: crate::constructors::Intrinsic,
    payload: Type,
    span: Span,
) -> Result<Type, Diagnostic> {
    context
        .source_intrinsic_type(intrinsic, payload)
        .map_err(|error| {
            Diagnostic::new(
                "DT001",
                format!("source operation lacks its exact intrinsic descriptor: {error}"),
                span,
            )
        })
}

pub(crate) fn nominal_variant_payload_type(
    context: &crate::type_context::TypeContext,
    ty: impl Into<InterfaceSort>,
    tag: usize,
    span: Span,
) -> Result<Type, Diagnostic> {
    let ty = data_sort(ty, span)?;
    if !matches!(
        context.definition_of(ty),
        Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
    ) {
        return Err(Diagnostic::new(
            "DT001",
            "ordinary enum operations require a user-declared nominal variant",
            span,
        ));
    }
    context
        .affine_variant_payload_type(ty, tag)
        .map_err(|e| type_context_error(e, span))
}

pub(crate) fn shared_match_descriptor(
    context: &crate::type_context::TypeContext,
    operation: SharedMatchOperation,
    family: crate::type_context::SharedHandleFamily,
    payload: TypeExpr,
    span: Span,
) -> Result<(Type, Type, Type), Diagnostic> {
    use crate::constructors::Intrinsic;
    use crate::type_context::SharedHandleFamily::*;
    let TypeExpr::Ground(payload) = payload else {
        return Err(Diagnostic::new(
            "G001",
            "shared source match requires concrete elaboration",
            span,
        ));
    };
    let (input, outcome, success) = match (operation, family) {
        (SharedMatchOperation::Upgrade, LocalWeak) => (
            Intrinsic::LocalWeak,
            Intrinsic::LocalUpgrade,
            Intrinsic::LocalShared,
        ),
        (SharedMatchOperation::Upgrade, AtomicWeak) => (
            Intrinsic::AtomicWeak,
            Intrinsic::AtomicUpgrade,
            Intrinsic::AtomicShared,
        ),
        (SharedMatchOperation::Unwrap, LocalStrong) => (
            Intrinsic::LocalShared,
            Intrinsic::LocalUnwrap,
            Intrinsic::LocalShared,
        ),
        (SharedMatchOperation::Unwrap, AtomicStrong) => (
            Intrinsic::AtomicShared,
            Intrinsic::AtomicUnwrap,
            Intrinsic::AtomicShared,
        ),
        _ => {
            return Err(Diagnostic::new(
                "DT001",
                "invalid shared match family",
                span,
            ));
        }
    };
    Ok((
        shared_intrinsic_type(context, input, payload, span)?,
        shared_intrinsic_type(context, outcome, payload, span)?,
        if operation == SharedMatchOperation::Upgrade {
            shared_intrinsic_type(context, success, payload, span)?
        } else {
            payload
        },
    ))
}

pub(crate) fn shared_operation_types(
    context: &crate::type_context::TypeContext,
    operation: SharedOperation,
    family: crate::type_context::SharedHandleFamily,
    payload: TypeExpr,
    span: Span,
) -> Result<(Option<Type>, Option<Type>), Diagnostic> {
    use crate::type_context::SharedHandleFamily::*;
    let TypeExpr::Ground(payload) = payload else {
        return Err(Diagnostic::new(
            "G001",
            "shared operation requires concrete source elaboration",
            span,
        ));
    };
    let strong = matches!(family, LocalStrong | AtomicStrong);
    if matches!(
        operation,
        SharedOperation::New | SharedOperation::Downgrade | SharedOperation::Payload
    ) && !strong
        || operation == SharedOperation::Empty && strong
    {
        return Err(Diagnostic::new(
            "DT001",
            "invalid shared operation family",
            span,
        ));
    }
    let handle = shared_intrinsic_type(context, shared_intrinsic(family), payload, span)?;
    let input = match operation {
        SharedOperation::Empty => None,
        SharedOperation::New => Some(payload),
        _ => Some(handle),
    };
    let output = match operation {
        SharedOperation::Drop => None,
        SharedOperation::Payload => Some(payload),
        SharedOperation::Downgrade => Some(shared_intrinsic_type(
            context,
            shared_intrinsic(if family == LocalStrong {
                LocalWeak
            } else {
                AtomicWeak
            }),
            payload,
            span,
        )?),
        _ => Some(handle),
    };
    Ok((input, output))
}

fn check_profile(
    mut program: Program,
    limits: &Limits,
    profile: LanguageProfile,
    shared: Option<&crate::shared_source_types::SharedAffineAuthority<'_>>,
    cpu: Option<&CpuSourceContext>,
) -> Result<CheckedProgram, Diagnostic> {
    if profile.is_cpu() != cpu.is_some() || !profile.is_cpu() && !program.controls.is_empty() {
        return Err(Diagnostic::new(
            "CPU001",
            "CPU controls require exact original-source frontend checking",
            Span::default(),
        ));
    }
    if program.functions.len() > limits.max_functions {
        return Err(Diagnostic::new(
            "E0200",
            format!(
                "function limit exceeded: {} functions, limit {}; raise Limits::max_functions or merge words",
                program.functions.len(),
                limits.max_functions
            ),
            Span::default(),
        ));
    }
    let context = if let Some(cpu) = cpu {
        cpu.source_types.context().clone()
    } else {
        crate::type_context::TypeContext::validate(
            &program.types,
            &crate::type_context::TypeContextLimits::default(),
        )
        .map_err(|e| type_context_error(e, Span::default()))?
    };
    if !profile.is_cpu()
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::ProcessAtomic { .. }
                    | crate::type_context::TypeDefinition::ThreadAtomic { .. }
            )
        })
    {
        return Err(Diagnostic::new(
            "DT001",
            "numeric atomic descriptors have no executable source representation, including unused entries",
            Span::default(),
        ));
    }
    if shared.is_none() && cpu.is_none() && context.has_shared_descriptors() {
        return Err(Diagnostic::new(
            "DT001",
            "shared/weak and intrinsic outcome descriptors are unsupported in source profiles, including unused entries",
            Span::default(),
        ));
    }
    if !(profile.is_active_variants() || profile.is_cpu())
        && program.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::TaggedUnion { .. }
            )
        })
    {
        return Err(Diagnostic::new(
            "DT001",
            "tagged union descriptors require active-variants-experiment-0, including unused entries",
            Span::default(),
        ));
    }
    let mut signatures = BTreeMap::new();
    for function in &program.functions {
        validate_name(&function.name, function.span)?;
        if function.signature_origin == SignatureOrigin::Specialized
            && (!matches!(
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
            ) || function.kind != FunctionKind::Word
                || function.declared_effects.is_none())
        {
            return Err(Diagnostic::new(
                "G001",
                "specialized words require the generic profile and concrete declared interfaces",
                function.span,
            ));
        }
        if profile == LanguageProfile::Legacy
            && (function.signature_origin == SignatureOrigin::Inferred
                || function.declared_effects.is_some())
        {
            return Err(Diagnostic::new(
                "I903",
                "inference/effects require the explicit experimental language profile",
                function.span,
            ));
        }
        if profile.is_experimental()
            && function.name == "main"
            && function.declared_effects.is_none()
        {
            return Err(Diagnostic::new(
                "I903",
                "experimental main requires an explicit effects upper bound",
                function.span,
            ));
        }
        if function.signature_origin == SignatureOrigin::Inferred
            && (function.kind != FunctionKind::Word || function.name == "main")
        {
            return Err(Diagnostic::new(
                "I903",
                "main and non-word interfaces require explicit signatures",
                function.span,
            ));
        }
        validate_function_interface(function, limits, &context, profile)
            .map_err(|error| budget_exit(function, error))?;
        validate_result_loans(function, limits, &context, profile)
            .map_err(|error| budget_exit(function, error))?;
        if reserved_in_profile(&function.name, profile) || signatures.contains_key(&function.name) {
            return Err(Diagnostic::new(
                "E0201",
                format!("duplicate or reserved function name {}", function.name),
                function.span,
            ));
        }
        signatures.insert(
            function.name.clone(),
            Signature {
                inputs: function.inputs.clone(),
                outputs: function.outputs.clone(),
                modes: function.input_modes.clone(),
                result_loans: function.result_loans.clone(),
            },
        );
    }
    let mut checker = Checker {
        source: cpu.map(|cpu| cpu.source.as_ref()),
        cpu_program: cpu.map(|_| &program),
        cpu_workers: cpu.map(|cpu| cpu.workers.as_ref()),
        cpu_scopes: Vec::new(),
        template_declaration: None,
        cpu_function: None,
        cpu_node_types: BTreeMap::new(),
        cpu_block_types: BTreeMap::new(),
        signatures: signatures
            .iter()
            .map(|(name, s)| {
                (
                    name.clone(),
                    SymbolicSignature {
                        inputs: s.inputs.iter().map(|t| TyMarker::Concrete(*t)).collect(),
                        outputs: s.outputs.iter().map(|t| TyMarker::Concrete(*t)).collect(),
                    },
                )
            })
            .collect(),
        foreign: program
            .functions
            .iter()
            .filter(|f| f.kind == FunctionKind::ExternC)
            .map(|f| f.name.clone())
            .collect(),
        solver: if shared.is_some() || cpu.is_some() {
            Solver::with_shared_context(limits, &context).map_err(setup_budget_exit)?
        } else {
            Solver::with_context(limits, &context, profile.is_data() || profile.is_cpu())
                .map_err(setup_budget_exit)?
        },
        limits,
        steps: 0,
        literal_bytes: 0,
        profile,
        generics: BTreeMap::new(),
        type_parameters: Vec::new(),
        template_effects: None,
        template_calls: BTreeSet::new(),
        helper_effects: BTreeMap::new(),
        inferred_helpers: BTreeSet::new(),
    };
    if let Some(cpu) = cpu {
        register_cpu_control_sorts(&program, cpu, &mut checker.solver)?;
    }
    let order = function_order(
        program.functions.len(),
        |index| &program.functions[index],
        &mut checker.solver,
        limits,
    )?;
    for index in order {
        checker.cpu_function = cpu.map(|_| index);
        checker.check_function_body(&program.functions[index])?;
    }
    let Checker {
        signatures: symbolic_signatures,
        mut solver,
        cpu_node_types,
        ..
    } = checker;
    for function in &mut program.functions {
        let symbolic = &symbolic_signatures[&function.name];
        let resolve =
            |values: &[TyMarker], solver: &mut Solver| -> Result<Vec<InterfaceSort>, Diagnostic> {
                values
                    .iter()
                    .map(|v| match v {
                        TyMarker::Concrete(t) => Ok(*t),
                        TyMarker::Variable(t) => {
                            solver
                                .resolve_sort(*t, function.span)
                                .map_err(|mut diagnostic| {
                                    diagnostic.message =
                                        format!("{}: {}", function.name, diagnostic.message);
                                    budget_exit(function, diagnostic)
                                })
                        }
                    })
                    .collect()
            };
        let inputs = resolve(&symbolic.inputs, &mut solver)?;
        let outputs = resolve(&symbolic.outputs, &mut solver)?;
        if function.signature_origin == SignatureOrigin::Inferred {
            function.inputs = inputs.clone();
            function.outputs = outputs.clone();
            function.input_modes = inputs
                .iter()
                .map(|ty| {
                    if sort_is_copy(&context, *ty) {
                        ParameterMode::Copy
                    } else {
                        ParameterMode::Take
                    }
                })
                .collect();
            function.result_loans = vec![None; outputs.len()];
        }
        let modes = function.input_modes.clone();
        signatures.insert(
            function.name.clone(),
            Signature {
                inputs,
                outputs,
                modes,
                result_loans: function.result_loans.clone(),
            },
        );
    }
    let typed_sites = if cpu.is_some() {
        Some(std::sync::Arc::new(freeze_cpu_node_types(
            &mut solver,
            cpu_node_types,
            limits,
        )?))
    } else {
        None
    };
    let program = std::sync::Arc::new(program);
    let cpu_expansion = cpu
        .map(|cpu| cpu.expansion.bind(&program, limits))
        .transpose()?;
    let effect_limits = crate::effects::EffectLimits {
        max_functions: limits.max_functions.min(4096),
        max_steps: limits.max_steps.min(10_000_000),
        max_depth: limits.max_depth.min(128),
        max_stack: limits.max_stack_items.min(65_536),
    };
    let effects = if profile.is_experimental() {
        Some(if let Some(cpu) = cpu {
            crate::effects::analyze_cpu_source(&program, &effect_limits, &cpu.workers)
                .map_err(|e| effects_budget_exit(&program, e))?
        } else if shared.is_some() {
            crate::effects::analyze_shared_source(&program, &effect_limits)
                .map_err(|e| effects_budget_exit(&program, e))?
        } else {
            crate::effects::analyze_source(&program, &effect_limits)
                .map_err(|e| effects_budget_exit(&program, e))?
        })
    } else {
        None
    };
    let cpu_authority = match (cpu, typed_sites.as_ref()) {
        (Some(cpu), Some(typed_sites)) => Some(CpuSourceAuthority {
            program: &program,
            source: &cpu.source,
            source_types: &cpu.source_types,
            workers: &cpu.workers,
            typed_sites,
            expansion: cpu_expansion.as_ref().ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "CPU source lacks its bound canonical expansion",
                    Span::default(),
                )
            })?,
        }),
        (None, None) => None,
        _ => {
            return Err(Diagnostic::new(
                "CPU001",
                "CPU source type proof is incomplete",
                Span::default(),
            ));
        }
    };
    let (mut typed_ir, source_lowering) = if let Some(authority) = &cpu_authority {
        crate::kir::lower_typed_for_cpu_source_validation(&program, &signatures, limits, authority)?
    } else {
        crate::kir::lower_typed_for_source_validation(
            &program,
            &signatures,
            limits,
            profile,
            shared,
        )?
    };
    if let Some(authority) = &cpu_authority {
        let evidence = crate::dead_resources::validate_cpu(
            &source_lowering,
            &typed_ir,
            &signatures,
            limits,
            authority,
        )?;
        let mut budget = crate::ownership::CursorBudget::new(
            limits.max_steps,
            limits.max_tokens.saturating_mul(8),
            crate::kir::VerificationLimits::default().max_metadata_bytes,
        );
        typed_ir.bind_cpu_omitted_evidence(evidence, &mut budget)?;
    } else if profile != LanguageProfile::Legacy {
        // Omitted source shares the genuine CFG kernel checkpoints.
        crate::dead_resources::validate_with_shared(
            &source_lowering,
            &typed_ir,
            &signatures,
            limits,
            shared,
        )?;
    }
    let join_transfers = source_lowering.join_transfer_masks(&typed_ir)?;
    let field_actions = source_lowering.field_actions(&typed_ir)?;
    if let Some(source_report) = &effects {
        let declared = program
            .functions
            .iter()
            .filter(|f| f.kind != FunctionKind::ExternC)
            .filter_map(|f| f.declared_effects.map(|e| (f.name.clone(), e)))
            .collect();
        let ir_report = if let Some(cpu) = cpu {
            crate::effects::analyze_cpu_kir(
                typed_ir.program(),
                &declared,
                &effect_limits,
                &cpu.workers,
            )
            .map_err(|e| effects_budget_exit(&program, e))?
        } else if shared.is_some() {
            crate::effects::analyze_shared_kir(typed_ir.program(), &declared, &effect_limits)
                .map_err(|e| effects_budget_exit(&program, e))?
        } else {
            crate::effects::analyze_kir(typed_ir.program(), &declared, &effect_limits)
                .map_err(|e| effects_budget_exit(&program, e))?
        };
        crate::effects::validate_consistency(source_report, &ir_report)?;
    }
    Ok(CheckedProgram {
        program,
        signatures,
        typed_ir,
        join_transfers,
        field_actions,
        profile,
        effects,
        generic_provenance: None,
        source_witness: None,
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        reference_shared_schemas: Default::default(),
        jit_leaf_module_origin: false,
    })
}

// Iterative DFS, including explicit declarations: an inferred declaration may
// not hide inside a mixed explicit/inferred recursive component.
fn function_order<'a>(
    count: usize,
    function: impl Fn(usize) -> &'a Function,
    solver: &mut Solver,
    limits: &Limits,
) -> Result<Vec<usize>, Diagnostic> {
    let names: BTreeMap<_, _> = (0..count)
        .map(|index| (function(index).name.as_str(), index))
        .collect();
    let mut edges = vec![BTreeSet::new(); count];
    for (i, f) in (0..count).map(|index| (index, function(index))) {
        let mut todo = vec![(&f.body, 0)];
        while let Some((block, depth)) = todo.pop() {
            if depth >= limits.max_depth.min(256) {
                return Err(budget_exit(
                    f,
                    Diagnostic::new("E0200", "checker nesting limit exceeded", f.span),
                ));
            }
            for node in block {
                solver
                    .charge(node.span)
                    .map_err(|error| budget_exit(f, error))?;
                match &node.kind {
                    NodeKind::Word(n) | NodeKind::ForeignCall(n) => {
                        if let Some(j) = names.get(n.as_str()) {
                            edges[i].insert(*j);
                        }
                    }
                    NodeKind::Cpu(CpuOperation::Scope { body, .. }) => todo.push((body, depth + 1)),
                    NodeKind::Cpu(CpuOperation::Match { arms, .. }) => {
                        for body in arms {
                            todo.push((body, depth + 1));
                        }
                    }
                    NodeKind::SharedMatch {
                        success_body,
                        failure_body,
                        ..
                    } => {
                        todo.push((success_body, depth + 1));
                        todo.push((failure_body, depth + 1));
                    }
                    NodeKind::VariantMatch { arms, .. }
                    | NodeKind::VariantMatchExpr { arms, .. } => {
                        for (_, body) in arms {
                            todo.push((body, depth + 1));
                        }
                    }
                    NodeKind::If {
                        then_body,
                        else_body,
                    } => {
                        todo.push((then_body, depth + 1));
                        todo.push((else_body, depth + 1));
                    }
                    NodeKind::While { condition, body } => {
                        todo.push((condition, depth + 1));
                        todo.push((body, depth + 1));
                    }
                    NodeKind::FieldWith { body, .. }
                    | NodeKind::FieldWithExpr { body, .. }
                    | NodeKind::OctetWith { body, .. } => todo.push((body, depth + 1)),
                    _ => {}
                }
            }
        }
    }
    let edges: Vec<Vec<usize>> = edges.into_iter().map(|e| e.into_iter().collect()).collect();
    let mut colors = vec![0u8; edges.len()];
    let mut order = Vec::new();
    for start in 0..edges.len() {
        if colors[start] != 0 {
            continue;
        }
        colors[start] = 1;
        let mut stack = vec![(start, 0)];
        while let Some((node, next)) = stack.last_mut() {
            solver
                .charge(function(*node).span)
                .map_err(|error| budget_exit(function(*node), error))?;
            if *next == edges[*node].len() {
                let (done, _) = stack.pop().unwrap();
                colors[done] = 2;
                order.push(done);
                continue;
            }
            let target = edges[*node][*next];
            *next += 1;
            if colors[target] == 0 {
                colors[target] = 1;
                stack.push((target, 0));
            }
        }
    }
    let mut reverse = vec![Vec::new(); edges.len()];
    for (from, targets) in edges.iter().enumerate() {
        for &to in targets {
            reverse[to].push(from);
        }
    }
    let mut assigned = vec![false; edges.len()];
    for &start in order.iter().rev() {
        if assigned[start] {
            continue;
        }
        let mut members = Vec::new();
        let mut todo = vec![start];
        assigned[start] = true;
        while let Some(n) = todo.pop() {
            solver
                .charge(function(n).span)
                .map_err(|error| budget_exit(function(n), error))?;
            members.push(n);
            if members.len() > 128 {
                return Err(budget_exit(
                    function(n),
                    Diagnostic::new(
                        "I900",
                        "recursive component limit exceeded",
                        function(n).span,
                    ),
                ));
            }
            for &next in &reverse[n] {
                if !assigned[next] {
                    assigned[next] = true;
                    todo.push(next);
                }
            }
        }
        if (members.len() > 1 || edges[start].contains(&start))
            && let Some(&n) = members
                .iter()
                .find(|&&n| function(n).signature_origin == SignatureOrigin::Inferred)
        {
            return Err(Diagnostic::new(
                "I903",
                format!(
                    "recursive function `{}` requires an explicit stack signature; replace its inferred signature with a declared `[inputs -- outputs]` interface",
                    function(n).name
                ),
                function(n).span,
            ));
        }
    }
    Ok(order)
}

/// Resource-limit diagnostics (`I900` inference, `E0200` checker) raised while
/// checking `function` name it and say how to let it finish. Other diagnostics pass through.
fn budget_exit(function: &Function, mut error: Diagnostic) -> Diagnostic {
    if !matches!(error.code, "I900" | "E0200") {
        return error;
    }
    let advice = if function.signature_origin == SignatureOrigin::Inferred {
        format!(
            "word `{0}` has an inferred signature: declare an explicit `[inputs -- outputs]` stack signature for `{0}` or raise the limit",
            function.name
        )
    } else {
        format!(
            "while checking `{}`: split it into smaller words or raise the limit",
            function.name
        )
    };
    error.message = format!("{}; {advice}", error.message);
    if error.span == Span::default() {
        error.span = function.span;
    }
    error
}

/// Effect-analysis exhaustion (`EF900`) keeps its code and span. The word whose
/// source span holds the failing node is named, with the limits that let it finish.
fn effects_budget_exit(program: &Program, mut error: Diagnostic) -> Diagnostic {
    if error.code != "EF900" {
        return error;
    }
    let owner = (error.span != Span::default())
        .then(|| {
            program
                .functions
                .iter()
                .find(|f| f.span.start <= error.span.start && error.span.end <= f.span.end)
        })
        .flatten();
    error.message = match owner {
        Some(function) => format!(
            "{}; while analysing the effects of `{}`: split it into smaller words or raise Limits::max_steps, max_depth or max_stack_items",
            error.message, function.name
        ),
        None => format!(
            "{}; raised outside any single word: raise Limits::max_steps, max_depth, max_stack_items or max_functions",
            error.message
        ),
    };
    error
}

/// The type catalogue is solved before any word is checked, so a budget exit
/// there has no word to name; it names the limit that lets checking start.
fn setup_budget_exit(mut error: Diagnostic) -> Diagnostic {
    if error.code == "I900" {
        error.message = format!(
            "{}; raised before any word was checked while building the type catalogue: raise Limits::max_steps or Limits::max_tokens",
            error.message
        );
    }
    error
}

/// A template validation witness borrows the exact source. It is not an
/// execution certificate: materialized ordinary bodies still need check/KIR.
pub struct CheckedTemplates<'a> {
    source: &'a SourceProgram,
    declarations: BTreeMap<String, u32>,
    required: BTreeMap<String, crate::effects::EffectSet>,
}
impl CheckedTemplates<'_> {
    pub fn source(&self) -> &SourceProgram {
        self.source
    }
    pub fn declaration_id(&self, name: &str) -> Option<u32> {
        self.declarations.get(name).copied()
    }
    pub fn required_effects(&self, name: &str) -> Option<crate::effects::EffectSet> {
        self.required.get(name).copied()
    }
}
#[derive(Clone)]
struct GenericInterface {
    bounds: Vec<CapabilitySet>,
    inputs: Vec<InterfaceExpr>,
    outputs: Vec<InterfaceExpr>,
    effects: crate::effects::EffectSet,
}
fn capability(bound: CapabilitySet) -> u8 {
    if bound.contains(TypeConstraint::Integer) {
        INTEGER
    } else if bound.contains(TypeConstraint::Numeric) {
        NUMERIC
    } else {
        SCALAR
    }
}
fn generic_error(message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new("G001", message, span)
}
fn generic_expr(
    solver: &mut Solver,
    expression: impl Into<InterfaceExpr>,
    parameters: &[Ty],
    span: Span,
) -> Result<Ty, Diagnostic> {
    let expression = expression.into().data().ok_or_else(|| {
        Diagnostic::new(
            "CPU001",
            "control interface needs explicit symbolic control proof",
            span,
        )
    })?;
    solver.expression(expression, parameters, span)
}
pub fn check_generic_templates<'a>(
    source: &'a SourceProgram,
    limits: &Limits,
) -> Result<CheckedTemplates<'a>, Diagnostic> {
    check_generic_templates_owned(source, None, limits)
}

/// CPU source authority additionally requires the retained canonical source owner.
pub(crate) fn check_generic_templates_owned<'a>(
    source: &'a SourceProgram,
    source_owner: Option<&'a std::sync::Arc<SourceProgram>>,
    limits: &Limits,
) -> Result<CheckedTemplates<'a>, Diagnostic> {
    if source.declarations.len() > limits.max_functions.min(4096)
        || source.declarations.len() > limits.max_steps
    {
        return Err(Diagnostic::new(
            "G900",
            "generic declaration budget exceeded",
            Span::default(),
        ));
    }
    // This boundary precedes rigid primitive domains and the i64 ownership marker.
    // Source-type metadata never authorizes non-Copy executable generic bodies.
    for declaration in &source.declarations {
        if let Declaration::GenericWord(word) = declaration {
            if word.binders.len() > 8 {
                return Err(Diagnostic::new(
                    "G900",
                    "generic binder limit exceeded",
                    word.span,
                ));
            }
            for binder in &word.binders {
                if !(source.profile.is_shared() || source.profile.is_cpu())
                    && binder.bounds.legacy_constraint().is_none()
                {
                    return Err(generic_error(
                        "capability set is not supported by executable generic profiles",
                        binder.span,
                    ));
                }
            }
        }
    }
    if !(source.profile.is_text_bytes() || source.profile.is_cpu())
        && source.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::OwnedText
                    | crate::type_context::TypeDefinition::OwnedBytes
            )
        })
    {
        return Err(Diagnostic::new(
            "TX001",
            "unsupported owning Text/Bytes without the text-bytes experiment",
            Span::default(),
        ));
    }

    if !(source.profile.is_data() || source.profile.is_cpu())
        && (!source.constructors.declarations.is_empty()
            || !source.constructors.applications.is_empty()
            || !source.constructors.instances.is_empty())
    {
        return Err(Diagnostic::new(
            "DT001",
            "constructor metadata requires the data profile",
            Span::default(),
        ));
    }
    let context = crate::type_context::TypeContext::validate(
        &source.types,
        &crate::type_context::TypeContextLimits::default(),
    )
    .map_err(|e| type_context_error(e, Span::default()))?;
    if !(source.profile.is_shared() || source.profile.is_cpu()) && context.has_shared_descriptors()
    {
        return Err(Diagnostic::new(
            "DT001",
            "shared/weak and intrinsic outcome descriptors are unsupported in source profiles, including unused entries",
            Span::default(),
        ));
    }
    if !(source.profile.is_active_variants() || source.profile.is_cpu())
        && (source.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::TaggedUnion { .. }
            )
        }) || source
            .constructors
            .declarations
            .iter()
            .any(|declaration| declaration.tagged_union))
    {
        return Err(Diagnostic::new(
            "DT001",
            "tagged union declarations require active-variants-experiment-0, including unused templates",
            Span::default(),
        ));
    }
    let has_catalogue = !source.constructors.declarations.is_empty()
        || (source.profile.is_shared() || source.profile.is_cpu());
    if has_catalogue {
        source
            .constructors
            .validate_instances(&source.types, limits)?;
    } else {
        // The existing nongeneric standalone parser retains its exact ground
        // table and source origin contract. An empty catalogue cannot grant
        // application handles or instance authority.
        source.constructors.validate(&source.types, limits)?;
        if !source.constructors.instances.is_empty() {
            return Err(generic_error(
                "ground instances require constructor declarations",
                Span::default(),
            ));
        }
    }
    let mut checker = Checker {
        source: Some(source),
        cpu_program: None,
        cpu_workers: None,
        cpu_scopes: Vec::new(),
        template_declaration: None,
        cpu_function: None,
        cpu_node_types: BTreeMap::new(),
        cpu_block_types: BTreeMap::new(),
        signatures: BTreeMap::new(),
        foreign: BTreeSet::new(),
        solver: if (source.profile.is_data() || source.profile.is_cpu()) && has_catalogue {
            Solver::with_catalogue(limits, &context, &source.constructors)?
        } else {
            Solver::with_context(
                limits,
                &context,
                source.profile.is_data() || source.profile.is_cpu(),
            )?
        },
        limits,
        steps: 0,
        literal_bytes: 0,
        profile: source.profile,
        generics: BTreeMap::new(),
        type_parameters: Vec::new(),
        template_effects: None,
        template_calls: BTreeSet::new(),
        helper_effects: BTreeMap::new(),
        inferred_helpers: BTreeSet::new(),
    };
    if source.profile.is_cpu() {
        for index in 0..source.controls.len() {
            shared_templates::concrete_interface(
                source,
                &mut checker.solver,
                InterfaceSort::Control(ControlRef(index)),
                Span::default(),
            )?;
        }
    } else if !source.controls.is_empty() || !source.control_expressions.is_empty() {
        return Err(generic_error(
            "control sorts require the CPU source profile",
            Span::default(),
        ));
    }
    let mut declarations = BTreeMap::new();
    for (index, declaration) in source.declarations.iter().enumerate() {
        let (name, span, inputs, outputs) = match declaration {
            Declaration::Function(f) => (&f.name, f.span, f.inputs.len(), f.outputs.len()),
            Declaration::GenericWord(f) => (&f.name, f.span, f.inputs.len(), f.outputs.len()),
        };
        if name.len() > 256
            || inputs > limits.max_stack_items.min(65_536)
            || outputs > limits.max_stack_items.min(65_536)
        {
            return Err(Diagnostic::new(
                "G900",
                "generic interface budget exceeded",
                span,
            ));
        }
        for _ in 0..1 + name.len() + inputs + outputs {
            checker.solver.charge(span)?;
        }
        validate_name(name, span)?;
        if reserved_in_profile(name, checker.profile)
            || declarations.insert(name.clone(), index as u32).is_some()
        {
            return Err(generic_error(
                "duplicate or reserved source declaration",
                span,
            ));
        }
        match declaration {
            Declaration::Function(f) => {
                validate_function_interface(f, limits, &context, source.profile)?;
                validate_result_loans(f, limits, &context, source.profile)?;
                if f.signature_origin == SignatureOrigin::Specialized {
                    return Err(generic_error(
                        "source declarations cannot assert specialization origin",
                        span,
                    ));
                }
                checker.signatures.insert(
                    f.name.clone(),
                    SymbolicSignature {
                        inputs: f.inputs.iter().copied().map(TyMarker::Concrete).collect(),
                        outputs: f.outputs.iter().copied().map(TyMarker::Concrete).collect(),
                    },
                );
                checker
                    .helper_effects
                    .insert(f.name.clone(), f.declared_effects);
                if f.signature_origin == SignatureOrigin::Inferred {
                    checker.inferred_helpers.insert(f.name.clone());
                }
                if f.kind == FunctionKind::ExternC {
                    checker.foreign.insert(f.name.clone());
                }
            }
            Declaration::GenericWord(f) => {
                if f.name == "main" || f.binders.is_empty() || f.binders.len() > 8 {
                    return Err(generic_error(
                        "generic word needs 1..8 binders and cannot be main",
                        span,
                    ));
                }
                let mut names = BTreeSet::new();
                for binder in &f.binders {
                    if binder.name.len() > 64
                        || !crate::parser::valid_identifier(&binder.name)
                        || binder.name.contains('.')
                        || reserved_in_profile(&binder.name, checker.profile)
                        || !names.insert(binder.name.as_str())
                    {
                        return Err(generic_error(
                            "duplicate, invalid or reserved type binder",
                            binder.span,
                        ));
                    }
                    for _ in 0..binder.name.len() + 1 {
                        checker.solver.charge(binder.span)?;
                    }
                }
                for expression in f.inputs.iter().chain(&f.outputs) {
                    match expression.data() {
                        Some(TypeExpr::Ground(Type::BufferI64))
                            if !(source.profile.is_data() || source.profile.is_cpu()) =>
                        {
                            return Err(Diagnostic::new(
                                "G004",
                                "generic templates are scalar-only in this profile",
                                span,
                            ));
                        }
                        Some(TypeExpr::Parameter(n)) if n as usize >= f.binders.len() => {
                            return Err(generic_error(
                                "type parameter is outside its owning declaration",
                                span,
                            ));
                        }
                        _ => {}
                    }
                }
                checker.generics.insert(
                    f.name.clone(),
                    GenericInterface {
                        bounds: f.binders.iter().map(|b| b.bounds).collect(),
                        inputs: f.inputs.clone(),
                        outputs: f.outputs.clone(),
                        effects: f.declared_effects,
                    },
                );
            }
        }
    }
    let mut required = BTreeMap::new();
    let mut calls = BTreeMap::new();
    let mut generic_signatures = BTreeMap::new();
    let mut ownership_budget = crate::ownership::CursorBudget::new(
        limits.max_steps.saturating_mul(64),
        16_000_000,
        64 * 1024 * 1024,
    );
    let ownership_abstraction = if (source.profile.is_data() || source.profile.is_cpu())
        && !(source.profile.is_shared() || source.profile.is_cpu())
        && source
            .declarations
            .iter()
            .any(|d| matches!(d, Declaration::GenericWord(_)))
    {
        Some(template_ownership_context(source, &mut ownership_budget)?)
    } else {
        None
    };
    if source.profile.is_cpu() {
        let count = source.declarations.len();
        ownership_budget
            .charge_metadata(
                count,
                count,
                count.saturating_mul(std::mem::size_of::<usize>()),
            )
            .map_err(|error| Diagnostic::new(error.code, error.message, Span::default()))?;
        let mut ordinary = Vec::new();
        ordinary.try_reserve_exact(count).map_err(|_| {
            Diagnostic::new(
                "CPU900",
                "source function inventory allocation failed",
                Span::default(),
            )
        })?;
        ordinary.extend(source.declarations.iter().enumerate().filter_map(
            |(index, declaration)| matches!(declaration, Declaration::Function(_)).then_some(index),
        ));
        let function = |index: usize| match &source.declarations[ordinary[index]] {
            Declaration::Function(function) => function,
            Declaration::GenericWord(_) => unreachable!("ordinary source function inventory"),
        };
        let order = function_order(ordinary.len(), function, &mut checker.solver, limits)?;
        for index in order {
            checker.template_declaration = Some(ordinary[index] as u32);
            checker.cpu_function = Some(ordinary[index]);
            checker.template_effects = Some(crate::effects::EffectSet::empty());
            checker.template_calls.clear();
            checker.check_function_body(function(index))?;
        }
        checker.cpu_function = None;
        checker.template_declaration = None;
        checker.template_effects = None;
        checker.template_calls.clear();
    }
    for declaration in &source.declarations {
        let Declaration::GenericWord(word) = declaration else {
            continue;
        };
        checker.type_parameters.clear();
        checker.template_declaration = Some(declarations[&word.name]);
        checker.cpu_function = source
            .profile
            .is_cpu()
            .then_some(declarations[&word.name] as usize);
        for (ordinal, binder) in word.binders.iter().enumerate() {
            let id = crate::infer::BinderId {
                declaration: declarations[&word.name],
                ordinal: ordinal as u8,
            };
            let ty = if source.profile.is_shared() || source.profile.is_cpu() {
                checker
                    .solver
                    .rigid_with_bounds(id, binder.bounds, binder.span)?
            } else {
                checker
                    .solver
                    .rigid(id, capability(binder.bounds), binder.span)?
            };
            checker.type_parameters.push(ty);
        }
        if word.input_modes.len() != word.inputs.len()
            || word.result_loans.len() != word.outputs.len()
        {
            return Err(Diagnostic::new(
                "RL001",
                "incomplete symbolic returned loan metadata",
                word.span,
            ));
        }
        for (&expression, &mode) in word.inputs.iter().zip(&word.input_modes) {
            let ty = shared_templates::interface_expression(
                source,
                &mut checker.solver,
                expression,
                &checker.type_parameters,
                word.span,
            )?;
            if mode == ParameterMode::Copy {
                checker.solver.require_copy(
                    ty,
                    "Copy input requires a proved Copy type",
                    word.span,
                )?;
            } else if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                if !(source.profile.is_returned_loans() || source.profile.is_cpu()) {
                    return Err(Diagnostic::new(
                        "RL002",
                        "symbolic borrowing requires returned-loans-experiment-0",
                        word.span,
                    ));
                }
                if checker.solver.control_parts(ty, word.span)?.is_some() {
                    if !source.profile.is_cpu() {
                        return Err(generic_error(
                            "borrowed controls require CPU source checking",
                            word.span,
                        ));
                    }
                } else {
                    checker.solver.require_loan_type(ty, mode, word.span)?;
                }
            }
        }
        for (output, loan) in word.outputs.iter().zip(&word.result_loans) {
            let Some(loan) = loan else { continue };
            checker.solver.charge(word.span)?;
            if !(source.profile.is_returned_loans() || source.profile.is_cpu())
                || loan.path.len() >= limits.max_depth.min(128)
            {
                return Err(Diagnostic::new(
                    "RL004",
                    "unsupported symbolic returned loan profile or depth",
                    word.span,
                ));
            }
            let input = *word.inputs.get(loan.input).ok_or_else(|| {
                Diagnostic::new(
                    "RL003",
                    "invalid symbolic returned loan input ordinal",
                    word.span,
                )
            })?;
            let mode = word.input_modes[loan.input];
            if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                || mode == ParameterMode::In && loan.mode != ParameterMode::In
            {
                return Err(Diagnostic::new(
                    "RL004",
                    "symbolic returned loan source cannot grant permission",
                    word.span,
                ));
            }
            let mut projected = shared_templates::interface_expression(
                source,
                &mut checker.solver,
                input,
                &checker.type_parameters,
                word.span,
            )?;
            let expected = shared_templates::interface_expression(
                source,
                &mut checker.solver,
                *output,
                &checker.type_parameters,
                word.span,
            )?;
            if checker
                .solver
                .control_parts(projected, word.span)?
                .is_some()
            {
                if !source.profile.is_cpu()
                    || !loan.path.is_empty()
                    || !matches!(loan.mode, ParameterMode::In | ParameterMode::InOut)
                    || checker.solver.control_parts(expected, word.span)?.is_none()
                {
                    return Err(generic_error(
                        "returned control loan needs the whole exact control input",
                        word.span,
                    ));
                }
                checker.solver.unify_type(projected, expected, word.span)?;
                continue;
            }
            checker
                .solver
                .require_loan_type(projected, mode, word.span)?;
            for &step in &loan.path {
                checker.solver.charge(word.span)?;
                projected = match step {
                    LoanPathStep::RecordField(field) => checker
                        .solver
                        .loan_field_type(projected, field, word.span)?,
                    LoanPathStep::SharedPayload { family }
                        if (source.profile.is_shared() || source.profile.is_cpu())
                            && loan.mode == ParameterMode::In =>
                    {
                        if !matches!(
                            family,
                            crate::type_context::SharedHandleFamily::LocalStrong
                                | crate::type_context::SharedHandleFamily::AtomicStrong
                        ) {
                            return Err(Diagnostic::new(
                                "RL004",
                                "returned payload path requires a strong family",
                                word.span,
                            ));
                        }
                        checker
                            .solver
                            .shared_payload_type(projected, family, word.span)?
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "RL004",
                            "returned payload path requires immutable shared source profile",
                            word.span,
                        ));
                    }
                };
            }
            checker
                .solver
                .require_result_loan_type(projected, loan.mode, word.span)?;
            checker.solver.unify_type(projected, expected, word.span)?;
        }
        let cpu_signature = if source.profile.is_cpu() {
            let count = word
                .inputs
                .len()
                .checked_add(word.outputs.len())
                .and_then(|count| count.checked_add(checker.type_parameters.len()))
                .ok_or_else(|| {
                    Diagnostic::new(
                        "CPU900",
                        "generic source interface count overflow",
                        word.span,
                    )
                })?;
            let bytes = count
                .checked_mul(std::mem::size_of::<TyMarker>())
                .and_then(|bytes| {
                    bytes.checked_add(std::mem::size_of::<(usize, (SymbolicSignature, Vec<Ty>))>())
                })
                .ok_or_else(|| {
                    Diagnostic::new(
                        "CPU900",
                        "generic source interface metadata overflow",
                        word.span,
                    )
                })?;
            ownership_budget
                .charge_metadata(count.saturating_add(1), count.saturating_add(1), bytes)
                .map_err(|cause| Diagnostic::new(cause.code, cause.message, word.span))?;
            let mut signature = SymbolicSignature {
                inputs: Vec::new(),
                outputs: Vec::new(),
            };
            for (expressions, target) in [
                (&word.inputs, &mut signature.inputs),
                (&word.outputs, &mut signature.outputs),
            ] {
                target.try_reserve_exact(expressions.len()).map_err(|_| {
                    Diagnostic::new(
                        "CPU900",
                        "generic source interface allocation failed",
                        word.span,
                    )
                })?;
                for expression in expressions {
                    let ty = shared_templates::interface_expression(
                        source,
                        &mut checker.solver,
                        *expression,
                        &checker.type_parameters,
                        word.span,
                    )?;
                    target.push(TyMarker::Variable(ty));
                }
            }
            let mut parameters = Vec::new();
            parameters
                .try_reserve_exact(checker.type_parameters.len())
                .map_err(|_| {
                    Diagnostic::new(
                        "CPU900",
                        "original generic parameter allocation failed",
                        word.span,
                    )
                })?;
            parameters.extend_from_slice(&checker.type_parameters);
            Some((signature, parameters))
        } else {
            None
        };
        let mut input = checker.solver.empty();
        for (ordinal, expression) in word.inputs.iter().enumerate() {
            let ty = if let Some((signature, _)) = &cpu_signature {
                checker.ty(signature.inputs[ordinal], word.span)?
            } else {
                shared_templates::interface_expression(
                    source,
                    &mut checker.solver,
                    *expression,
                    &checker.type_parameters,
                    word.span,
                )?
            };
            input = checker.solver.push(input, ty, word.span)?;
        }
        checker.template_effects = Some(crate::effects::EffectSet::empty());
        checker.template_calls.clear();
        let result = checker
            .block(&word.body, Flow::new(input, false), BTreeMap::new(), 0)
            .map_err(|mut e| {
                e.message = format!("template {}: {}", word.name, e.message);
                e
            })?;
        if !result.is_dead() {
            let mut expected = checker.solver.empty();
            for (ordinal, expression) in word.outputs.iter().enumerate() {
                let ty = if let Some((signature, _)) = &cpu_signature {
                    checker.ty(signature.outputs[ordinal], word.span)?
                } else {
                    shared_templates::interface_expression(
                        source,
                        &mut checker.solver,
                        *expression,
                        &checker.type_parameters,
                        word.span,
                    )?
                };
                expected = checker.solver.push(expected, ty, word.span)?;
            }
            checker
                .solver
                .unify_row(result.row(), expected, word.span)
                .map_err(|mut e| {
                    e.message = format!("template {} result: {}", word.name, e.message);
                    e
                })?;
        }
        if (source.profile.is_data() || source.profile.is_cpu())
            && !(source.profile.is_returned_loans() || source.profile.is_cpu())
        {
            verify_template_ownership(
                source,
                word,
                limits,
                ownership_abstraction.as_ref().unwrap(),
                &mut ownership_budget,
            )?;
        }
        if let Some(signature) = cpu_signature {
            generic_signatures.insert(declarations[&word.name] as usize, signature);
        }
        required.insert(word.name.clone(), checker.template_effects.take().unwrap());
        calls.insert(
            word.name.clone(),
            std::mem::take(&mut checker.template_calls),
        );
    }
    checker.cpu_function = None;
    // Only calls encountered on live validation paths form effect cycles.
    // The parent elaborator separately validates symbolic specialization keys.
    for declaration in &source.declarations {
        let Declaration::GenericWord(word) = declaration else {
            continue;
        };
        let mut todo: Vec<_> = calls[&word.name].iter().cloned().collect();
        let mut visited = BTreeSet::new();
        while let Some(name) = todo.pop() {
            checker.solver.charge(word.span)?;
            if name == word.name {
                required
                    .get_mut(&word.name)
                    .unwrap()
                    .insert(crate::effects::Effect::NonterminationPossible);
                break;
            }
            if visited.insert(name.clone())
                && let Some(next) = calls.get(&name)
            {
                for target in next {
                    checker.solver.charge(word.span)?;
                    todo.push(target.clone());
                }
            }
        }
        if !required[&word.name].is_subset(word.declared_effects) {
            return Err(Diagnostic::new(
                "EF002",
                format!(
                    "template {} effects exceed the declared upper bound",
                    word.name
                ),
                word.span,
            ));
        }
    }
    if (source.profile.is_returned_loans() || source.profile.is_cpu())
        && let Some(abstraction) = &ownership_abstraction
    {
        verify_returned_template_ownership(source, limits, abstraction, &mut ownership_budget)?;
    }
    if source.profile.is_shared() || source.profile.is_cpu() {
        let facts = if source.profile.is_cpu() {
            Some(freeze_cpu_template_nodes(
                &mut checker.solver,
                std::mem::take(&mut checker.cpu_node_types),
                std::mem::take(&mut checker.cpu_block_types),
                source,
                &checker.signatures,
                &generic_signatures,
                &mut ownership_budget,
            )?)
        } else {
            None
        };
        shared_templates::validate_shared_templates(source, source_owner, limits, facts.as_ref())?;
    }
    Ok(CheckedTemplates {
        source,
        declarations,
        required,
    })
}

#[derive(Clone, Copy)]
enum TyMarker {
    Concrete(InterfaceSort),
    Variable(Ty),
}
#[derive(Clone)]
struct SymbolicSignature {
    inputs: Vec<TyMarker>,
    outputs: Vec<TyMarker>,
}
#[derive(Clone, Copy)]
struct Flow {
    row: Row,
    dead: bool,
    // Relative to the current block's entry, independently of actual
    // reachability inherited from an earlier trap in a parent block.
    can_continue: bool,
}
impl Flow {
    fn row(self) -> Row {
        self.row
    }
    fn is_dead(self) -> bool {
        self.dead
    }
    fn new(row: Row, dead: bool) -> Self {
        Self {
            row,
            dead,
            can_continue: true,
        }
    }
}
struct Checker<'a> {
    source: Option<&'a SourceProgram>,
    cpu_program: Option<&'a Program>,
    cpu_workers: Option<&'a cpu_source_semantics::WorkerInstances>,
    cpu_scopes: Vec<String>,
    template_declaration: Option<u32>,
    cpu_function: Option<usize>,
    cpu_node_types: BTreeMap<(usize, usize), CpuRawNodeTypes>,
    cpu_block_types: BTreeMap<(usize, usize), CpuRawNodeTypes>,
    literal_bytes: usize,
    signatures: BTreeMap<String, SymbolicSignature>,
    foreign: BTreeSet<String>,
    solver: Solver,
    limits: &'a Limits,
    steps: usize,
    profile: LanguageProfile,
    generics: BTreeMap<String, GenericInterface>,
    type_parameters: Vec<Ty>,
    template_effects: Option<crate::effects::EffectSet>,
    template_calls: BTreeSet<String>,
    helper_effects: BTreeMap<String, Option<crate::effects::EffectSet>>,
    inferred_helpers: BTreeSet<String>,
}
impl Checker<'_> {
    /// Budget exits name the word being checked and the annotation or limit
    /// that lets it finish; the diagnostic code and the first message clause stay stable.
    fn check_function_body(&mut self, function: &Function) -> Result<(), Diagnostic> {
        self.check_function_body_unnamed(function)
            .map_err(|error| budget_exit(function, error))
    }
    fn check_function_body_unnamed(&mut self, function: &Function) -> Result<(), Diagnostic> {
        let mut bindings = BTreeMap::new();
        for param in &function.params {
            validate_name(&param.name, param.span)?;
            if reserved_in_profile(&param.name, self.profile)
                || self.signatures.contains_key(&param.name)
                || bindings
                    .insert(
                        param.name.clone(),
                        self.solver.interface(param.ty, param.span)?,
                    )
                    .is_some()
            {
                return Err(Diagnostic::new(
                    "E0202",
                    format!("duplicate or reserved binding {}", param.name),
                    param.span,
                ));
            }
        }
        if bindings.len() > self.limits.max_locals {
            return Err(Diagnostic::new(
                "E0200",
                "local binding limit exceeded",
                function.span,
            ));
        }
        if function.kind == FunctionKind::ExternC {
            return Ok(());
        }
        let inferred = function.signature_origin == SignatureOrigin::Inferred;
        let initial = if inferred {
            self.solver.fresh_row(function.span)?
        } else if function.kind == FunctionKind::Word {
            self.solver
                .row_from_sorts(&function.inputs, function.span)?
        } else {
            self.solver.empty()
        };
        let result = self.block(&function.body, Flow::new(initial, false), bindings, 0)?;
        if inferred && result.is_dead() {
            return Err(Diagnostic::new(
                "I901",
                format!(
                    "{} has no normal result row; add an explicit stack signature",
                    function.name
                ),
                function.span,
            ));
        }
        let result_row = result.row();
        if inferred {
            let (input_tail, inputs) = self.solver.split(initial, function.span)?;
            let (output_tail, outputs) = self.solver.split(result_row, function.span)?;
            if input_tail != output_tail {
                return Err(Diagnostic::new(
                    "I902",
                    "inferred word does not preserve its caller stack row",
                    function.span,
                ));
            }
            self.signatures.insert(
                function.name.clone(),
                SymbolicSignature {
                    inputs: inputs.into_iter().map(TyMarker::Variable).collect(),
                    outputs: outputs.into_iter().map(TyMarker::Variable).collect(),
                },
            );
        } else if !result.is_dead() {
            let expected = self
                .solver
                .row_from_sorts(&function.outputs, function.span)?;
            self.solver
                .unify_row(result_row, expected, function.span)
                .map_err(|error| {
                    if error.code == "I900" {
                        error
                    } else {
                        Diagnostic::new(
                            "E0206",
                            format!(
                                "{} returns stack {}, expected {}",
                                function.name,
                                self.solver.view(result_row),
                                self.solver.view(expected),
                            ),
                            function.span,
                        )
                    }
                })?;
        }
        Ok(())
    }

    fn ty(&self, t: TyMarker, span: Span) -> Result<Ty, Diagnostic> {
        match t {
            TyMarker::Concrete(t) => self.solver.known_interface(t, span),
            TyMarker::Variable(t) => Ok(t),
        }
    }
    fn call(
        &mut self,
        name: &str,
        stack: &mut Row,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        let signature = self.signatures[name].clone();
        if self.template_effects.is_some()
            && !self
                .source
                .zip(self.template_declaration)
                .is_some_and(|(source, declaration)| {
                    matches!(
                        source.declarations.get(declaration as usize),
                        Some(Declaration::Function(_))
                    )
                })
        {
            if self.inferred_helpers.contains(name) {
                return Err(generic_error(
                    format!("generic template calls require an explicit helper interface: {name}"),
                    span,
                ));
            }
            for ty in signature.inputs.iter().chain(&signature.outputs) {
                if (self.profile.is_shared() || self.profile.is_cpu())
                    && !self.foreign.contains(name)
                {
                    if let TyMarker::Concrete(ground) = ty {
                        if let InterfaceSort::Data(data) = ground {
                            self.solver
                                .context()
                                .type_id_of(*data)
                                .map_err(|e| type_context_error(e, span))?;
                        } else if !self.profile.is_cpu() {
                            return Err(generic_error(
                                "control call requires CPU source checking",
                                span,
                            ));
                        }
                    }
                    continue;
                }
                if (self.profile.is_data() || self.profile.is_cpu())
                    && !self.foreign.contains(name)
                    && let TyMarker::Concrete(ground) = ty
                    && self
                        .solver
                        .context()
                        .executable_owner(data_sort(*ground, span)?)
                        .map_err(|e| type_context_error(e, span))?
                {
                    // A synchronous declared resource interface preserves its
                    // real ground type here. The universal ownership pass
                    // independently authenticates takes and parent reborrows.
                    if matches!(
                        crate::check::data_definition_of(self.solver.context(), *ground),
                        Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                    ) {
                        self.solver
                            .context()
                            .union_ownership_shape(data_sort(*ground, span)?, Default::default())
                            .map_err(|e| type_context_error(e, span))?;
                    } else {
                        self.solver
                            .context()
                            .ownership_shape(data_sort(*ground, span)?, Default::default())
                            .map_err(|e| type_context_error(e, span))?;
                    }
                } else {
                    self.solver.require_copy(
                        self.ty(*ty, span)?,
                        "generic templates cannot call unsupported resource interfaces",
                        span,
                    )?;
                }
            }
            if !self.foreign.contains(name) {
                let effect = self
                    .helper_effects
                    .get(name)
                    .copied()
                    .flatten()
                    .ok_or_else(|| {
                        generic_error(
                            format!("generic helper {name} requires declared effects"),
                            span,
                        )
                    })?;
                if !dead {
                    self.template_effects = Some(self.template_effects.unwrap().union(effect));
                }
            }
        }
        self.apply_call(&signature, stack, span, dead, name)
    }
    fn apply_call(
        &mut self,
        signature: &SymbolicSignature,
        stack: &mut Row,
        span: Span,
        dead: bool,
        name: &str,
    ) -> Result<(), Diagnostic> {
        if dead && self.template_effects.is_some() && !self.profile.is_cpu() {
            for ty in signature.inputs.iter().chain(&signature.outputs) {
                self.solver.require_copy(
                    self.ty(*ty, span)?,
                    &format!(
                        "unreachable resource call {name} requires source ownership validation"
                    ),
                    span,
                )?;
            }
        }
        for expected in signature.inputs.iter().rev() {
            let actual = self.solver.pop(stack, span)?;
            self.solver
                .unify_type(actual, self.ty(*expected, span)?, span)?;
        }
        for t in &signature.outputs {
            *stack = self.solver.push(*stack, self.ty(*t, span)?, span)?;
        }
        Ok(())
    }
    fn generic_call(
        &mut self,
        name: &str,
        arguments: &[TypeExpr],
        stack: &mut Row,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        if name.len() > 256 || !crate::parser::valid_identifier(name) {
            return Err(Diagnostic::new(
                "G900",
                "generic callee name budget or spelling is invalid",
                span,
            ));
        }
        if self.template_effects.is_none() {
            return Err(Diagnostic::new(
                "G901",
                "generic calls require source elaboration",
                span,
            ));
        }
        let interface = self
            .generics
            .get(name)
            .ok_or_else(|| generic_error(format!("unknown generic template {name}"), span))?;
        if arguments.len() != interface.bounds.len() {
            return Err(generic_error("generic type argument count mismatch", span));
        }
        for _ in 0..interface.inputs.len() + interface.outputs.len() + arguments.len() {
            self.solver.charge(span)?;
        }
        let interface = interface.clone();
        let args = arguments
            .iter()
            .map(|arg| generic_expr(&mut self.solver, *arg, &self.type_parameters, span))
            .collect::<Result<Vec<_>, _>>()?;
        for (arg, bound) in args.iter().zip(&interface.bounds) {
            if self.profile.is_shared() || self.profile.is_cpu() {
                self.solver.require_bounds(*arg, *bound, span)?;
            } else if *bound == CapabilitySet::single(TypeConstraint::Copy) {
                self.solver
                    .require_copy(*arg, "generic argument does not satisfy Copy", span)?;
            } else {
                self.solver.require(
                    *arg,
                    capability(*bound),
                    "generic argument does not satisfy the entire required capability",
                    span,
                )?;
            }
        }
        let inputs = interface
            .inputs
            .iter()
            .map(|e| {
                shared_templates::interface_expression(
                    self.source.ok_or_else(|| {
                        generic_error("missing original generic interface source", span)
                    })?,
                    &mut self.solver,
                    *e,
                    &args,
                    span,
                )
                .map(TyMarker::Variable)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = interface
            .outputs
            .iter()
            .map(|e| {
                shared_templates::interface_expression(
                    self.source.ok_or_else(|| {
                        generic_error("missing original generic interface source", span)
                    })?,
                    &mut self.solver,
                    *e,
                    &args,
                    span,
                )
                .map(TyMarker::Variable)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.apply_call(
            &SymbolicSignature { inputs, outputs },
            stack,
            span,
            dead,
            name,
        )?;
        if !dead {
            self.template_effects = Some(self.template_effects.unwrap().union(interface.effects));
            self.template_calls.insert(name.into());
        }
        Ok(())
    }
    fn source_record_new(
        &mut self,
        expression: TypeExpr,
        stack: &mut Row,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !(self.profile.is_data() || self.profile.is_cpu()) || self.template_effects.is_none() {
            return Err(Diagnostic::new(
                "G901",
                "source record applications require generic elaboration",
                span,
            ));
        }
        let record = generic_expr(&mut self.solver, expression, &self.type_parameters, span)?;
        let fields = self.solver.application_fields(record, span)?;
        for expected in fields.into_iter().rev() {
            let actual = self.solver.pop(stack, span)?;
            self.solver.unify_type(actual, expected, span)?;
        }
        *stack = self.solver.push(*stack, record, span)?;
        Ok(())
    }
    fn source_record_get(
        &mut self,
        expression: TypeExpr,
        field: usize,
        stack: &mut Row,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !(self.profile.is_data() || self.profile.is_cpu()) || self.template_effects.is_none() {
            return Err(Diagnostic::new(
                "G901",
                "source record applications require generic elaboration",
                span,
            ));
        }
        let record = generic_expr(&mut self.solver, expression, &self.type_parameters, span)?;
        let fields = self.solver.application_fields(record, span)?;
        let result = *fields
            .get(field)
            .ok_or_else(|| Diagnostic::new("G001", "constructor field ordinal is invalid", span))?;
        self.solver.require_copy(
            result,
            "field.get cannot extract an owner; use field.with",
            span,
        )?;
        let actual = self.solver.pop(stack, span)?;
        self.solver.unify_type(actual, record, span)?;
        *stack = self.solver.push(*stack, result, span)?;
        Ok(())
    }
    /// Rigid field typing is independent of the later ownership cursor. No binder
    /// gains scalar capabilities by its zero-resource ownership abstraction.
    fn check_field_action(
        &mut self,
        expression: TypeExpr,
        field: usize,
        action: crate::ast::FieldAction,
        stack: &mut Row,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if !(self.profile.is_data() || self.profile.is_cpu()) {
            return Err(Diagnostic::new(
                "DT001",
                "partial fields require data profile",
                span,
            ));
        }
        let (record, result) = match expression {
            TypeExpr::Ground(ty) => {
                if !source_executable_owner(
                    self.solver.context(),
                    ty,
                    self.profile.is_shared() || self.profile.is_cpu(),
                    span,
                )? {
                    return Err(Diagnostic::new(
                        "DT002",
                        "partial fields require an owning record",
                        span,
                    ));
                }
                let crate::type_context::TypeDefinition::Record { fields, .. } =
                    crate::check::data_definition_of(self.solver.context(), ty)
                        .map_err(|e| type_context_error(e, span))?
                else {
                    return Err(Diagnostic::new(
                        "DT001",
                        "partial fields require a record",
                        span,
                    ));
                };
                let field_type = self
                    .solver
                    .context()
                    .ground_type(
                        fields
                            .get(field)
                            .ok_or_else(|| {
                                Diagnostic::new("DT001", "invalid partial field ordinal", span)
                            })?
                            .ty,
                    )
                    .map_err(|e| type_context_error(e, span))?;
                (
                    self.solver.concrete(ty, span)?,
                    self.solver.concrete(field_type, span)?,
                )
            }
            _ => {
                let record =
                    generic_expr(&mut self.solver, expression, &self.type_parameters, span)?;
                let result = *self
                    .solver
                    .application_fields(record, span)?
                    .get(field)
                    .ok_or_else(|| {
                        Diagnostic::new("DT001", "invalid partial field ordinal", span)
                    })?;
                (record, result)
            }
        };
        let parent = self.solver.pop(stack, span)?;
        self.solver.unify_type(parent, record, span)?;
        if action == crate::ast::FieldAction::Take {
            *stack = self.solver.push(*stack, result, span)?;
        } else {
            let incoming = self.solver.pop(stack, span)?;
            self.solver.unify_type(incoming, result, span)?;
        }
        Ok(())
    }
    #[inline(never)]
    fn check_octet_projection(
        &mut self,
        node: &Node,
        target: &mut Row,
        dead: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let NodeKind::OctetWith { text, body } = &node.kind else {
            unreachable!()
        };
        if !(self.profile.is_text_views() || self.profile.is_cpu()) {
            return Err(Diagnostic::new(
                "TX900",
                "octet views require their explicit lexical profile",
                node.span,
            ));
        }
        for _ in 0..2 {
            let actual = self.solver.pop(target, node.span)?;
            let expected = self.solver.concrete(Type::I64, node.span)?;
            self.solver.unify_type(actual, expected, node.span)?;
        }
        let ty = source_octet_type(
            self.solver.context(),
            *text,
            self.profile.is_shared() || self.profile.is_cpu(),
        )?;
        let actual = self.solver.pop(target, node.span)?;
        let expected = self.solver.concrete(ty, node.span)?;
        self.solver.unify_type(actual, expected, node.span)?;
        *target = self.solver.push(*target, expected, node.span)?;
        if let Some(effects) = &mut self.template_effects {
            effects.insert(crate::effects::Effect::Trap);
        }
        let result = self.block(body, Flow::new(*target, *dead), bindings.clone(), depth + 1)?;
        *target = result.row();
        *dead = result.is_dead();
        *can_continue &= result.can_continue;
        Ok(())
    }
    #[inline(never)]
    fn check_projection(
        &mut self,
        node: &Node,
        target: &mut Row,
        dead: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let (record, field, body) = match &node.kind {
            NodeKind::FieldWith {
                record_type,
                field,
                mode,
                body,
            } => {
                if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                    || !source_executable_owner(
                        self.solver.context(),
                        *record_type,
                        self.profile.is_shared() || self.profile.is_cpu(),
                        node.span,
                    )?
                {
                    return Err(Diagnostic::new(
                        "DT002",
                        "projection requires an executable owner and in/inout",
                        node.span,
                    ));
                }
                (self.solver.concrete(*record_type, node.span)?, *field, body)
            }
            NodeKind::FieldWithExpr {
                record_type,
                field,
                mode,
                body,
            } => {
                if !matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                    return Err(Diagnostic::new(
                        "DT002",
                        "projection requires in/inout",
                        node.span,
                    ));
                }
                (
                    generic_expr(
                        &mut self.solver,
                        *record_type,
                        &self.type_parameters,
                        node.span,
                    )?,
                    *field,
                    body,
                )
            }
            _ => unreachable!("projection dispatch"),
        };
        let field_type = if matches!(node.kind, NodeKind::FieldWithExpr { .. }) {
            *self
                .solver
                .application_fields(record, node.span)?
                .get(field)
                .ok_or_else(|| Diagnostic::new("DT001", "invalid projection field", node.span))?
        } else {
            let NodeKind::FieldWith { record_type, .. } = node.kind else {
                unreachable!()
            };
            let crate::type_context::TypeDefinition::Record { fields, .. } =
                crate::check::data_definition_of(self.solver.context(), record_type)
                    .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
            else {
                return Err(Diagnostic::new(
                    "DT001",
                    "projection requires a record",
                    node.span,
                ));
            };
            let ty = self
                .solver
                .context()
                .ground_type(
                    fields
                        .get(field)
                        .ok_or_else(|| {
                            Diagnostic::new("DT001", "invalid projection field", node.span)
                        })?
                        .ty,
                )
                .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?;
            if !source_executable_owner(
                self.solver.context(),
                ty,
                self.profile.is_shared() || self.profile.is_cpu(),
                node.span,
            )? {
                return Err(Diagnostic::new(
                    "DT002",
                    "Copy fields use field.get",
                    node.span,
                ));
            }
            self.solver.concrete(ty, node.span)?
        };
        let actual = self.solver.pop(target, node.span)?;
        self.solver.unify_type(actual, record, node.span)?;
        *target = self.solver.push(*target, field_type, node.span)?;
        let result = self.block(body, Flow::new(*target, *dead), bindings.clone(), depth + 1)?;
        *target = result.row();
        *dead = result.is_dead();
        *can_continue &= result.can_continue;
        Ok(())
    }
    // Isolate recursive control frames from the larger nonrecursive
    // primitive dispatcher, including in unoptimized compiler builds.
    #[inline(never)]
    fn variant_match_types<'n>(
        &mut self,
        node: &'n Node,
    ) -> Result<VariantMatchTypes<'n>, Diagnostic> {
        let (expected, payloads, arms) = match &node.kind {
            NodeKind::VariantMatch { union_type, arms } => {
                let expected = self.solver.concrete(*union_type, node.span)?;
                let payloads = arms
                    .iter()
                    .map(|(tag, _)| {
                        nominal_variant_payload_type(
                            self.solver.context(),
                            *union_type,
                            *tag,
                            node.span,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .map(|ty| self.solver.concrete(ty, node.span))
                    .collect::<Result<Vec<_>, _>>()?;
                (expected, payloads, arms)
            }
            NodeKind::VariantMatchExpr { union_type, arms } => {
                let expected = generic_expr(
                    &mut self.solver,
                    *union_type,
                    &self.type_parameters,
                    node.span,
                )?;
                let payloads = self.solver.application_variants(expected, node.span)?;
                if self.solver.application_is_copy(expected, node.span)?
                    && let Some(effects) = self.template_effects.as_mut()
                {
                    effects.insert(crate::effects::Effect::Trap);
                }
                (expected, payloads, arms)
            }
            _ => unreachable!(),
        };
        if arms.len() != payloads.len()
            || arms
                .iter()
                .enumerate()
                .any(|(tag, (actual, _))| tag != *actual)
        {
            return Err(Diagnostic::new(
                "DT001",
                "variant match requires each case exactly once in declaration order",
                node.span,
            ));
        }
        Ok((expected, payloads, arms))
    }
    #[inline(never)]
    fn check_variant_match(
        &mut self,
        node: &Node,
        target: &mut Row,
        unreachable: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let (expected, payloads, arms) = self.variant_match_types(node)?;
        let input = self.solver.pop(target, node.span)?;
        self.solver.unify_type(input, expected, node.span)?;
        let mut merged: Option<Flow> = None;
        for ((_, body), payload) in arms.iter().zip(payloads) {
            let row = self.solver.push(*target, payload, node.span)?;
            let next = self.block(
                body,
                Flow::new(row, *unreachable),
                bindings.clone(),
                depth + 1,
            )?;
            if let Some(previous) = merged {
                if !previous.is_dead() && !next.is_dead() {
                    self.solver
                        .unify_row(previous.row(), next.row(), node.span)?;
                    merged = Some(previous);
                } else if previous.is_dead() && !next.is_dead() {
                    merged = Some(next);
                } else {
                    merged = Some(previous);
                }
            } else {
                merged = Some(next);
            }
        }
        if let Some(result) = merged {
            *target = result.row();
            *unreachable = result.is_dead();
            *can_continue &= result.can_continue;
        }
        self.solver.check_stack(*target, node.span)?;
        Ok(())
    }
    fn check_shared_operation(&mut self, node: &Node, stack: &mut Row) -> Result<(), Diagnostic> {
        use crate::type_context::SharedHandleFamily::*;
        let NodeKind::SharedOperation {
            operation,
            family,
            payload,
        } = node.kind
        else {
            unreachable!()
        };
        if !(self.profile.is_shared() || self.profile.is_cpu()) {
            return Err(Diagnostic::new(
                "DT001",
                "sharing requires original-source shared profile",
                node.span,
            ));
        }
        let strong = matches!(family, LocalStrong | AtomicStrong);
        if matches!(
            operation,
            SharedOperation::New | SharedOperation::Downgrade | SharedOperation::Payload
        ) && !strong
            || operation == SharedOperation::Empty && strong
        {
            return Err(Diagnostic::new(
                "DT001",
                "invalid shared operation family",
                node.span,
            ));
        }
        let payload = generic_expr(&mut self.solver, payload, &self.type_parameters, node.span)?;
        let handle =
            self.solver
                .intrinsic_application(shared_intrinsic(family), payload, node.span)?;
        if operation != SharedOperation::Empty {
            let input = self.solver.pop(stack, node.span)?;
            self.solver.unify_type(
                input,
                if operation == SharedOperation::New {
                    payload
                } else {
                    handle
                },
                node.span,
            )?;
        }
        let output = match operation {
            SharedOperation::Drop => None,
            SharedOperation::Payload => {
                self.solver.prove_payload_access(payload, node.span)?;
                Some(payload)
            }
            SharedOperation::Downgrade => Some(self.solver.intrinsic_application(
                shared_intrinsic(if family == LocalStrong {
                    LocalWeak
                } else {
                    AtomicWeak
                }),
                payload,
                node.span,
            )?),
            _ => Some(handle),
        };
        if let Some(output) = output {
            *stack = self.solver.push(*stack, output, node.span)?;
        }
        if let Some(effects) = self.template_effects.as_mut() {
            *effects = effects.union(crate::effects::shared_effects(operation, family));
        }
        Ok(())
    }

    #[inline(never)]
    fn check_shared_match(
        &mut self,
        node: &Node,
        target: &mut Row,
        unreachable: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        use crate::type_context::SharedHandleFamily::*;
        let NodeKind::SharedMatch {
            operation,
            family,
            payload,
            success_body,
            failure_body,
        } = &node.kind
        else {
            unreachable!()
        };
        if !(self.profile.is_shared() || self.profile.is_cpu())
            || !matches!(
                (*operation, *family),
                (SharedMatchOperation::Upgrade, LocalWeak | AtomicWeak)
                    | (SharedMatchOperation::Unwrap, LocalStrong | AtomicStrong)
            )
        {
            return Err(Diagnostic::new(
                "DT001",
                "invalid shared match profile or family",
                node.span,
            ));
        }
        let payload = generic_expr(&mut self.solver, *payload, &self.type_parameters, node.span)?;
        let input_type =
            self.solver
                .intrinsic_application(shared_intrinsic(*family), payload, node.span)?;
        let input = self.solver.pop(target, node.span)?;
        self.solver.unify_type(input, input_type, node.span)?;
        let success = if *operation == SharedMatchOperation::Upgrade {
            self.solver.intrinsic_application(
                shared_intrinsic(if *family == LocalWeak {
                    LocalStrong
                } else {
                    AtomicStrong
                }),
                payload,
                node.span,
            )?
        } else {
            payload
        };
        if let Some(effects) = self.template_effects.as_mut() {
            *effects = effects.union(crate::effects::shared_match_effects(*operation, *family));
        }
        let mut merged: Option<Flow> = None;
        for (body, argument) in [
            (success_body, Some(success)),
            (
                failure_body,
                (*operation == SharedMatchOperation::Unwrap).then_some(input_type),
            ),
        ] {
            let mut row = *target;
            if let Some(argument) = argument {
                row = self.solver.push(row, argument, node.span)?;
            }
            let next = self.block(
                body,
                Flow::new(row, *unreachable),
                bindings.clone(),
                depth + 1,
            )?;
            if let Some(previous) = merged {
                if !previous.is_dead() && !next.is_dead() {
                    self.solver
                        .unify_row(previous.row(), next.row(), node.span)?;
                }
                merged = Some(if previous.is_dead() && !next.is_dead() {
                    next
                } else {
                    previous
                });
            } else {
                merged = Some(next);
            }
        }
        if let Some(result) = merged {
            *target = result.row();
            *unreachable = result.is_dead();
            *can_continue &= result.can_continue;
        }
        Ok(())
    }

    fn cpu_apply_row(
        &mut self,
        row: &mut Row,
        inputs: &[Ty],
        outputs: &[Ty],
        span: Span,
    ) -> Result<(), Diagnostic> {
        for expected in inputs.iter().rev() {
            let actual = self.solver.pop(row, span)?;
            self.solver.unify_type(actual, *expected, span)?;
        }
        for output in outputs {
            *row = self.solver.push(*row, *output, span)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn cpu_atomic_row(
        &mut self,
        operation: CpuAtomicOperation,
        scalar: TypeExpr,
        scope: crate::cpu_atomic_contract::Scope,
        order: Option<crate::cpu_atomic_contract::Order>,
        failure_order: Option<crate::cpu_atomic_contract::Order>,
        row: &mut Row,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use CpuAtomicOperation::*;
        let TypeExpr::Ground(scalar) = scalar else {
            return Err(Diagnostic::new(
                "CPU001",
                "atomic operations require an explicit ground scalar",
                span,
            ));
        };
        if !matches!(scalar, Type::I32 | Type::I64 | Type::Bool)
            || scalar == Type::Bool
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
                )
            || scalar != Type::Bool && operation == FetchNot
        {
            return Err(Diagnostic::new(
                "CPU001",
                "unsupported atomic scalar and operation",
                span,
            ));
        }
        let valid_order = match operation {
            New => order.is_none() && failure_order.is_none(),
            Load => order.is_some_and(|order| order.permits_load()) && failure_order.is_none(),
            Store => order.is_some_and(|order| order.permits_store()) && failure_order.is_none(),
            CompareExchange | CompareExchangeWeak => order
                .zip(failure_order)
                .is_some_and(|(success, failure)| success.permits_failure(failure)),
            _ => order.is_some() && failure_order.is_none(),
        };
        if !valid_order {
            return Err(Diagnostic::new(
                "CPU001",
                "invalid atomic operation memory orders",
                span,
            ));
        }
        let context = self.solver.context();
        let cell = (0..context.len())
            .map(Type::Defined)
            .find(|ty| context.cpu_atomic(*ty) == Some((scope, scalar)))
            .ok_or_else(|| {
                Diagnostic::new(
                    "CPU001",
                    "atomic operation lacks its exact nominal cell descriptor",
                    span,
                )
            })?;
        let scalar = self.solver.concrete(scalar, span)?;
        let cell = self.solver.concrete(cell, span)?;
        let scalar_inputs = match operation {
            Load | FetchNeg | FetchNot => 0,
            CompareExchange | CompareExchangeWeak => 2,
            _ => 1,
        };
        let inputs = [cell, scalar, scalar];
        let inputs = if operation == New {
            &inputs[1..2]
        } else {
            &inputs[..1 + scalar_inputs]
        };
        let flag = self.solver.concrete(Type::Bool, span)?;
        let outputs = [if operation == New { cell } else { scalar }, flag];
        let output_count = if operation == Store {
            0
        } else if matches!(operation, CompareExchange | CompareExchangeWeak) {
            2
        } else {
            1
        };
        self.cpu_apply_row(row, inputs, &outputs[..output_count], span)
    }

    fn cpu_symbolic_leaf(
        &mut self,
        operation: &CpuOperation,
        row: &mut Row,
        dead: bool,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        use crate::infer::SymbolicControlHead as H;
        match operation {
            CpuOperation::Spawn { worker, .. } => {
                let source = self
                    .source
                    .ok_or_else(|| generic_error("missing original CPU template source", span))?;
                let worker = shared_templates::universal_worker(
                    source,
                    &mut self.solver,
                    worker,
                    &self.type_parameters,
                    span,
                )?;
                if !dead && let Some(effects) = &mut self.template_effects {
                    *effects = effects.union(worker.effects);
                }
                let output = self.solver.symbolic_control(
                    H::TaskSpawn {
                        declaration: worker.declaration as u32,
                    },
                    &worker.parameters,
                    span,
                )?;
                self.cpu_apply_row(row, &worker.inputs, &[output], span)?;
            }
            CpuOperation::Join => {
                let input = self.solver.pop(row, span)?;
                let Some((H::Task { declaration }, arguments)) =
                    self.solver.control_parts(input, span)?
                else {
                    return Err(generic_error(
                        "task.join requires the exact Task interface",
                        span,
                    ));
                };
                let output = self.solver.symbolic_control(
                    H::TaskOutcome { declaration },
                    &arguments,
                    span,
                )?;
                *row = self.solver.push(*row, output, span)?;
            }
            CpuOperation::ChannelNew { payload, .. } | CpuOperation::Channel { payload, .. } => {
                let payload =
                    generic_expr(&mut self.solver, *payload, &self.type_parameters, span)?;
                self.solver.require_bounds(
                    payload,
                    CapabilitySet::single(TypeConstraint::Transfer),
                    span,
                )?;
                if matches!(operation, CpuOperation::ChannelNew { .. }) {
                    let capacity = self.solver.concrete(Type::I64, span)?;
                    let sender = self.solver.symbolic_control(H::Sender, &[payload], span)?;
                    let receiver = self
                        .solver
                        .symbolic_control(H::Receiver, &[payload], span)?;
                    self.cpu_apply_row(row, &[capacity], &[sender, receiver], span)?;
                } else if let CpuOperation::Channel { operation, .. } = operation {
                    use CpuChannelOperation::*;
                    let head = if matches!(operation, Send | TrySend | SenderFork | SenderClose) {
                        H::Sender
                    } else {
                        H::Receiver
                    };
                    let endpoint = self.solver.symbolic_control(head, &[payload], span)?;
                    let inputs = [endpoint, payload];
                    let input_count = if matches!(operation, Send | TrySend) {
                        2
                    } else {
                        1
                    };
                    let output = match operation {
                        Send | TrySend => Some(self.solver.symbolic_control(
                            H::ChannelSend,
                            &[payload],
                            span,
                        )?),
                        Receive | TryReceive => Some(self.solver.symbolic_control(
                            H::ChannelReceive,
                            &[payload],
                            span,
                        )?),
                        SenderFork => {
                            Some(self.solver.symbolic_control(H::Sender, &[payload], span)?)
                        }
                        SenderClose | ReceiverClose => None,
                    };
                    self.cpu_apply_row(row, &inputs[..input_count], output.as_slice(), span)?;
                }
            }
            CpuOperation::Cancelled => {
                let output = self.solver.concrete(Type::Bool, span)?;
                *row = self.solver.push(*row, output, span)?;
            }
            CpuOperation::ErrorPropagate => {
                let error = self.solver.symbolic_control(H::TaskError, &[], span)?;
                self.cpu_apply_row(row, &[error], &[], span)?;
                return Ok(false);
            }
            CpuOperation::Cancel { .. }
            | CpuOperation::CancelCurrent
            | CpuOperation::WaitCancelled => {}
            CpuOperation::Atomic {
                operation,
                scalar,
                scope,
                order,
                failure_order,
            } => {
                self.cpu_atomic_row(
                    *operation,
                    *scalar,
                    *scope,
                    *order,
                    *failure_order,
                    row,
                    span,
                )?;
            }
            CpuOperation::Scope { .. } | CpuOperation::Match { .. } => {
                return Err(generic_error(
                    "recursive CPU operation used as a leaf",
                    span,
                ));
            }
        }
        Ok(true)
    }

    fn cpu_concrete_leaf(
        &mut self,
        operation: &CpuOperation,
        row: &mut Row,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let program = self
            .cpu_program
            .ok_or_else(|| generic_error("missing CPU source program", span))?;
        let workers = self
            .cpu_workers
            .ok_or_else(|| generic_error("missing CPU worker source records", span))?;
        let mut expected = Vec::new();
        let count = match operation {
            CpuOperation::Spawn { worker, .. } => {
                let arguments = worker
                    .type_arguments
                    .iter()
                    .map(|argument| match argument {
                        TypeExpr::Ground(ty) => Ok(*ty),
                        _ => Err(generic_error(
                            "CPU worker arguments need source elaboration",
                            span,
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let worker = WorkerReference {
                    callee: worker.callee.clone(),
                    type_arguments: arguments,
                    span: worker.span,
                };
                expected.extend_from_slice(
                    cpu_source_semantics::checked_worker_with_instances(
                        program,
                        self.solver.context(),
                        workers,
                        &worker,
                        span,
                    )?
                    .inputs
                    .as_slice(),
                );
                expected.len()
            }
            CpuOperation::Join => 1,
            CpuOperation::ChannelNew { .. } => {
                expected.push(Type::I64.into());
                1
            }
            CpuOperation::Channel { operation, payload } => {
                let TypeExpr::Ground(payload) = payload else {
                    return Err(generic_error(
                        "CPU channel payload needs source elaboration",
                        span,
                    ));
                };
                use CpuChannelOperation::*;
                let endpoint = if matches!(operation, Send | TrySend | SenderFork | SenderClose) {
                    ControlType::Sender(*payload)
                } else {
                    ControlType::Receiver(*payload)
                };
                expected.push(workers.control_sort(&endpoint, span)?);
                if matches!(operation, Send | TrySend) {
                    expected.push((*payload).into());
                }
                expected.len()
            }
            CpuOperation::ErrorPropagate => {
                expected.push(workers.control_sort(&ControlType::TaskError, span)?);
                1
            }
            CpuOperation::Atomic {
                operation,
                scalar,
                scope,
                order,
                failure_order,
            } => {
                self.cpu_atomic_row(
                    *operation,
                    *scalar,
                    *scope,
                    *order,
                    *failure_order,
                    row,
                    span,
                )?;
                return Ok(true);
            }
            CpuOperation::Cancel { .. }
            | CpuOperation::CancelCurrent
            | CpuOperation::Cancelled
            | CpuOperation::WaitCancelled => 0,
            CpuOperation::Scope { .. } | CpuOperation::Match { .. } => {
                return Err(generic_error(
                    "recursive CPU operation used as a leaf",
                    span,
                ));
            }
        };
        let mut arguments = Vec::with_capacity(count);
        for ordinal in (0..count).rev() {
            let actual = self.solver.pop(row, span)?;
            if let Some(expected) = expected.get(ordinal) {
                let expected = self.solver.known_interface(*expected, span)?;
                self.solver.unify_type(actual, expected, span)?;
            }
            arguments.push(self.solver.resolve_sort(actual, span)?);
        }
        arguments.reverse();
        let continues = cpu_source_semantics::cpu_operation_stack_with_instances(
            program,
            self.solver.context(),
            workers,
            operation,
            &mut arguments,
            span,
        )?;
        for output in arguments {
            let output = self.solver.known_interface(output, span)?;
            *row = self.solver.push(*row, output, span)?;
        }
        Ok(continues)
    }

    fn cpu_match_arguments(
        &mut self,
        kind: CpuMatchKind,
        input: Ty,
        span: Span,
    ) -> Result<Vec<Vec<Ty>>, Diagnostic> {
        if let Some(program) = self.cpu_program {
            let workers = self
                .cpu_workers
                .ok_or_else(|| generic_error("missing CPU worker source records", span))?;
            let input = self.solver.resolve_sort(input, span)?;
            return cpu_source_semantics::cpu_match_rows_with_instances(
                program,
                self.solver.context(),
                workers,
                kind,
                input,
                span,
            )?
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|sort| self.solver.known_interface(sort, span))
                    .collect()
            })
            .collect();
        }
        use crate::infer::SymbolicControlHead as H;
        let (head, arguments) = self
            .solver
            .control_parts(input, span)?
            .ok_or_else(|| generic_error("CPU match requires an exact control outcome", span))?;
        let source = self
            .source
            .ok_or_else(|| generic_error("missing original CPU template source", span))?;
        Ok(match (kind, head) {
            (CpuMatchKind::TaskSpawn, H::TaskSpawn { declaration }) => {
                let worker = shared_templates::universal_worker_arguments(
                    source,
                    &mut self.solver,
                    declaration,
                    &arguments,
                    span,
                )?;
                let admitted =
                    self.solver
                        .symbolic_control(H::Task { declaration }, &arguments, span)?;
                let recovered = worker
                    .inputs
                    .iter()
                    .zip(&worker.modes)
                    .filter(|(_, mode)| matches!(mode, ParameterMode::Copy | ParameterMode::Take))
                    .map(|(input, _)| *input)
                    .collect::<Vec<_>>();
                vec![
                    vec![admitted],
                    recovered.clone(),
                    recovered.clone(),
                    recovered.clone(),
                    recovered.clone(),
                    recovered,
                ]
            }
            (CpuMatchKind::TaskOutcome, H::TaskOutcome { declaration }) => {
                let worker = shared_templates::universal_worker_arguments(
                    source,
                    &mut self.solver,
                    declaration,
                    &arguments,
                    span,
                )?;
                let error = self.solver.symbolic_control(H::TaskError, &[], span)?;
                vec![worker.outputs, vec![], vec![error]]
            }
            (CpuMatchKind::ChannelSend, H::ChannelSend) if arguments.len() == 1 => {
                vec![
                    vec![],
                    arguments.clone(),
                    arguments.clone(),
                    arguments.clone(),
                    arguments,
                ]
            }
            (CpuMatchKind::ChannelReceive, H::ChannelReceive) if arguments.len() == 1 => {
                vec![arguments, vec![], vec![], vec![], vec![]]
            }
            _ => return Err(generic_error("CPU match outcome family mismatch", span)),
        })
    }

    fn check_cpu(
        &mut self,
        node: &Node,
        row: &mut Row,
        dead: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let NodeKind::Cpu(operation) = &node.kind else {
            return Err(generic_error("non-CPU node in CPU checker", node.span));
        };
        if !self.profile.is_cpu() {
            return Err(generic_error(
                "CPU operations require cpu-concurrency-experiment-0",
                node.span,
            ));
        }
        if !*dead && let Some(effects) = &mut self.template_effects {
            *effects = effects.union(crate::effects::cpu_source_direct_effects(operation));
        }
        match operation {
            CpuOperation::Scope { name, body } => {
                validate_name(name, node.span)?;
                if reserved_in_profile(name, self.profile) || bindings.contains_key(name)
                    || self.signatures.contains_key(name) || self.generics.contains_key(name)
                    || self.cpu_scopes.contains(name)
                    || self.source.is_some_and(|source| {
                        source.type_origins.iter().any(|origin| origin.name == *name)
                            || source.constructors.declarations.iter().any(|declaration| declaration.name == *name)
                            || self.template_declaration.and_then(|index| source.declarations.get(index as usize)).is_some_and(|declaration| {
                                matches!(declaration, Declaration::GenericWord(word) if word.binders.iter().any(|binder| binder.name == *name))
                            })
                    })
                { return Err(generic_error("task scope binder is not fresh", node.span)); }
                let limit = self.solver.concrete(Type::I64, node.span)?;
                self.cpu_apply_row(row, &[limit], &[], node.span)?;
                let (prefix_tail, prefix) = self.solver.split(*row, node.span)?;
                self.cpu_scopes.push(name.clone());
                let result = self.block(body, Flow::new(*row, *dead), bindings.clone(), depth + 1);
                self.cpu_scopes.pop();
                let result = result?;
                if result.can_continue {
                    let (tail, outputs) = self.solver.split(result.row(), node.span)?;
                    if outputs.len() < prefix.len() {
                        return Err(generic_error(
                            "task.scope consumes its untouched incoming stack prefix",
                            node.span,
                        ));
                    }
                    self.solver.unify_row(prefix_tail, tail, node.span)?;
                    for (before, after) in prefix.iter().zip(&outputs) {
                        self.solver.unify_type(*before, *after, node.span)?;
                    }
                }
                *row = result.row();
                *dead = result.is_dead();
                *can_continue &= result.can_continue;
            }
            CpuOperation::Match { kind, arms } => {
                let input = self.solver.pop(row, node.span)?;
                let arguments = self.cpu_match_arguments(*kind, input, node.span)?;
                if arguments.len() != arms.len() {
                    return Err(generic_error(
                        "CPU match requires every ordered alternative",
                        node.span,
                    ));
                }
                let prefix = *row;
                let mut joined: Option<Flow> = None;
                for (body, arguments) in arms.iter().zip(arguments) {
                    let mut arm_row = prefix;
                    for argument in arguments {
                        arm_row = self.solver.push(arm_row, argument, node.span)?;
                    }
                    let result =
                        self.block(body, Flow::new(arm_row, *dead), bindings.clone(), depth + 1)?;
                    if let Some(previous) = joined {
                        joined = Some(if !previous.can_continue {
                            result
                        } else if !result.can_continue {
                            previous
                        } else if previous.is_dead() && result.is_dead() {
                            Flow {
                                row: self.solver.join_dead(
                                    previous.row(),
                                    result.row(),
                                    node.span,
                                )?,
                                dead: true,
                                can_continue: true,
                            }
                        } else if !previous.is_dead() && !result.is_dead() {
                            self.solver
                                .unify_row(previous.row(), result.row(), node.span)?;
                            previous
                        } else if previous.is_dead() {
                            result
                        } else {
                            previous
                        });
                    } else {
                        joined = Some(result);
                    }
                }
                if let Some(result) = joined {
                    *row = result.row();
                    *dead = result.is_dead();
                    *can_continue &= result.can_continue;
                }
            }
            _ => {
                if let CpuOperation::Spawn { scope, .. }
                | CpuOperation::ChannelNew { scope, .. }
                | CpuOperation::Cancel { scope } = operation
                    && !self.cpu_scopes.contains(scope)
                {
                    return Err(generic_error(
                        "CPU operation references no active lexical scope",
                        node.span,
                    ));
                }
                let continues = if self.cpu_program.is_some() {
                    self.cpu_concrete_leaf(operation, row, node.span)?
                } else {
                    self.cpu_symbolic_leaf(operation, row, *dead, node.span)?
                };
                if !continues {
                    *row = self.solver.fresh_dead_row(node.span)?;
                    *dead = true;
                    *can_continue = false;
                }
            }
        }
        Ok(())
    }

    fn check_if(
        &mut self,
        node: &Node,
        target: &mut Row,
        unreachable: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let mut stack = *target;
        let mut dead = *unreachable;
        let result = (|| -> Result<(), Diagnostic> {
            match &node.kind {
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    let t = self.solver.pop(&mut stack, node.span)?;
                    self.solver.unify_type(
                        t,
                        self.solver.concrete(Type::Bool, node.span)?,
                        node.span,
                    )?;
                    let yes = self.block(
                        then_body,
                        Flow::new(stack, dead),
                        bindings.clone(),
                        depth + 1,
                    )?;
                    let no = self.block(
                        else_body,
                        Flow::new(stack, dead),
                        bindings.clone(),
                        depth + 1,
                    )?;
                    *can_continue &= yes.can_continue || no.can_continue;
                    if yes.can_continue && !no.can_continue {
                        stack = yes.row();
                        dead = yes.is_dead();
                    } else if no.can_continue && !yes.can_continue {
                        stack = no.row();
                        dead = no.is_dead();
                    } else if yes.is_dead() && no.is_dead() {
                        stack = self.solver.join_dead(yes.row(), no.row(), node.span)?;
                        dead = true;
                    } else if !yes.is_dead() && !no.is_dead() {
                        self.solver
                            .unify_row(yes.row(), no.row(), node.span)
                            .map_err(|e| {
                                if e.code == "I900" {
                                    e
                                } else {
                                    Diagnostic::new(
                                        "E0207",
                                        format!(
                                            "branch stacks differ: {} versus {}",
                                            self.solver.view(yes.row()),
                                            self.solver.view(no.row())
                                        ),
                                        node.span,
                                    )
                                }
                            })?;
                        stack = yes.row();
                        dead = yes.is_dead();
                    } else {
                        let live = if yes.is_dead() { no } else { yes };
                        stack = live.row();
                        dead = false;
                    }
                }

                _ => unreachable!("control helper called with a different node kind"),
            }
            self.solver.check_stack(stack, node.span)?;
            Ok(())
        })();
        *target = stack;
        *unreachable = dead;
        result
    }
    // Isolate recursive control frames from the larger nonrecursive
    // primitive dispatcher, including in unoptimized compiler builds.
    fn check_while(
        &mut self,
        node: &Node,
        target: &mut Row,
        unreachable: &mut bool,
        can_continue: &mut bool,
        bindings: &BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<(), Diagnostic> {
        let mut stack = *target;
        let mut dead = *unreachable;
        let result = (|| -> Result<(), Diagnostic> {
            match &node.kind {
                NodeKind::While { condition, body } => {
                    let test = self.block(
                        condition,
                        Flow::new(stack, dead),
                        bindings.clone(),
                        depth + 1,
                    )?;
                    let mut test_row = test.row();
                    // Even in an unreachable condition, a concrete pushed
                    // operand must be bool. Only a missing operand is polymorphic.
                    let t = self.solver.pop(&mut test_row, node.span)?;
                    self.solver.unify_type(
                        t,
                        self.solver.concrete(Type::Bool, node.span)?,
                        node.span,
                    )?;
                    if !test.can_continue {
                        let unreachable = self.solver.fresh_dead_row(node.span)?;
                        self.block(
                            body,
                            Flow::new(unreachable, true),
                            bindings.clone(),
                            depth + 1,
                        )?;
                        stack = test_row;
                        dead = true;
                        *can_continue = false;
                    } else {
                        self.solver.unify_row(test_row,stack,node.span).map_err(|e|if e.code=="I900"{e}else{Diagnostic::new("E0208","while condition must preserve its input stack and append bool",node.span)})?;
                        let after =
                            self.block(body, Flow::new(stack, dead), bindings.clone(), depth + 1)?;
                        if after.can_continue {
                            if !dead && let Some(effects) = self.template_effects.as_mut() {
                                effects.insert(crate::effects::Effect::NonterminationPossible);
                            }
                            self.solver
                                .unify_row(after.row(), stack, node.span)
                                .map_err(|e| {
                                    if e.code == "I900" {
                                        e
                                    } else {
                                        Diagnostic::new(
                                            "E0208",
                                            "while body changes stack",
                                            node.span,
                                        )
                                    }
                                })?;
                        }
                    }
                }
                _ => unreachable!("control helper called with a different node kind"),
            }
            self.solver.check_stack(stack, node.span)?;
            Ok(())
        })();
        *target = stack;
        *unreachable = dead;
        result
    }
    // Keep primitive temporaries off the stack while a control node recursively
    // checks its body, even when the compiler itself is built without optimization.
    #[inline(never)]
    fn check_noncontrol(
        &mut self,
        node: &Node,
        target: &mut Row,
        unreachable: &mut bool,
        continues: &mut bool,
        bindings: &mut BTreeMap<String, Ty>,
    ) -> Result<(), Diagnostic> {
        let mut stack = *target;
        let mut dead = *unreachable;
        let mut can_continue = *continues;
        let result = (|| -> Result<(), Diagnostic> {
            match &node.kind {
                NodeKind::Cpu(_) => {
                    return Err(generic_error(
                        "CPU recursion must use the CPU checker",
                        node.span,
                    ));
                }
                NodeKind::SharedOperation { .. } => {
                    self.check_shared_operation(node, &mut stack)?
                }
                NodeKind::SharedMatch { .. } => {
                    unreachable!("shared control uses bounded recursive helper")
                }
                NodeKind::FieldBorrow {
                    record_type,
                    field,
                    mode,
                } => {
                    if !(self.profile.is_returned_loans() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "RL002",
                            "field.borrow requires returned-loans-experiment-0",
                            node.span,
                        ));
                    }
                    let context = self.solver.context();
                    let crate::type_context::TypeDefinition::Record { fields, .. } =
                        crate::check::data_definition_of(context, *record_type)
                            .map_err(|e| type_context_error(e, node.span))?
                    else {
                        return Err(Diagnostic::new(
                            "RL007",
                            "field.borrow requires a nominal record",
                            node.span,
                        ));
                    };
                    let ty = context
                        .ground_type(
                            fields
                                .get(*field)
                                .ok_or_else(|| {
                                    Diagnostic::new(
                                        "RL007",
                                        "invalid field.borrow ordinal",
                                        node.span,
                                    )
                                })?
                                .ty,
                        )
                        .map_err(|e| type_context_error(e, node.span))?;
                    let cpu_union = self.profile.is_cpu()
                        && matches!(
                            context.definition_of(ty),
                            Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                        );
                    if !(cpu_union || supported_loan_type(context, ty)?)
                        || !matches!(mode, ParameterMode::In | ParameterMode::InOut)
                    {
                        return Err(Diagnostic::new(
                            "RL007",
                            "unsupported field.borrow type or permission",
                            node.span,
                        ));
                    }
                    let receiver = self.solver.pop(&mut stack, node.span)?;
                    let expected = self.solver.concrete(*record_type, node.span)?;
                    self.solver.unify_type(receiver, expected, node.span)?;
                    let result = self.solver.concrete(ty, node.span)?;
                    stack = self.solver.push(stack, result, node.span)?;
                }
                NodeKind::FieldBorrowExpr {
                    record_type,
                    field,
                    mode,
                } => {
                    if !(self.profile.is_returned_loans() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "RL007",
                            "unsupported symbolic field.borrow profile",
                            node.span,
                        ));
                    }
                    let record = generic_expr(
                        &mut self.solver,
                        *record_type,
                        &self.type_parameters,
                        node.span,
                    )?;
                    let result = *self
                        .solver
                        .application_fields(record, node.span)?
                        .get(*field)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "RL007",
                                "invalid symbolic field.borrow ordinal",
                                node.span,
                            )
                        })?;
                    self.solver.require_loan_type(result, *mode, node.span)?;
                    let receiver = self.solver.pop(&mut stack, node.span)?;
                    self.solver.unify_type(receiver, record, node.span)?;
                    stack = self.solver.push(stack, result, node.span)?;
                }
                NodeKind::VariantMatch { .. } => {
                    unreachable!("variant control handled separately")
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
                    if !(self.profile.is_active_variants() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "DT001",
                            "variants require the active-variant experimental source contract",
                            node.span,
                        ));
                    }
                    let payload = nominal_variant_payload_type(
                        self.solver.context(),
                        *union_type,
                        *variant,
                        node.span,
                    )?;
                    let constructing = matches!(node.kind, NodeKind::VariantNew { .. });
                    let input = self.solver.pop(&mut stack, node.span)?;
                    let required = self
                        .solver
                        .concrete(if constructing { payload } else { *union_type }, node.span)?;
                    self.solver.unify_type(input, required, node.span)?;
                    let output = if constructing {
                        *union_type
                    } else if matches!(node.kind, NodeKind::VariantTest { .. }) {
                        Type::Bool
                    } else {
                        payload
                    };
                    stack = self.solver.push(
                        stack,
                        self.solver.concrete(output, node.span)?,
                        node.span,
                    )?;
                }
                NodeKind::GenericCall {
                    callee,
                    type_arguments,
                } => self.generic_call(callee, type_arguments, &mut stack, node.span, dead)?,
                NodeKind::Trap => {
                    if !self.profile.is_experimental() {
                        return Err(Diagnostic::new(
                            "I903",
                            "trap requires the experimental language profile",
                            node.span,
                        ));
                    }
                    if !dead && let Some(effects) = self.template_effects.as_mut() {
                        effects.insert(crate::effects::Effect::Trap);
                    }
                    stack = self.solver.fresh_dead_row(node.span)?;
                    dead = true;
                    can_continue = false;
                }
                NodeKind::FieldAction {
                    record_type,
                    field,
                    action,
                } => {
                    self.check_field_action(
                        TypeExpr::Ground(*record_type),
                        *field,
                        *action,
                        &mut stack,
                        node.span,
                    )?;
                }
                NodeKind::FieldActionExpr {
                    record_type,
                    field,
                    action,
                } => {
                    self.check_field_action(*record_type, *field, *action, &mut stack, node.span)?;
                }
                NodeKind::VariantNewExpr {
                    union_type,
                    variant,
                } => {
                    let expected = generic_expr(
                        &mut self.solver,
                        *union_type,
                        &self.type_parameters,
                        node.span,
                    )?;
                    let fields = self.solver.application_variants(expected, node.span)?;
                    let payload = *fields.get(*variant).ok_or_else(|| {
                        Diagnostic::new("DT001", "unknown nominal variant", node.span)
                    })?;
                    let input = self.solver.pop(&mut stack, node.span)?;
                    self.solver.unify_type(input, payload, node.span)?;
                    stack = self.solver.push(stack, expected, node.span)?;
                }
                NodeKind::VariantMatchExpr { .. } => {
                    unreachable!("variant control uses recursive helper")
                }
                NodeKind::RecordNewExpr(expression) => {
                    self.source_record_new(*expression, &mut stack, node.span)?;
                }
                NodeKind::RecordGetExpr { record_type, field } => {
                    self.source_record_get(*record_type, *field, &mut stack, node.span)?;
                }
                NodeKind::RecordNew(record_type) => {
                    if !(self.profile.is_data() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "DT001",
                            "record instructions require data profile",
                            node.span,
                        ));
                    }
                    let field_count =
                        match crate::check::data_definition_of(self.solver.context(), *record_type)
                            .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
                        {
                            crate::type_context::TypeDefinition::Record { fields, .. } => {
                                fields.len()
                            }
                            _ => {
                                return Err(Diagnostic::new(
                                    "DT001",
                                    "record construction requires a record descriptor",
                                    node.span,
                                ));
                            }
                        };
                    for _ in 0..field_count {
                        self.solver.charge(node.span)?;
                    }
                    let field_types =
                        match crate::check::data_definition_of(self.solver.context(), *record_type)
                            .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
                        {
                            crate::type_context::TypeDefinition::Record { fields, .. } => fields
                                .iter()
                                .map(|field| {
                                    self.solver.context().ground_type(field.ty).map_err(|e| {
                                        Diagnostic::new("DT001", e.to_string(), node.span)
                                    })
                                })
                                .collect::<Result<Vec<_>, _>>()?,
                            _ => unreachable!("validated descriptor did not change"),
                        };
                    if !crate::check::data_capabilities_of(self.solver.context(), *record_type)
                        .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
                        .copy
                        && !source_executable_owner(
                            self.solver.context(),
                            *record_type,
                            self.profile.is_shared() || self.profile.is_cpu(),
                            node.span,
                        )?
                    {
                        return Err(Diagnostic::new(
                            "DT002",
                            "owned records are not admitted",
                            node.span,
                        ));
                    }
                    for &expected in field_types.iter().rev() {
                        let actual = self.solver.pop(&mut stack, node.span)?;
                        self.solver.unify_type(
                            actual,
                            self.solver.concrete(expected, node.span)?,
                            node.span,
                        )?;
                    }
                    stack = self.solver.push(
                        stack,
                        self.solver.concrete(*record_type, node.span)?,
                        node.span,
                    )?;
                }
                NodeKind::RecordGet { record_type, field } => {
                    if !(self.profile.is_data() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "DT001",
                            "record instructions require data profile",
                            node.span,
                        ));
                    }
                    let field_type =
                        match crate::check::data_definition_of(self.solver.context(), *record_type)
                            .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
                        {
                            crate::type_context::TypeDefinition::Record { fields, .. } => {
                                fields
                                    .get(*field)
                                    .ok_or_else(|| {
                                        Diagnostic::new("DT001", "invalid field index", node.span)
                                    })?
                                    .ty
                            }
                            _ => {
                                return Err(Diagnostic::new(
                                    "DT001",
                                    "field extraction requires record descriptor",
                                    node.span,
                                ));
                            }
                        };
                    let actual = self.solver.pop(&mut stack, node.span)?;
                    self.solver.unify_type(
                        actual,
                        self.solver.concrete(*record_type, node.span)?,
                        node.span,
                    )?;
                    let ty = self
                        .solver
                        .context()
                        .ground_type(field_type)
                        .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?;
                    if !crate::check::data_capabilities_of(self.solver.context(), ty)
                        .map_err(|e| Diagnostic::new("DT001", e.to_string(), node.span))?
                        .copy
                    {
                        return Err(Diagnostic::new(
                            "DT002",
                            "field.get cannot extract an owner; use field.with",
                            node.span,
                        ));
                    }
                    stack =
                        self.solver
                            .push(stack, self.solver.concrete(ty, node.span)?, node.span)?;
                }
                NodeKind::OctetLiteral { ty, data } => {
                    self.literal_bytes = self
                        .literal_bytes
                        .checked_add(data.bytes().len())
                        .filter(|bytes| *bytes <= self.limits.max_source_bytes.min(1_048_576))
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "I900",
                                "decoded literal pool byte budget exceeded",
                                node.span,
                            )
                        })?;
                    for _ in 0..data.bytes().len() {
                        self.solver.charge(node.span)?;
                    }
                    if !(self.profile.is_text_bytes() || self.profile.is_cpu())
                        || !source_octet_matches(
                            self.solver.context(),
                            *ty,
                            data.is_text(),
                            self.profile.is_shared() || self.profile.is_cpu(),
                        )
                    {
                        return Err(Diagnostic::new(
                            "TX001",
                            "invalid octet literal descriptor/profile",
                            node.span,
                        ));
                    }
                    stack = self.solver.push(
                        stack,
                        self.solver.concrete(*ty, node.span)?,
                        node.span,
                    )?;
                }
                NodeKind::OctetOperation(op) => {
                    if !(self.profile.is_text_bytes() || self.profile.is_cpu()) {
                        return Err(Diagnostic::new(
                            "TX001",
                            "text operations require the data experiment",
                            node.span,
                        ));
                    }
                    for _ in 0..op.indices() {
                        let index = self.solver.pop(&mut stack, node.span)?;
                        self.solver.unify_type(
                            index,
                            self.solver.concrete(Type::I64, node.span)?,
                            node.span,
                        )?;
                    }
                    let input = self.solver.pop(&mut stack, node.span)?;
                    let ty = source_octet_type(
                        self.solver.context(),
                        op.text_input(),
                        self.profile.is_shared() || self.profile.is_cpu(),
                    )?;
                    self.solver.unify_type(
                        input,
                        self.solver.concrete(ty, node.span)?,
                        node.span,
                    )?;
                    if let Some(output) = source_octet_output(
                        self.solver.context(),
                        *op,
                        self.profile.is_shared() || self.profile.is_cpu(),
                    )? {
                        stack = self.solver.push(
                            stack,
                            self.solver.concrete(output, node.span)?,
                            node.span,
                        )?;
                    }
                    if self.template_effects.is_some() && !dead {
                        self.template_effects =
                            Some(self.template_effects.unwrap().union(op.effects()));
                    }
                }
                NodeKind::Push(v) => {
                    stack = self.solver.push(
                        stack,
                        self.solver.concrete(v.ty(), node.span)?,
                        node.span,
                    )?
                }
                NodeKind::Let(name) => {
                    validate_name(name, node.span)?;
                    if reserved_in_profile(name, self.profile)
                        || self.signatures.contains_key(name)
                        || self.generics.contains_key(name)
                        || bindings.contains_key(name)
                        || self.cpu_scopes.contains(name)
                    {
                        return Err(Diagnostic::new(
                            "E0202",
                            format!("duplicate or reserved binding {name}"),
                            node.span,
                        ));
                    }
                    if bindings.len() >= self.limits.max_locals {
                        return Err(Diagnostic::new(
                            "E0200",
                            "local binding limit exceeded",
                            node.span,
                        ));
                    }
                    bindings.insert(name.clone(), self.solver.pop(&mut stack, node.span)?);
                }
                NodeKind::Word(name) => {
                    if self.foreign.contains(name) {
                        return Err(Diagnostic::new(
                            "F002",
                            "foreign calls require explicit unsafe.call",
                            node.span,
                        ));
                    }
                    if let Some(t) = bindings.get(name) {
                        if dead
                            && self.template_effects.is_some()
                            && !(self.profile.is_data() || self.profile.is_cpu())
                        {
                            self.solver.require_copy(*t,&format!("generic templates do not validate unreachable affine binding {name}"),node.span)?;
                        }
                        stack = self.solver.push(stack, *t, node.span)?;
                    } else if self.signatures.contains_key(name) {
                        self.call(name, &mut stack, node.span, dead)?;
                    } else {
                        if self.generics.contains_key(name) {
                            return Err(generic_error(
                                format!(
                                    "template {name} requires explicit generic.call and type arguments"
                                ),
                                node.span,
                            ));
                        }
                        if self.template_effects.is_some()
                            && !(self.profile.is_data() || self.profile.is_cpu())
                            && name.starts_with("buffer.")
                            && is_builtin(name)
                        {
                            return Err(Diagnostic::new(
                                "G004",
                                "generic templates do not yet validate affine resource operations",
                                node.span,
                            ));
                        }
                        let types = if self.template_effects.is_some() && !dead && is_builtin(name)
                        {
                            let mut before = stack;
                            let ty = self.solver.pop(&mut before, node.span)?;
                            // A control sort has no data possibilities; the primitive
                            // check below still decides whether it may consume it.
                            if self.solver.is_control_sort(ty, node.span)? {
                                Vec::new()
                            } else {
                                self.solver.possible_types(ty, node.span)?
                            }
                        } else {
                            Vec::new()
                        };
                        primitive(name, &mut stack, &mut self.solver, node.span)?;
                        for ty in types {
                            let effect =
                                crate::effects::primitive_effect(name, ty).ok_or_else(|| {
                                    generic_error(
                                        "primitive lacks a reviewed generic effect classification",
                                        node.span,
                                    )
                                })?;
                            self.template_effects =
                                Some(self.template_effects.unwrap().union(effect));
                        }
                    }
                }
                NodeKind::ForeignCall(name) => {
                    if !self.foreign.contains(name) {
                        return Err(Diagnostic::new(
                            "F002",
                            "unsafe.call requires a declared extern C function",
                            node.span,
                        ));
                    }
                    self.call(name, &mut stack, node.span, dead)?;
                    if !dead && self.template_effects.is_some() {
                        self.template_effects = Some(crate::effects::EffectSet::all());
                    }
                }
                NodeKind::If { .. }
                | NodeKind::While { .. }
                | NodeKind::FieldWith { .. }
                | NodeKind::FieldWithExpr { .. }
                | NodeKind::OctetWith { .. } => {
                    unreachable!("control nodes use their bounded recursive helpers")
                }
            }
            self.solver.check_stack(stack, node.span)?;
            Ok(())
        })();
        *target = stack;
        *unreachable = dead;
        *continues = can_continue;
        result
    }
    fn block(
        &mut self,
        nodes: &Block,
        input: Flow,
        mut bindings: BTreeMap<String, Ty>,
        depth: usize,
    ) -> Result<Flow, Diagnostic> {
        let mut stack = input.row();
        let mut dead = input.is_dead();
        let mut can_continue = true;
        if depth >= self.limits.max_depth.min(256) {
            return Err(Diagnostic::new(
                "E0200",
                "checker nesting limit exceeded",
                nodes.first().map_or(Span::default(), |n| n.span),
            ));
        }
        for node in nodes {
            if self.steps >= self.limits.max_steps {
                return Err(Diagnostic::new(
                    "E0200",
                    "checker step limit exceeded",
                    node.span,
                ));
            }
            self.steps += 1;
            let before = self.solver.view(stack);
            let before_row = stack;
            let row_capture = if self.cpu_function.is_some() {
                Some(self.solver.begin_node_row_capture(node.span)?)
            } else {
                None
            };
            let result = if matches!(&node.kind, NodeKind::Cpu(_)) {
                self.check_cpu(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(&node.kind, NodeKind::SharedMatch { .. }) {
                self.check_shared_match(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(&node.kind, NodeKind::If { .. }) {
                self.check_if(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(
                &node.kind,
                NodeKind::VariantMatch { .. } | NodeKind::VariantMatchExpr { .. }
            ) {
                self.check_variant_match(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(&node.kind, NodeKind::While { .. }) {
                self.check_while(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(&node.kind, NodeKind::OctetWith { .. }) {
                self.check_octet_projection(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else if matches!(
                &node.kind,
                NodeKind::FieldWith { .. } | NodeKind::FieldWithExpr { .. }
            ) {
                self.check_projection(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &bindings,
                    depth,
                )
            } else {
                self.check_noncontrol(
                    node,
                    &mut stack,
                    &mut dead,
                    &mut can_continue,
                    &mut bindings,
                )
            };
            let before_row = if let Some(capture) = row_capture {
                self.solver
                    .finish_node_row_capture(capture, before_row, node.span)?
            } else {
                before_row
            };
            if result.is_ok()
                && let Some(function) = self.cpu_function
            {
                if self.cpu_node_types.len() >= self.limits.max_tokens.min(self.limits.max_steps) {
                    return Err(Diagnostic::new(
                        "CPU900",
                        "CPU source type site limit exceeded",
                        node.span,
                    ));
                }
                if self
                    .cpu_node_types
                    .insert(
                        (function, node as *const Node as usize),
                        CpuRawNodeTypes {
                            before: before_row,
                            after: stack,
                            continues: can_continue,
                        },
                    )
                    .is_some()
                {
                    return Err(Diagnostic::new(
                        "CPU001",
                        "CPU source node was checked twice",
                        node.span,
                    ));
                }
            }
            if let Err(mut error) = result {
                if !error.message.contains("\nbefore:") {
                    let op = match &node.kind {
                        NodeKind::Cpu(_) => "CPU operation",
                        NodeKind::SharedOperation { .. } => "shared operation",
                        NodeKind::SharedMatch { .. } => "shared match",
                        NodeKind::Word(n) | NodeKind::Let(n) | NodeKind::ForeignCall(n) => {
                            n.as_str()
                        }
                        NodeKind::If { .. } => "if",
                        NodeKind::VariantMatch { .. } | NodeKind::VariantMatchExpr { .. } => {
                            "enum.match"
                        }
                        NodeKind::While { .. } => "while",
                        NodeKind::FieldWith { .. } | NodeKind::FieldWithExpr { .. } => "field.with",
                        NodeKind::FieldBorrow { .. } | NodeKind::FieldBorrowExpr { .. } => {
                            "field.borrow"
                        }
                        NodeKind::OctetLiteral { .. } => "octet literal",
                        NodeKind::OctetOperation(_) => "octet operation",
                        NodeKind::OctetWith { .. } => "octet slice.with",
                        NodeKind::Push(_) => "literal",
                        NodeKind::Trap => "trap",
                        NodeKind::GenericCall { .. } => "generic.call",
                        NodeKind::RecordNew(_) | NodeKind::RecordNewExpr(_) => "record.new",
                        NodeKind::VariantNew { .. } | NodeKind::VariantNewExpr { .. } => "enum.new",
                        NodeKind::VariantTest { .. } | NodeKind::VariantPayload { .. } => {
                            "enum.match"
                        }
                        NodeKind::RecordGet { .. } | NodeKind::RecordGetExpr { .. } => "field.get",
                        NodeKind::FieldAction { action, .. }
                        | NodeKind::FieldActionExpr { action, .. } => match action {
                            crate::ast::FieldAction::Take => "field.take",
                            crate::ast::FieldAction::Init => "field.init",
                            crate::ast::FieldAction::Replace => "field.replace",
                        },
                    };
                    error.message.push_str(&format!(
                        "\noperation: {op}\nbefore: {before}\nafter: {}",
                        self.solver.view(stack)
                    ));
                }
                return Err(error);
            }
        }
        if let Some(function) = self.cpu_function {
            if self
                .cpu_node_types
                .len()
                .saturating_add(self.cpu_block_types.len())
                >= self.limits.max_tokens.min(self.limits.max_steps)
            {
                return Err(Diagnostic::new(
                    "CPU900",
                    "CPU source type site limit exceeded",
                    nodes.first().map_or(Span::default(), |n| n.span),
                ));
            }
            if self
                .cpu_block_types
                .insert(
                    (function, nodes as *const Block as usize),
                    CpuRawNodeTypes {
                        before: input.row(),
                        after: stack,
                        continues: can_continue,
                    },
                )
                .is_some()
            {
                return Err(Diagnostic::new(
                    "CPU001",
                    "CPU source block was checked twice",
                    nodes.first().map_or(Span::default(), |n| n.span),
                ));
            }
        }
        Ok(Flow {
            row: stack,
            dead,
            can_continue,
        })
    }
}
// A resource abstraction, not a type substitution or executable certificate.
// Rigid checking above proves all scalar/nominal obligations. Every current
// binder bound implies Copy, so its values contribute exactly zero resources.
// Fixed Buffer leaves and ordered nominal field topology remain observable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OwnershipAtom {
    // Immutable source value identity; used only after rigid typing proves a
    // real boolean branch. Copying/referencing preserves it; computations mint it.
    scalar: Option<u64>,
    ty: Type,
    place: Option<crate::ownership::Place>,
    named: bool,
}
struct OwnershipVariantMatch<'a> {
    ty: Type,
    arms: &'a [(usize, Block)],
    span: Span,
}
type VariantMatchTypes<'a> = (Ty, Vec<Ty>, &'a [(usize, Block)]);
struct OwnershipProjection<'a> {
    ty: Type,
    field: usize,
    mode: ParameterMode,
    body: &'a Block,
    span: Span,
}
struct OctetOwnershipProjection<'a> {
    text: bool,
    body: &'a Block,
    span: Span,
}
struct OwnershipContract {
    input_count: usize,
    outputs: Vec<Type>,
    modes: Vec<ParameterMode>,
}
struct TemplateOwnershipContext {
    context: crate::type_context::TypeContext,
    constructors: Vec<Type>,
    ground_types: BTreeMap<Type, Type>,
    contracts: BTreeMap<String, OwnershipContract>,
}
struct TemplateOwnership<'a> {
    source: &'a SourceProgram,
    context: crate::type_context::TypeContext,
    constructors: Vec<Type>,
    ground_types: &'a BTreeMap<Type, Type>,
    contracts: &'a BTreeMap<String, OwnershipContract>,
    cursor: crate::ownership::ResourceCursor,
    budget: crate::ownership::CursorBudget,
    limits: crate::ownership::VerificationLimits,
    next_place: u32,
    next_scalar: u64,
    next_event: u64,
    next_loan: u32,
    next_region: u32,
    region: crate::ownership::Region,
    steps: usize,
    source_limits: &'a Limits,
}
fn executable_ownership_kind(
    context: &crate::type_context::TypeContext,
    ty: Type,
    span: Span,
) -> Result<bool, Diagnostic> {
    let capabilities =
        crate::check::data_capabilities_of(context, ty).map_err(|e| type_context_error(e, span))?;
    if capabilities.copy {
        return Ok(false);
    }
    if context
        .executable_owner(ty)
        .map_err(|e| type_context_error(e, span))?
    {
        return Ok(true);
    }
    // False executable_owner is not a Copy proof. Unsupported families and
    // over-expanded record graphs must fail rather than disappear as scalars.
    context
        .ownership_shape(ty, Default::default())
        .map_err(|e| type_context_error(e, span))?;
    Ok(true)
}
fn erased_ownership_type(
    source: &SourceProgram,
    constructors: &[Type],
    ground_types: &BTreeMap<Type, Type>,
    expression: impl Into<InterfaceExpr>,
    span: Span,
) -> Result<Type, Diagnostic> {
    let expression = expression
        .into()
        .data()
        .ok_or_else(|| generic_error("control sorts cannot enter data ownership erasure", span))?;
    match expression {
        TypeExpr::Parameter(_) => Ok(Type::I64), // zero-resource marker, not type proof
        TypeExpr::Ground(ty) => Ok(ground_types.get(&ty).copied().unwrap_or(ty)),
        TypeExpr::Application(at) => {
            let application = source.constructors.applications.get(at).ok_or_else(|| {
                generic_error("ownership expression refers to a missing application", span)
            })?;
            constructors
                .get(application.nominal()?)
                .copied()
                .ok_or_else(|| {
                    generic_error("ownership expression refers to a missing constructor", span)
                })
        }
    }
}
impl<'a> TemplateOwnership<'a> {
    fn ty(&self, expression: impl Into<InterfaceExpr>) -> Result<Type, Diagnostic> {
        erased_ownership_type(
            self.source,
            &self.constructors,
            self.ground_types,
            expression,
            Span::default(),
        )
    }
    fn ground(&self, ty: Type) -> Type {
        self.ground_types.get(&ty).copied().unwrap_or(ty)
    }
    fn fresh(&mut self) -> Result<crate::ownership::Place, Diagnostic> {
        let place = crate::ownership::Place(self.next_place);
        self.next_place = self
            .next_place
            .checked_add(1)
            .ok_or_else(|| generic_error("ownership place overflow", Span::default()))?;
        Ok(place)
    }
    fn scalar(&mut self) -> Result<u64, Diagnostic> {
        let scalar = self.next_scalar;
        self.next_scalar = scalar.checked_add(1).ok_or_else(|| {
            generic_error("scalar provenance namespace exhausted", Span::default())
        })?;
        self.budget
            .charge_metadata(1, 0, 0)
            .map_err(|e| Diagnostic::new(e.code, e.message, Span::default()))?;
        Ok(scalar)
    }
    fn owner(&self, ty: Type, span: Span) -> Result<bool, Diagnostic> {
        executable_ownership_kind(&self.context, ty, span)
    }
    fn op(&mut self, op: crate::ownership::Op, span: Span) -> Result<(), Diagnostic> {
        let event = crate::ownership::SourceEvent {
            node: self.next_event,
            event: 0,
        };
        self.next_event += 1;
        self.cursor
            .apply_source(&op, event, &self.limits, &mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, span))
    }
    fn pop(
        &self,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<OwnershipAtom, Diagnostic> {
        stack
            .pop()
            .or_else(|| {
                dead.then_some(OwnershipAtom {
                    scalar: None,
                    ty: Type::I64,
                    place: None,
                    named: false,
                })
            })
            .ok_or_else(|| generic_error("ownership abstraction stack underflow", span))
    }
    fn move_value(
        &mut self,
        mut value: OwnershipAtom,
        span: Span,
    ) -> Result<OwnershipAtom, Diagnostic> {
        if let Some(from) = value.place {
            let to = self.fresh()?;
            self.op(crate::ownership::Op::Move { from, to }, span)?;
            value.place = Some(to);
        }
        value.named = false;
        Ok(value)
    }
    fn access(
        &mut self,
        value: OwnershipAtom,
        kind: crate::ownership::AccessKind,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some(place) = value.place {
            self.op(crate::ownership::Op::Access { place, kind }, span)?;
        }
        Ok(())
    }
    #[inline(never)]
    fn drop_if_live(
        &mut self,
        place: crate::ownership::Place,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.op(crate::ownership::Op::DropIfLive { place }, span)
    }
    fn drop_temporary(&mut self, value: OwnershipAtom, span: Span) -> Result<(), Diagnostic> {
        if !value.named
            && let Some(place) = value.place
            && !self.cursor.is_borrowed(place)
        {
            self.op(crate::ownership::Op::DropIfLive { place }, span)?;
        }
        Ok(())
    }
    fn call(
        &mut self,
        name: &str,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        self.budget
            .charge_metadata(
                1 + (usize::BITS - self.contracts.len().max(1).leading_zeros()) as usize,
                0,
                name.len(),
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        let contract = self
            .contracts
            .get(name)
            .ok_or_else(|| generic_error("ownership abstraction callee is absent", span))?;
        let input_count = contract.input_count;
        self.budget
            .charge_metadata(
                contract.outputs.len() + contract.modes.len(),
                contract.outputs.len() + contract.modes.len(),
                contract.outputs.len() * std::mem::size_of::<Type>()
                    + contract.modes.len() * std::mem::size_of::<ParameterMode>(),
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        let outputs = contract.outputs.clone();
        let modes = contract.modes.clone();
        let mut args = Vec::with_capacity(input_count);
        for _ in 0..input_count {
            args.push(self.pop(stack, span, dead)?);
        }
        args.reverse();
        let mut takes = Vec::new();
        let mut loans = Vec::new();
        let mut temporaries = Vec::new();
        for (index, arg) in args.into_iter().enumerate() {
            if let Some(place) = arg.place {
                let mode = modes.get(index).copied().unwrap_or(ParameterMode::Take);
                if mode == ParameterMode::Take {
                    takes.push(self.move_value(arg, span)?.place.unwrap());
                } else {
                    let loan = crate::ownership::LoanId(self.next_loan);
                    self.next_loan += 1;
                    self.op(
                        crate::ownership::Op::Borrow {
                            loan,
                            place,
                            kind: if mode == ParameterMode::InOut {
                                crate::ownership::LoanKind::Exclusive
                            } else {
                                crate::ownership::LoanKind::Shared
                            },
                            region: self.region,
                        },
                        span,
                    )?;
                    loans.push(loan);
                    temporaries.push(arg);
                }
            }
        }
        let mut results = Vec::new();
        let mut variant_results = Vec::new();
        let mut values = Vec::new();
        for ty in outputs {
            let place = if self.owner(ty, span)? {
                let place = self.fresh()?;
                if matches!(
                    self.context.definition_of(ty),
                    Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
                ) {
                    variant_results.push((
                        place,
                        self.context
                            .union_ownership_shape(ty, Default::default())
                            .map_err(|e| type_context_error(e, span))?,
                    ));
                } else {
                    results.push((
                        place,
                        self.context
                            .ownership_shape(ty, Default::default())
                            .map_err(|e| type_context_error(e, span))?,
                    ));
                }
                Some(place)
            } else {
                None
            };
            values.push(OwnershipAtom {
                scalar: if place.is_none() {
                    Some(self.scalar()?)
                } else {
                    None
                },
                ty,
                place,
                named: false,
            });
        }
        self.op(
            if variant_results.is_empty() {
                crate::ownership::Op::CallBoundaryTyped {
                    callee: name.into(),
                    takes,
                    results,
                }
            } else {
                crate::ownership::Op::CallBoundaryVariants {
                    callee: name.into(),
                    takes,
                    ordinary_results: results,
                    results: variant_results,
                }
            },
            span,
        )?;
        for loan in loans.into_iter().rev() {
            self.op(crate::ownership::Op::EndLoan { loan }, span)?;
        }
        for temporary in temporaries {
            self.drop_temporary(temporary, span)?;
        }
        stack.extend(values);
        Ok(())
    }
    #[inline(never)]
    fn leaf(
        &mut self,
        node: &Node,
        stack: &mut Vec<OwnershipAtom>,
        locals: &mut BTreeMap<String, OwnershipAtom>,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        use crate::ownership::{AccessKind, Op};
        match &node.kind {
            NodeKind::OctetLiteral { ty, .. } => {
                let place = self.fresh()?;
                self.op(
                    Op::AllocateTyped {
                        place,
                        region: crate::ownership::Region(0),
                        shape: self
                            .context
                            .ownership_shape(*ty, Default::default())
                            .map_err(|e| type_context_error(e, node.span))?,
                    },
                    node.span,
                )?;
                stack.push(OwnershipAtom {
                    scalar: None,
                    ty: *ty,
                    place: Some(place),
                    named: false,
                });
            }
            NodeKind::OctetOperation(operation) => {
                for _ in 0..operation.indices() {
                    self.pop(stack, node.span, dead)?;
                }
                let input = self.pop(stack, node.span, dead)?;
                if operation.consumes() {
                    let input = self.move_value(input, node.span)?;
                    self.op(
                        Op::Drop {
                            place: input
                                .place
                                .ok_or_else(|| generic_error("octet owner absent", node.span))?,
                        },
                        node.span,
                    )?;
                } else {
                    self.access(input, AccessKind::Read, node.span)?;
                    self.drop_temporary(input, node.span)?;
                }
                if let Some(ty) = operation.output_type(&self.context)? {
                    let place = if operation.output_text().is_some() {
                        let place = self.fresh()?;
                        self.op(
                            Op::AllocateTyped {
                                place,
                                region: crate::ownership::Region(0),
                                shape: self
                                    .context
                                    .ownership_shape(ty, Default::default())
                                    .map_err(|e| type_context_error(e, node.span))?,
                            },
                            node.span,
                        )?;
                        Some(place)
                    } else {
                        None
                    };
                    stack.push(OwnershipAtom {
                        scalar: if place.is_none() {
                            Some(self.scalar()?)
                        } else {
                            None
                        },
                        ty,
                        place,
                        named: false,
                    });
                }
            }
            NodeKind::Push(value) => stack.push(OwnershipAtom {
                scalar: Some(self.scalar()?),
                ty: value.ty(),
                place: None,
                named: false,
            }),
            NodeKind::Let(name) => {
                let mut value = self.move_value(self.pop(stack, node.span, dead)?, node.span)?;
                value.named = true;
                locals.insert(name.clone(), value);
            }
            NodeKind::GenericCall { callee, .. } | NodeKind::ForeignCall(callee) => {
                self.call(callee, stack, node.span, dead)?
            }
            NodeKind::VariantNewExpr {
                union_type,
                variant,
            } => self.variant_new(self.ty(*union_type)?, *variant, stack, node.span, dead)?,
            NodeKind::VariantNew {
                union_type,
                variant,
            } => self.variant_new(self.ground(*union_type), *variant, stack, node.span, dead)?,
            NodeKind::RecordNew(record_type)
            | NodeKind::RecordNewExpr(TypeExpr::Ground(record_type)) => {
                self.pack(self.ground(*record_type), stack, node.span, dead)?
            }
            NodeKind::RecordNewExpr(expression) => {
                self.pack(self.ty(*expression)?, stack, node.span, dead)?
            }
            NodeKind::FieldAction {
                record_type,
                field,
                action,
            } => {
                self.field_action(
                    self.ground(*record_type),
                    *field,
                    *action,
                    stack,
                    node.span,
                    dead,
                )?;
            }
            NodeKind::FieldActionExpr {
                record_type,
                field,
                action,
            } => {
                self.field_action(
                    self.ty(*record_type)?,
                    *field,
                    *action,
                    stack,
                    node.span,
                    dead,
                )?;
            }
            NodeKind::RecordGet { record_type, field } => {
                self.field_get(self.ground(*record_type), *field, stack, node.span, dead)?
            }
            NodeKind::RecordGetExpr { record_type, field } => {
                self.field_get(self.ty(*record_type)?, *field, stack, node.span, dead)?
            }
            NodeKind::Word(name) => {
                if let Some(value) = locals.get(name) {
                    stack.push(*value);
                } else if self.contracts.contains_key(name) {
                    self.call(name, stack, node.span, dead)?;
                } else {
                    let primitive = Primitive::parse(name).ok_or_else(|| {
                        generic_error("unknown ownership abstraction primitive", node.span)
                    })?;
                    let transfer = primitive.transfer();
                    let mut args = Vec::new();
                    for _ in 0..transfer.inputs {
                        args.push(self.pop(stack, node.span, dead)?);
                    }
                    args.reverse();
                    if matches!(primitive, Primitive::Drop | Primitive::BufferDrop) {
                        if let Some(place) = args[0].place {
                            self.op(Op::Drop { place }, node.span)?;
                        }
                    } else if matches!(
                        primitive,
                        Primitive::BufferLen | Primitive::BufferGet | Primitive::BufferSet
                    ) {
                        self.access(
                            args[0],
                            if primitive == Primitive::BufferSet {
                                AccessKind::Write
                            } else {
                                AccessKind::Read
                            },
                            node.span,
                        )?;
                        self.drop_temporary(args[0], node.span)?;
                    } else if !matches!(
                        primitive,
                        Primitive::Dup
                            | Primitive::Over
                            | Primitive::Swap
                            | Primitive::Rot
                            | Primitive::BufferNew
                    ) && args.iter().any(|a| a.place.is_some())
                    {
                        return Err(Diagnostic::new(
                            "O107",
                            "owner reached a scalar generic primitive",
                            node.span,
                        ));
                    }
                    if matches!(primitive, Primitive::Dup | Primitive::Over)
                        && args[0].place.is_some()
                    {
                        return Err(Diagnostic::new(
                            "O107",
                            "generic duplication requires Copy",
                            node.span,
                        ));
                    }
                    for output in transfer.outputs {
                        match output {
                            crate::primitive::Output::Input(index) => {
                                stack.push(args[*index as usize])
                            }
                            crate::primitive::Output::Scalar => stack.push(OwnershipAtom {
                                scalar: Some(self.scalar()?),
                                ty: Type::I64,
                                place: None,
                                named: false,
                            }),
                            crate::primitive::Output::BufferOwner => {
                                let place = self.fresh()?;
                                self.op(
                                    Op::AllocateTyped {
                                        place,
                                        region: crate::ownership::Region(0),
                                        shape: self
                                            .context
                                            .ownership_shape(Type::BufferI64, Default::default())
                                            .map_err(|e| type_context_error(e, node.span))?,
                                    },
                                    node.span,
                                )?;
                                stack.push(OwnershipAtom {
                                    scalar: None,
                                    ty: Type::BufferI64,
                                    place: Some(place),
                                    named: false,
                                });
                            }
                        }
                    }
                }
            }
            NodeKind::Trap => {}
            _ => unreachable!("ownership control dispatch"),
        }
        Ok(())
    }
    fn variant_new(
        &mut self,
        ty: Type,
        tag: usize,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        let payload = self
            .context
            .affine_variant_payload_type(ty, tag)
            .map_err(|e| type_context_error(e, span))?;
        let input = self.pop(stack, span, dead)?;
        let place = if self.owner(ty, span)? {
            let output = self.fresh()?;
            let shape = self
                .context
                .union_ownership_shape(ty, Default::default())
                .map_err(|e| type_context_error(e, span))?;
            if self.owner(payload, span)? != input.place.is_some() {
                return Err(Diagnostic::new(
                    "O107",
                    "generic variant payload provenance differs",
                    span,
                ));
            }
            self.op(
                crate::ownership::Op::VariantPackAlternatives {
                    place: output,
                    region: self.region,
                    shape,
                    variant: tag,
                    fields: input.place.map_or_else(Vec::new, |place| vec![(0, place)]),
                },
                span,
            )?;
            Some(output)
        } else {
            None
        };
        let scalar = if place.is_none() {
            Some(self.scalar()?)
        } else {
            None
        };
        stack.push(OwnershipAtom {
            scalar,
            ty,
            place,
            named: false,
        });
        Ok(())
    }
    // Ownership operations carry large shape alternatives. Stage them outside
    // the recursive variant frame instead of reserving their storage per level.
    #[inline(never)]
    fn variant_branch(
        &mut self,
        parent: OwnershipAtom,
        ty: Type,
        tag: &usize,
        prefix: &[OwnershipAtom],
        span: Span,
    ) -> Result<Vec<OwnershipAtom>, Diagnostic> {
        if let Some(place) = parent.place {
            self.op(crate::ownership::Op::Drop { place }, span)?;
        }
        let payload = self
            .context
            .affine_variant_payload_type(ty, *tag)
            .map_err(|e| type_context_error(e, span))?;
        let place = if self.owner(payload, span)? {
            let place = self.fresh()?;
            let op = if matches!(
                self.context.definition_of(payload),
                Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
            ) {
                crate::ownership::Op::CallBoundaryVariants {
                    callee: "template-active-payload-contract".into(),
                    takes: Vec::new(),
                    ordinary_results: Vec::new(),
                    results: vec![(
                        place,
                        self.context
                            .union_ownership_shape(payload, Default::default())
                            .map_err(|e| type_context_error(e, span))?,
                    )],
                }
            } else {
                crate::ownership::Op::AllocateTyped {
                    place,
                    region: self.region,
                    shape: self
                        .context
                        .ownership_shape(payload, Default::default())
                        .map_err(|e| type_context_error(e, span))?,
                }
            };
            self.op(op, span)?;
            Some(place)
        } else {
            None
        };
        let mut branch = self.fork_stack(prefix, span)?;
        branch.push(OwnershipAtom {
            scalar: if place.is_none() {
                Some(self.scalar()?)
            } else {
                None
            },
            ty: payload,
            place,
            named: false,
        });
        Ok(branch)
    }
    #[inline(never)]
    fn join_variant_branch(
        &mut self,
        joined: &mut Option<(crate::ownership::ResourceCursor, Vec<OwnershipAtom>)>,
        mut branch: Vec<OwnershipAtom>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if let Some((previous, mut previous_stack)) = joined.take() {
            let mut previous =
                self.normalize_join_owners(&mut previous_stack, &mut branch, previous, span)?;
            let mut pairs = Vec::new();
            if previous_stack.len() != branch.len() {
                return Err(Diagnostic::new(
                    "O200",
                    "generic variant result interface differs",
                    span,
                ));
            }
            for (left, right) in previous_stack.iter_mut().zip(&branch) {
                match (left.place, right.place) {
                    (None, None) => {
                        if left.scalar != right.scalar {
                            left.scalar = Some(self.scalar()?);
                        }
                    }
                    (Some(a), Some(b)) if left.ty == right.ty && left.named == right.named => {
                        if a != b {
                            pairs.push((b, a));
                        }
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "O200",
                            "generic variant ownership result differs",
                            span,
                        ));
                    }
                }
            }
            if !previous
                .join_from(&self.cursor, &pairs, &mut self.budget)
                .map_err(|e| Diagnostic::new(e.code, e.message, span))?
            {
                return Err(Diagnostic::new(
                    "O200",
                    "generic variant source ownership worlds differ",
                    span,
                ));
            }
            *joined = Some((previous, previous_stack));
        } else {
            *joined = Some((
                self.cursor
                    .fork(&mut self.budget)
                    .map_err(|e| Diagnostic::new(e.code, e.message, span))?,
                branch,
            ));
        }
        Ok(())
    }
    #[inline(never)]
    fn variant_match(
        &mut self,
        job: OwnershipVariantMatch<'_>,
        stack: &mut Vec<OwnershipAtom>,
        locals: &BTreeMap<String, OwnershipAtom>,
        depth: usize,
        dead: bool,
    ) -> Result<bool, Diagnostic> {
        let OwnershipVariantMatch { ty, arms, span } = job;
        let parent = self.pop(stack, span, dead)?;
        let base = self
            .cursor
            .fork(&mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        let prefix = self.fork_stack(stack, span)?;
        let mut joined: Option<(crate::ownership::ResourceCursor, Vec<OwnershipAtom>)> = None;
        let mut all_dead = true;
        for (tag, body) in arms {
            self.cursor = base
                .fork(&mut self.budget)
                .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
            let mut branch = self.variant_branch(parent, ty, tag, &prefix, span)?;
            let bindings = self.fork_locals(locals, span)?;
            let branch_dead = self.block(body, &mut branch, bindings, depth + 1, dead)?;
            if branch_dead {
                for value in branch {
                    if let Some(place) = value.place {
                        self.drop_if_live(place, span)?;
                    }
                }
                continue;
            }
            all_dead = false;
            self.join_variant_branch(&mut joined, branch, span)?;
        }
        if let Some((cursor, output)) = joined {
            self.cursor = cursor;
            *stack = output;
        }
        Ok(all_dead)
    }
    fn pack(
        &mut self,
        ty: Type,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        let shape = self
            .context
            .ownership_shape(ty, Default::default())
            .map_err(|e| type_context_error(e, span))?;
        let mut args = Vec::new();
        for _ in 0..shape.field_count() {
            args.push(self.pop(stack, span, dead)?);
        }
        args.reverse();
        let place = if self.owner(ty, span)? {
            let place = self.fresh()?;
            let fields = args
                .iter()
                .enumerate()
                .filter_map(|(index, arg)| arg.place.map(|p| (index, p)))
                .collect();
            self.op(
                crate::ownership::Op::Pack {
                    place,
                    region: crate::ownership::Region(0),
                    shape,
                    fields,
                },
                span,
            )?;
            Some(place)
        } else {
            None
        };
        stack.push(OwnershipAtom {
            scalar: if place.is_none() {
                Some(self.scalar()?)
            } else {
                None
            },
            ty,
            place,
            named: false,
        });
        Ok(())
    }
    fn field_action(
        &mut self,
        ty: Type,
        field: usize,
        action: crate::ast::FieldAction,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        let parent = self.pop(stack, span, dead)?;
        let place = parent.place.ok_or_else(|| {
            Diagnostic::new("DT002", "partial fields require an owning record", span)
        })?;
        if self.cursor.is_borrowed(place) {
            return Err(Diagnostic::new(
                "O107",
                "partial fields require an owned parent",
                span,
            ));
        }
        let field_type = self
            .context
            .ownership_shape(ty, Default::default())
            .map_err(|e| type_context_error(e, span))?
            .field_type(field)
            .ok_or_else(|| generic_error("invalid abstract partial field", span))?;
        if action == crate::ast::FieldAction::Take {
            let field_out = if self.owner(field_type, span)? {
                Some(self.fresh()?)
            } else {
                None
            };
            self.op(
                crate::ownership::Op::PathTake {
                    parent_in: place,
                    parent_out: place,
                    field_out,
                    path: vec![field],
                },
                span,
            )?;
            self.drop_temporary(parent, span)?;
            stack.push(OwnershipAtom {
                scalar: if field_out.is_none() {
                    Some(self.scalar()?)
                } else {
                    None
                },
                ty: field_type,
                place: field_out,
                named: false,
            });
        } else {
            if !parent.named {
                return Err(Diagnostic::new(
                    "O107",
                    "field installation requires a named owner",
                    span,
                ));
            }
            let incoming = self.pop(stack, span, dead)?;
            let op = if action == crate::ast::FieldAction::Init {
                crate::ownership::Op::PathInit {
                    parent_in: place,
                    parent_out: place,
                    incoming: incoming.place,
                    path: vec![field],
                }
            } else {
                crate::ownership::Op::PathReplace {
                    parent_in: place,
                    parent_out: place,
                    incoming: incoming.place,
                    path: vec![field],
                }
            };
            self.op(op, span)?;
        }
        Ok(())
    }
    fn field_get(
        &mut self,
        ty: Type,
        field: usize,
        stack: &mut Vec<OwnershipAtom>,
        span: Span,
        dead: bool,
    ) -> Result<(), Diagnostic> {
        let record = self.pop(stack, span, dead)?;
        if let Some(place) = record.place {
            self.op(
                crate::ownership::Op::AccessPath {
                    place,
                    path: vec![field],
                    kind: crate::ownership::AccessKind::Read,
                },
                span,
            )?;
        }
        let field_type = self
            .context
            .ownership_shape(ty, Default::default())
            .map_err(|e| type_context_error(e, span))?
            .field_type(field)
            .ok_or_else(|| generic_error("invalid abstract field", span))?;
        if self.owner(field_type, span)? {
            return Err(Diagnostic::new(
                "O107",
                "owned field extraction is not admitted",
                span,
            ));
        }
        self.drop_temporary(record, span)?;
        stack.push(OwnershipAtom {
            scalar: Some(self.scalar()?),
            ty: field_type,
            place: None,
            named: false,
        });
        Ok(())
    }
    fn fork_locals(
        &mut self,
        locals: &BTreeMap<String, OwnershipAtom>,
        span: Span,
    ) -> Result<BTreeMap<String, OwnershipAtom>, Diagnostic> {
        let bytes = locals
            .keys()
            .try_fold(0usize, |n, name| {
                n.checked_add(name.len() + std::mem::size_of::<OwnershipAtom>())
            })
            .ok_or_else(|| generic_error("ownership binding copy overflow", span))?;
        self.budget
            .charge_metadata(locals.len(), locals.len(), bytes)
            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        Ok(locals.clone())
    }
    /// Differing owning alternatives consume named references into the result
    /// interface, matching explicit moves on concrete KIR predecessor edges.
    #[inline(never)]
    fn normalize_join_owners(
        &mut self,
        left: &mut [OwnershipAtom],
        right: &mut [OwnershipAtom],
        left_cursor: crate::ownership::ResourceCursor,
        span: Span,
    ) -> Result<crate::ownership::ResourceCursor, Diagnostic> {
        let differing: Vec<_> = left
            .iter()
            .zip(right.iter())
            .enumerate()
            .filter_map(|(index, (a, b))| {
                (a.place.is_some()
                    && b.place.is_some()
                    && a.ty == b.ty
                    && (a.place != b.place || a.named != b.named))
                    .then_some(index)
            })
            .collect();
        for index in &differing {
            right[*index] = self.move_value(right[*index], span)?;
        }
        let right_cursor = std::mem::replace(&mut self.cursor, left_cursor);
        for index in differing {
            left[index] = self.move_value(left[index], span)?;
        }
        Ok(std::mem::replace(&mut self.cursor, right_cursor))
    }
    fn same_stack(left: &[OwnershipAtom], right: &[OwnershipAtom]) -> bool {
        left.len() == right.len()
            && left.iter().zip(right).all(|(a, b)| {
                // Rigid typing already proves equality of value stack types. Copy
                // slots contribute no ownership facts, whatever their marker type.
                if a.place.is_none() && b.place.is_none() {
                    true
                } else {
                    a == b
                }
            })
    }
    /// Rigid row checking has already established the Copy-slot types. A
    /// condition may permute actual owner references; the returning body must
    /// restore their exact identities, and its false exit keeps that permutation.
    fn same_stack_types(left: &[OwnershipAtom], right: &[OwnershipAtom]) -> bool {
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(a, b)| match (a.place, b.place) {
                    (None, None) => true,
                    (Some(_), Some(_)) => a.ty == b.ty,
                    _ => false,
                })
    }
    fn fork_stack(
        &mut self,
        stack: &[OwnershipAtom],
        span: Span,
    ) -> Result<Vec<OwnershipAtom>, Diagnostic> {
        self.budget
            .charge_metadata(
                stack.len(),
                stack.len(),
                stack
                    .len()
                    .saturating_mul(std::mem::size_of::<OwnershipAtom>()),
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, span))?;
        Ok(stack.to_vec())
    }
    // Keep mutually exclusive control state out of every recursive block frame.
    #[inline(never)]
    fn branch(
        &mut self,
        node: &Node,
        stack: &mut Vec<OwnershipAtom>,
        locals: &BTreeMap<String, OwnershipAtom>,
        depth: usize,
        dead: bool,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::If {
            then_body,
            else_body,
        } = &node.kind
        else {
            unreachable!("ownership branch dispatch")
        };
        let condition = self.pop(stack, node.span, dead)?;
        let branch_site = self.steps as u64;
        let before = self
            .cursor
            .fork(&mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        let mut right = self.fork_stack(stack, node.span)?;
        let mut left = self.fork_stack(stack, node.span)?;
        let left_locals = self.fork_locals(locals, node.span)?;
        let left_possible = self
            .cursor
            .template_branch(
                condition.scalar,
                branch_site,
                true,
                &self.limits,
                &mut self.budget,
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        let left_dead = self.block(
            then_body,
            &mut left,
            left_locals,
            depth + 1,
            dead || !left_possible,
        )?;
        let mut left_cursor = self
            .cursor
            .fork(&mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        self.cursor = before;
        let right_locals = self.fork_locals(locals, node.span)?;
        let right_possible = self
            .cursor
            .template_branch(
                condition.scalar,
                branch_site,
                false,
                &self.limits,
                &mut self.budget,
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        let right_dead = self.block(
            else_body,
            &mut right,
            right_locals,
            depth + 1,
            dead || !right_possible,
        )?;
        if !left_dead && !right_dead {
            self.budget
                .charge_metadata(
                    left.len().saturating_add(1),
                    left.len(),
                    left.len().saturating_mul(std::mem::size_of::<(
                        crate::ownership::Place,
                        crate::ownership::Place,
                    )>()),
                )
                .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
            left_cursor =
                self.normalize_join_owners(&mut left, &mut right, left_cursor, node.span)?;
            let mut pairs = Vec::new();
            let stacks_match = left.len() == right.len()
                && left
                    .iter()
                    .zip(&right)
                    .all(|(a, b)| match (a.place, b.place) {
                        (None, None) => true,
                        (Some(lp), Some(rp)) if a.ty == b.ty && a.named == b.named => {
                            if lp == rp {
                                true
                            } else if !a.named {
                                pairs.push((rp, lp));
                                true
                            } else {
                                false
                            }
                        }
                        _ => false,
                    });
            if !stacks_match
                || !left_cursor
                    .join_from(&self.cursor, &pairs, &mut self.budget)
                    .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?
            {
                return Err(Diagnostic::new(
                    "O200",
                    "generic ownership state disagrees at branch join",
                    node.span,
                ));
            }
            for (a, b) in left.iter_mut().zip(&right) {
                if a.place.is_none() && a.scalar != b.scalar {
                    a.scalar = Some(self.scalar()?);
                }
            }
            self.cursor = left_cursor;
            *stack = left;
        } else if right_dead && !left_dead {
            self.cursor = left_cursor;
            *stack = left;
        } else {
            *stack = right;
        }
        Ok(left_dead && right_dead)
    }
    #[inline(never)]
    fn loop_body(
        &mut self,
        node: &Node,
        stack: &mut Vec<OwnershipAtom>,
        locals: &BTreeMap<String, OwnershipAtom>,
        depth: usize,
        dead: bool,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::While { condition, body } = &node.kind else {
            unreachable!("ownership loop dispatch")
        };
        let before = self
            .cursor
            .fork(&mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        let entry = self.fork_stack(stack, node.span)?;
        let condition_locals = self.fork_locals(locals, node.span)?;
        let condition_dead = self.block(condition, stack, condition_locals, depth + 1, dead)?;
        self.pop(stack, node.span, condition_dead)?;
        // The condition is a real transition, not a backedge. Its false
        // exit retains the actual mask, while every continuing body below
        // must restore the header through authenticated kernel receipts.
        // Requiring an initialized header here would reject a legitimate
        // condition take followed by body initialization.
        if !condition_dead && !Self::same_stack_types(stack, &entry) {
            return Err(Diagnostic::new(
                "O200",
                "generic ownership condition changes the loop stack",
                node.span,
            ));
        }
        let after_condition = self
            .cursor
            .fork(&mut self.budget)
            .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
        let exit_stack = self.fork_stack(stack, node.span)?;
        let body_locals = self.fork_locals(locals, node.span)?;
        let body_dead = self.block(body, stack, body_locals, depth + 1, condition_dead)?;
        if !body_dead
            && (!Self::same_stack(stack, &entry)
                || !before
                    .compare_returning_state(&self.cursor, &mut self.budget)
                    .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?)
        {
            return Err(Diagnostic::new(
                "O200",
                "generic ownership state disagrees at backedge",
                node.span,
            ));
        }
        self.cursor = after_condition;
        *stack = exit_stack;
        Ok(condition_dead)
    }
    #[inline(never)]
    fn block(
        &mut self,
        body: &Block,
        stack: &mut Vec<OwnershipAtom>,
        mut locals: BTreeMap<String, OwnershipAtom>,
        depth: usize,
        mut dead: bool,
    ) -> Result<bool, Diagnostic> {
        if depth >= self.source_limits.max_depth.min(256) {
            return Err(Diagnostic::new(
                "G900",
                "symbolic ownership depth exceeded",
                Span::default(),
            ));
        }
        self.budget
            .charge_metadata(
                locals.len(),
                locals.len(),
                locals.keys().map(String::len).sum(),
            )
            .map_err(|e| {
                Diagnostic::new(
                    e.code,
                    e.message,
                    body.first().map_or(Span::default(), |n| n.span),
                )
            })?;
        let inherited: BTreeSet<_> = locals.keys().cloned().collect();
        for node in body {
            self.steps += 1;
            if self.steps > self.source_limits.max_steps {
                return Err(Diagnostic::new(
                    "G900",
                    "symbolic ownership work exceeded",
                    node.span,
                ));
            }
            match &node.kind {
                NodeKind::SharedOperation { .. } | NodeKind::SharedMatch { .. } => {
                    return Err(generic_error(
                        "shared templates require the private symbolic resource path",
                        node.span,
                    ));
                }
                NodeKind::VariantMatchExpr { union_type, arms } => {
                    dead = self.variant_match(
                        OwnershipVariantMatch {
                            ty: self.ty(*union_type)?,
                            arms,
                            span: node.span,
                        },
                        stack,
                        &locals,
                        depth,
                        dead,
                    )?;
                }
                NodeKind::VariantMatch { union_type, arms } => {
                    dead = self.variant_match(
                        OwnershipVariantMatch {
                            ty: self.ground(*union_type),
                            arms,
                            span: node.span,
                        },
                        stack,
                        &locals,
                        depth,
                        dead,
                    )?;
                }
                NodeKind::Trap => {
                    dead = true;
                }
                NodeKind::OctetWith { text, body } => {
                    dead = self.octet_projection(
                        OctetOwnershipProjection {
                            text: *text,
                            body,
                            span: node.span,
                        },
                        stack,
                        &locals,
                        depth,
                        dead,
                    )?;
                }
                NodeKind::FieldWith {
                    record_type,
                    field,
                    mode,
                    body,
                } => {
                    dead = self.projection(
                        OwnershipProjection {
                            ty: self.ground(*record_type),
                            field: *field,
                            mode: *mode,
                            body,
                            span: node.span,
                        },
                        stack,
                        &locals,
                        depth,
                        dead,
                    )?;
                }
                NodeKind::FieldWithExpr {
                    record_type,
                    field,
                    mode,
                    body,
                } => {
                    dead = self.projection(
                        OwnershipProjection {
                            ty: self.ty(*record_type)?,
                            field: *field,
                            mode: *mode,
                            body,
                            span: node.span,
                        },
                        stack,
                        &locals,
                        depth,
                        dead,
                    )?;
                }
                NodeKind::If { .. } => {
                    dead = self.branch(node, stack, &locals, depth, dead)?;
                }
                NodeKind::While { .. } => {
                    dead = self.loop_body(node, stack, &locals, depth, dead)?;
                }
                _ => self.leaf(node, stack, &mut locals, dead)?,
            }
        }
        for (name, value) in locals.iter().rev() {
            if !inherited.contains(name)
                && let Some(place) = value.place
                && !stack.iter().any(|v| v.place == Some(place))
            {
                self.drop_if_live(place, body.last().map_or(Span::default(), |n| n.span))?;
            }
        }
        Ok(dead)
    }
    #[inline(never)]
    fn octet_projection(
        &mut self,
        projection: OctetOwnershipProjection<'_>,
        stack: &mut Vec<OwnershipAtom>,
        locals: &BTreeMap<String, OwnershipAtom>,
        depth: usize,
        dead: bool,
    ) -> Result<bool, Diagnostic> {
        let OctetOwnershipProjection { text, body, span } = projection;
        use crate::ownership::{LoanId, Op, Region};
        for _ in 0..2 {
            self.pop(stack, span, dead)?;
        }
        let receiver = self.pop(stack, span, dead)?;
        if !crate::octets::matches_type(&self.context, receiver.ty, text) {
            return Err(Diagnostic::new(
                "TX001",
                "octet projection family mismatch",
                span,
            ));
        }
        let from = receiver.place.ok_or_else(|| {
            Diagnostic::new("O107", "octet projection requires a live receiver", span)
        })?;
        let to = self.fresh()?;
        let loan = LoanId(self.next_loan);
        self.next_loan = self
            .next_loan
            .checked_add(1)
            .ok_or_else(|| generic_error("loan namespace exhausted", span))?;
        let region = Region(self.next_region);
        self.next_region = self
            .next_region
            .checked_add(1)
            .ok_or_else(|| generic_error("region namespace exhausted", span))?;
        self.op(Op::BeginRegion { region }, span)?;
        self.op(
            Op::ProjectOctets {
                from,
                to,
                loan,
                region,
            },
            span,
        )?;
        stack.push(OwnershipAtom {
            scalar: None,
            ty: receiver.ty,
            place: Some(to),
            named: true,
        });
        let outer = self.region;
        self.region = region;
        let nested = self.fork_locals(locals, span)?;
        let dead = self.block(body, stack, nested, depth + 1, dead)?;
        self.region = outer;
        if dead {
            stack.retain(|a| a.place != Some(to));
        }
        if stack.iter().any(|a| a.place == Some(to)) {
            return Err(Diagnostic::new(
                "O107",
                "octet view escapes its lexical body",
                span,
            ));
        }
        self.op(Op::EndProjection { place: to }, span)?;
        self.op(Op::EndRegion { region }, span)?;
        self.drop_temporary(receiver, span)?;
        Ok(dead)
    }
    #[inline(never)]
    fn projection(
        &mut self,
        projection: OwnershipProjection<'_>,
        stack: &mut Vec<OwnershipAtom>,
        locals: &BTreeMap<String, OwnershipAtom>,
        depth: usize,
        dead: bool,
    ) -> Result<bool, Diagnostic> {
        let OwnershipProjection {
            ty,
            field,
            mode,
            body,
            span,
        } = projection;
        use crate::ownership::{LoanId, LoanKind, Op, Region};
        let receiver = self.pop(stack, span, dead)?;
        let from = receiver
            .place
            .ok_or_else(|| Diagnostic::new("O107", "projection requires an owning root", span))?;
        let to = self.fresh()?;
        let loan = LoanId(self.next_loan);
        self.next_loan += 1;
        let region = Region(self.next_region);
        self.next_region += 1;
        let field_type = self
            .context
            .ownership_shape(ty, Default::default())
            .map_err(|e| type_context_error(e, span))?
            .field_type(field)
            .ok_or_else(|| generic_error("invalid projection field", span))?;
        self.op(Op::BeginRegion { region }, span)?;
        self.op(
            Op::Project {
                from,
                to,
                field,
                loan,
                kind: if mode == ParameterMode::InOut {
                    LoanKind::Exclusive
                } else {
                    LoanKind::Shared
                },
                region,
            },
            span,
        )?;
        stack.push(OwnershipAtom {
            scalar: None,
            ty: field_type,
            place: Some(to),
            named: true,
        });
        let outer = self.region;
        self.region = region;
        let body_locals = self.fork_locals(locals, span)?;
        let dead = self.block(body, stack, body_locals, depth + 1, dead)?;
        self.region = outer;
        if dead {
            stack.retain(|a| a.place != Some(to));
        }
        if stack.iter().any(|a| a.place == Some(to)) {
            return Err(Diagnostic::new(
                "O107",
                "projection escapes its lexical body",
                span,
            ));
        }
        self.op(Op::EndProjection { place: to }, span)?;
        self.op(Op::EndRegion { region }, span)?;
        self.drop_temporary(receiver, span)?;
        Ok(dead)
    }
}
/// Copy-bound erasure preserves owner topology; rigid checking above remains authoritative for types.
/// Run the complete erased graph through the same KIR and omitted-source verification as concrete code.
fn verify_returned_template_ownership(
    source: &SourceProgram,
    limits: &Limits,
    abstraction: &TemplateOwnershipContext,
    budget: &mut crate::ownership::CursorBudget,
) -> Result<(), Diagnostic> {
    fn ty(
        source: &SourceProgram,
        abstraction: &TemplateOwnershipContext,
        expression: TypeExpr,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        erased_ownership_type(
            source,
            &abstraction.constructors,
            &abstraction.ground_types,
            expression,
            span,
        )
    }
    fn block(
        source: &SourceProgram,
        abstraction: &TemplateOwnershipContext,
        body: &Block,
        budget: &mut crate::ownership::CursorBudget,
        depth: usize,
        limits: &Limits,
    ) -> Result<Block, Diagnostic> {
        if depth >= limits.max_depth.min(128) {
            return Err(Diagnostic::new(
                "G900",
                "returned template erasure depth exceeded",
                Span::default(),
            ));
        }
        let mut result = Vec::new();
        for node in body {
            budget
                .charge_metadata(1, 1, std::mem::size_of::<Node>())
                .map_err(|e| Diagnostic::new(e.code, e.message, node.span))?;
            let ground = |ty_: Type| ty(source, abstraction, TypeExpr::Ground(ty_), node.span);
            let expression = |expression| ty(source, abstraction, expression, node.span);
            let kind = match &node.kind {
                NodeKind::GenericCall { callee, .. } => NodeKind::Word(callee.clone()),
                NodeKind::RecordNewExpr(expr) => NodeKind::RecordNew(expression(*expr)?),
                NodeKind::RecordNew(record) => NodeKind::RecordNew(ground(*record)?),
                NodeKind::RecordGetExpr { record_type, field } => NodeKind::RecordGet {
                    record_type: expression(*record_type)?,
                    field: *field,
                },
                NodeKind::RecordGet { record_type, field } => NodeKind::RecordGet {
                    record_type: ground(*record_type)?,
                    field: *field,
                },
                NodeKind::FieldBorrowExpr {
                    record_type,
                    field,
                    mode,
                } => NodeKind::FieldBorrow {
                    record_type: expression(*record_type)?,
                    field: *field,
                    mode: *mode,
                },
                NodeKind::FieldBorrow {
                    record_type,
                    field,
                    mode,
                } => NodeKind::FieldBorrow {
                    record_type: ground(*record_type)?,
                    field: *field,
                    mode: *mode,
                },
                NodeKind::FieldActionExpr {
                    record_type,
                    field,
                    action,
                } => NodeKind::FieldAction {
                    record_type: expression(*record_type)?,
                    field: *field,
                    action: *action,
                },
                NodeKind::FieldAction {
                    record_type,
                    field,
                    action,
                } => NodeKind::FieldAction {
                    record_type: ground(*record_type)?,
                    field: *field,
                    action: *action,
                },
                NodeKind::FieldWithExpr {
                    record_type,
                    field,
                    mode,
                    body,
                } => NodeKind::FieldWith {
                    record_type: expression(*record_type)?,
                    field: *field,
                    mode: *mode,
                    body: block(source, abstraction, body, budget, depth + 1, limits)?,
                },
                NodeKind::FieldWith {
                    record_type,
                    field,
                    mode,
                    body,
                } => NodeKind::FieldWith {
                    record_type: ground(*record_type)?,
                    field: *field,
                    mode: *mode,
                    body: block(source, abstraction, body, budget, depth + 1, limits)?,
                },
                NodeKind::If {
                    then_body,
                    else_body,
                } => NodeKind::If {
                    then_body: block(source, abstraction, then_body, budget, depth + 1, limits)?,
                    else_body: block(source, abstraction, else_body, budget, depth + 1, limits)?,
                },
                NodeKind::While { condition, body } => NodeKind::While {
                    condition: block(source, abstraction, condition, budget, depth + 1, limits)?,
                    body: block(source, abstraction, body, budget, depth + 1, limits)?,
                },
                NodeKind::OctetWith { text, body } => NodeKind::OctetWith {
                    text: *text,
                    body: block(source, abstraction, body, budget, depth + 1, limits)?,
                },
                _ => node.kind.clone(),
            };
            result.push(Node {
                kind,
                span: node.span,
            });
        }
        Ok(result)
    }
    let mut functions = Vec::new();
    for declaration in &source.declarations {
        let mut function = match declaration {
            Declaration::Function(function) => {
                let mut function = function.clone();
                for input in &mut function.inputs {
                    *input = ty(
                        source,
                        abstraction,
                        TypeExpr::Ground(data_sort(*input, function.span)?),
                        function.span,
                    )?
                    .into();
                }
                for output in &mut function.outputs {
                    *output = ty(
                        source,
                        abstraction,
                        TypeExpr::Ground(data_sort(*output, function.span)?),
                        function.span,
                    )?
                    .into();
                }
                for parameter in &mut function.params {
                    parameter.ty = ty(
                        source,
                        abstraction,
                        TypeExpr::Ground(data_sort(parameter.ty, parameter.span)?),
                        parameter.span,
                    )?
                    .into();
                }
                function
            }
            Declaration::GenericWord(word) => Function {
                name: word.name.clone(),
                kind: FunctionKind::Word,
                params: Vec::new(),
                inputs: word
                    .inputs
                    .iter()
                    .map(|expr| {
                        ty(
                            source,
                            abstraction,
                            expr.data().ok_or_else(|| {
                                generic_error(
                                    "control cannot enter returned data erasure",
                                    word.span,
                                )
                            })?,
                            word.span,
                        )
                        .map(InterfaceSort::Data)
                    })
                    .collect::<Result<_, _>>()?,
                outputs: word
                    .outputs
                    .iter()
                    .map(|expr| {
                        ty(
                            source,
                            abstraction,
                            expr.data().ok_or_else(|| {
                                generic_error(
                                    "control cannot enter returned data erasure",
                                    word.span,
                                )
                            })?,
                            word.span,
                        )
                        .map(InterfaceSort::Data)
                    })
                    .collect::<Result<_, _>>()?,
                input_modes: word.input_modes.clone(),
                result_loans: word.result_loans.clone(),
                body: word.body.clone(),
                span: word.span,
                signature_origin: SignatureOrigin::Explicit,
                declared_effects: Some(word.declared_effects),
            },
        };
        function.body = block(source, abstraction, &function.body, budget, 0, limits)?;
        functions.push(function);
    }
    check_with_profile(
        Program {
            types: abstraction.context.raw_table(),
            controls: Vec::new(),
            type_origins: Vec::new(),
            functions,
        },
        limits,
        source.profile,
    )?;
    Ok(())
}

fn template_ownership_context(
    source: &SourceProgram,
    budget: &mut crate::ownership::CursorBudget,
) -> Result<TemplateOwnershipContext, Diagnostic> {
    use crate::type_context::{
        Field, NominalIdentity, TypeContext, TypeContextLimits, TypeDefinition,
    };
    let mut metadata = source
        .types
        .types
        .len()
        .saturating_mul(std::mem::size_of::<crate::type_context::TypeDefinition>());
    let mut edges = 0usize;
    for definition in &source.types.types {
        match definition {
            TypeDefinition::Record { identity, fields } => {
                metadata = metadata.saturating_add(
                    identity.declaration.len()
                        + identity.arguments.len() * std::mem::size_of::<usize>(),
                );
                for field in fields {
                    metadata =
                        metadata.saturating_add(std::mem::size_of::<Field>() + field.name.len());
                }
                edges = edges.saturating_add(fields.len() + identity.arguments.len());
            }
            TypeDefinition::TaggedUnion { identity, variants } => {
                metadata = metadata.saturating_add(
                    identity.declaration.len()
                        + identity.arguments.len() * std::mem::size_of::<usize>(),
                );
                for variant in variants {
                    metadata = metadata.saturating_add(
                        std::mem::size_of::<crate::type_context::Variant>() + variant.name.len(),
                    );
                    for field in &variant.fields {
                        metadata = metadata
                            .saturating_add(std::mem::size_of::<Field>() + field.name.len());
                    }
                    edges = edges.saturating_add(variant.fields.len());
                }
            }
            _ => {}
        }
    }
    for declaration in &source.constructors.declarations {
        metadata = metadata.saturating_add(128);
        for field in &declaration.fields {
            metadata = metadata.saturating_add(std::mem::size_of::<Field>() + field.name.len());
        }
        edges = edges.saturating_add(declaration.fields.len());
    }
    budget
        .charge_metadata(
            source.types.types.len().saturating_add(edges),
            source
                .types
                .types
                .len()
                .saturating_add(source.constructors.declarations.len())
                .saturating_add(edges),
            metadata,
        )
        .map_err(|e| Diagnostic::new(e.code, e.message, Span::default()))?;
    let mut raw = source.types.clone();
    let constructors: Vec<_> = (0..source.constructors.declarations.len())
        .map(|i| Type::Defined(raw.types.len() + i))
        .collect();
    budget
        .charge_metadata(
            source.constructors.instances.len(),
            source.constructors.instances.len(),
            source.constructors.instances.len() * std::mem::size_of::<(Type, Type)>(),
        )
        .map_err(|e| Diagnostic::new(e.code, e.message, Span::default()))?;
    let ground_types: BTreeMap<_, _> = source
        .constructors
        .instances
        .iter()
        .map(|instance| {
            let ty = constructors
                .get(instance.constructor)
                .copied()
                .ok_or_else(|| {
                    generic_error(
                        "ownership instance refers to a missing constructor",
                        Span::default(),
                    )
                })?;
            Ok((instance.ty, ty))
        })
        .collect::<Result<_, Diagnostic>>()?;
    let erased = |expression: TypeExpr, span: Span| {
        erased_ownership_type(source, &constructors, &ground_types, expression, span)
    };
    for (ordinal, declaration) in source.constructors.declarations.iter().enumerate() {
        if raw.types.len() >= 4096 {
            return Err(Diagnostic::new(
                "G900",
                "ownership abstraction type budget exceeded",
                Span::default(),
            ));
        }
        let fields = declaration
            .fields
            .iter()
            .map(|f| {
                let ty = erased(f.expression,f.type_span)?;
                let at = match ty {
                    Type::Defined(i) => i,
                    _ => source.types.types.iter().position(|definition|matches!(definition,TypeDefinition::Primitive(t) if *t==ty)).unwrap_or(usize::MAX),
                };
                Ok(Field {
                    name: f.name.clone(),
                    ty: at,
                })
            })
            .collect::<Result<Vec<_>,Diagnostic>>()?;
        let identity = NominalIdentity {
            source_digest: declaration.source_digest,
            declaration: format!("ownership-abstraction:{ordinal}"),
            arguments: vec![],
        };
        raw.types.push(if declaration.tagged_union {
            TypeDefinition::TaggedUnion {
                identity,
                variants: fields
                    .into_iter()
                    .map(|field| crate::type_context::Variant {
                        name: field.name,
                        fields: vec![Field {
                            name: "payload".into(),
                            ty: field.ty,
                        }],
                    })
                    .collect(),
            }
        } else {
            TypeDefinition::Record { identity, fields }
        });
    }
    let context = TypeContext::validate(&raw, &TypeContextLimits::default())
        .map_err(|e| type_context_error(e, Span::default()))?;
    for ty in &constructors {
        if !crate::check::data_capabilities_of(&context, *ty)
            .map_err(|e| type_context_error(e, Span::default()))?
            .copy
        {
            if matches!(
                context.definition_of(*ty),
                Ok(TypeDefinition::TaggedUnion { .. })
            ) {
                context
                    .union_ownership_shape(*ty, Default::default())
                    .map_err(|e| type_context_error(e, Span::default()))?;
            } else {
                context
                    .ownership_shape(*ty, Default::default())
                    .map_err(|e| type_context_error(e, Span::default()))?;
            }
        }
    }
    let mut contracts = BTreeMap::new();
    for declaration in &source.declarations {
        let (name_bytes, output_count, mode_count) = match declaration {
            Declaration::Function(f) => (f.name.len(), f.outputs.len(), f.input_modes.len()),
            Declaration::GenericWord(w) => (w.name.len(), w.outputs.len(), w.input_modes.len()),
        };
        budget
            .charge_metadata(
                1 + output_count + mode_count,
                1 + output_count + mode_count,
                name_bytes
                    + output_count * std::mem::size_of::<Type>()
                    + mode_count * std::mem::size_of::<ParameterMode>(),
            )
            .map_err(|e| Diagnostic::new(e.code, e.message, Span::default()))?;
        let (name, input_count, outputs, modes) = match declaration {
            Declaration::Function(f) => (
                f.name.clone(),
                f.inputs.len(),
                f.outputs
                    .iter()
                    .map(|sort| {
                        let ty = data_sort(*sort, f.span)?;
                        Ok(ground_types.get(&ty).copied().unwrap_or(ty))
                    })
                    .collect::<Result<Vec<_>, Diagnostic>>()?,
                f.input_modes.clone(),
            ),
            Declaration::GenericWord(w) => (
                w.name.clone(),
                w.inputs.len(),
                w.outputs
                    .iter()
                    .map(|e| {
                        erased(
                            e.data().ok_or_else(|| {
                                generic_error("control cannot enter data ownership erasure", w.span)
                            })?,
                            w.span,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                w.input_modes.clone(),
            ),
        };
        contracts.insert(
            name,
            OwnershipContract {
                input_count,
                outputs,
                modes,
            },
        );
    }
    Ok(TemplateOwnershipContext {
        context,
        constructors,
        ground_types,
        contracts,
    })
}
fn verify_template_ownership(
    source: &SourceProgram,
    word: &GenericWord,
    limits: &Limits,
    abstraction: &TemplateOwnershipContext,
    budget: &mut crate::ownership::CursorBudget,
) -> Result<(), Diagnostic> {
    use crate::ownership::{
        BasicBlock, BlockId, InputKind, Op, OwnershipProgram, Place, Region, Terminator, TypedInput,
    };
    let context = abstraction.context.clone();
    budget
        .charge_metadata(
            1,
            abstraction.constructors.len(),
            abstraction.constructors.len() * std::mem::size_of::<Type>(),
        )
        .map_err(|e| Diagnostic::new(e.code, e.message, word.span))?;
    let constructors = abstraction.constructors.clone();
    let erased = |expression: InterfaceExpr| {
        erased_ownership_type(
            source,
            &constructors,
            &abstraction.ground_types,
            expression,
            word.span,
        )
    };
    for expression in word.inputs.iter().chain(&word.outputs) {
        executable_ownership_kind(&context, erased(*expression)?, word.span)?;
    }
    let mut inputs = Vec::new();
    let mut variant_inputs = Vec::new();
    let mut stack = Vec::new();
    let mut next_place = 0;
    for (index, expression) in word.inputs.iter().enumerate() {
        let ty = erased(*expression)?;
        let place = if executable_ownership_kind(&context, ty, word.span)? {
            let place = Place(next_place);
            next_place += 1;
            if matches!(
                context.definition_of(ty),
                Ok(crate::type_context::TypeDefinition::TaggedUnion { .. })
            ) {
                variant_inputs.push(crate::ownership::TypedUnionInput {
                    place,
                    kind: InputKind::Owned,
                    shape: context
                        .union_ownership_shape(ty, Default::default())
                        .map_err(|e| type_context_error(e, word.span))?,
                });
            } else {
                inputs.push(TypedInput {
                    place,
                    kind: InputKind::Owned,
                    shape: context
                        .ownership_shape(ty, Default::default())
                        .map_err(|e| type_context_error(e, word.span))?,
                });
            }
            Some(place)
        } else {
            None
        };
        stack.push(OwnershipAtom {
            scalar: place.is_none().then_some(index as u64),
            ty,
            place,
            named: false,
        });
    }
    // The checkpoint is authenticated by a complete abstract kernel proof.
    // Its synthetic descriptors carry no source witness or execution authority.
    let seed = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations: inputs
                .iter()
                .map(|i| Op::Drop { place: i.place })
                .chain(variant_inputs.iter().map(|i| Op::Drop { place: i.place }))
                .collect(),
            terminator: Terminator::Return,
        }],
    };
    let resource_limits = crate::ownership::VerificationLimits::default();
    let (_, mut checkpoints) = crate::ownership::verify_with_variant_checkpoints_and_contracts(
        &seed,
        &inputs,
        &variant_inputs,
        &resource_limits,
        &BTreeSet::from([(BlockId(0), 0)]),
        budget,
        &BTreeMap::new(),
        &[],
        &[],
        &BTreeMap::new(),
    )
    .map_err(|e| Diagnostic::new(e.code, e.message, word.span))?;
    let owned_budget = std::mem::replace(budget, crate::ownership::CursorBudget::new(0, 0, 0));
    let mut verifier = TemplateOwnership {
        source,
        context,
        constructors,
        ground_types: &abstraction.ground_types,
        contracts: &abstraction.contracts,
        cursor: checkpoints.remove(&(BlockId(0), 0)).unwrap(),
        budget: owned_budget,
        limits: resource_limits,
        next_place,
        next_scalar: word.inputs.len() as u64,
        next_event: 0,
        next_loan: 0,
        next_region: 1,
        region: Region(0),
        steps: 0,
        source_limits: limits,
    };
    let dead = verifier.block(&word.body, &mut stack, BTreeMap::new(), 0, false)?;
    for value in stack {
        if let Some(place) = value.place {
            if dead {
                verifier.op(Op::DropIfLive { place }, word.span)?;
            } else {
                let moved = verifier.move_value(value, word.span)?;
                verifier.op(
                    Op::TransferOut {
                        place: moved.place.unwrap(),
                    },
                    word.span,
                )?;
            }
        }
    }
    verifier
        .cursor
        .verify_exit(BlockId(0), &mut verifier.budget)
        .map_err(|e| Diagnostic::new(e.code, e.message, word.span))?;
    *budget = verifier.budget;
    Ok(())
}

pub fn is_builtin(name: &str) -> bool {
    Primitive::parse(name).is_some()
}
pub(crate) fn reserved_in_profile(name: &str, profile: LanguageProfile) -> bool {
    reserved(name)
        || profile.is_cpu()
            && (crate::parser::cpu_instruction_name(name)
                || matches!(
                    name,
                    "Task"
                        | "TaskSpawn"
                        | "TaskOutcome"
                        | "TaskError"
                        | "Sender"
                        | "Receiver"
                        | "ChannelSend"
                        | "ChannelReceive"
                        | "Atomic"
                        | "ThreadAtomic"
                        | "scope.process"
                        | "scope.thread"
                        | "order.relaxed"
                        | "order.acquire"
                        | "order.release"
                        | "order.acq_rel"
                        | "order.seq_cst"
                ))
        || ((profile.is_active_variants() || profile.is_cpu())
            && matches!(name, "enum" | "enum.new" | "enum.match"))
        || ((profile.is_text_views() || profile.is_cpu())
            && matches!(name, "text.slice.with" | "bytes.slice.with"))
        || ((profile.is_text_bytes() || profile.is_cpu())
            && (name == "Text"
                || name == "Bytes"
                || crate::octets::Operation::parse(name).is_some()))
        || (profile.is_experimental() && name == "trap")
        || ((profile.is_returned_loans() || profile.is_cpu()) && name == "field.borrow")
        || ((profile.is_data() || profile.is_cpu())
            && matches!(
                name,
                "record"
                    | "record.new"
                    | "field.get"
                    | "field.with"
                    | "field.take"
                    | "field.init"
                    | "field.replace"
            ))
        || (matches!(
            profile,
            LanguageProfile::AnnotatedGenericsExperiment0
                | LanguageProfile::DataTypesExperiment0
                | crate::check::LanguageProfile::ActiveVariantsExperiment0
                | crate::check::LanguageProfile::TextVariantsExperiment0
                | LanguageProfile::TextBytesExperiment0
                | LanguageProfile::TextViewsExperiment0
                | LanguageProfile::TextViewsVariantsExperiment0
                | LanguageProfile::ReturnedLoansExperiment0
        ) && matches!(
            name,
            "generic" | "where" | "generic.call" | "Copy" | "Numeric" | "Integer"
        ))
}

pub(crate) fn reserved(name: &str) -> bool {
    is_builtin(name)
        || matches!(
            name,
            "fn" | "word"
                | "extern"
                | "unsafe.call"
                | "if"
                | "else"
                | "while"
                | "let"
                | "true"
                | "false"
                | "i32"
                | "i64"
                | "f32"
                | "f64"
                | "bool"
                | "in"
                | "inout"
                | "take"
        )
}

fn validate_name(name: &str, span: Span) -> Result<(), Diagnostic> {
    if crate::parser::valid_identifier(name) {
        Ok(())
    } else {
        Err(Diagnostic::new(
            "E0209",
            "constructed AST contains an invalid identifier",
            span,
        ))
    }
}

fn primitive(
    name: &str,
    stack: &mut Row,
    solver: &mut Solver,
    span: Span,
) -> Result<(), Diagnostic> {
    let exact = |solver: &mut Solver, t: Ty, expected: Type| {
        solver.unify_type(t, solver.concrete(expected, span)?, span)
    };
    let op = Primitive::parse(name)
        .ok_or_else(|| Diagnostic::new("E0203", format!("unknown word or binding {name}"), span))?;
    use Primitive::*;
    match op {
        Dup => {
            let a = solver.pop(stack, span)?;
            solver.require_copy(a, "dup requires a Copy value", span)?;
            *stack = solver.push(*stack, a, span)?;
            *stack = solver.push(*stack, a, span)?;
        }
        Drop | Print | Println => {
            let a = solver.pop(stack, span)?;
            if op != Drop {
                solver.require(a, SCALAR, "buffer printing is not implemented", span)?;
            }
        }
        Swap | Over => {
            let b = solver.pop(stack, span)?;
            let a = solver.pop(stack, span)?;
            if op == Swap {
                *stack = solver.push(*stack, b, span)?;
                *stack = solver.push(*stack, a, span)?;
            } else {
                solver.require_copy(a, "over requires a Copy value", span)?;
                for t in [a, b, a] {
                    *stack = solver.push(*stack, t, span)?;
                }
            }
        }
        Rot => {
            let c = solver.pop(stack, span)?;
            let b = solver.pop(stack, span)?;
            let a = solver.pop(stack, span)?;
            for t in [b, c, a] {
                *stack = solver.push(*stack, t, span)?;
            }
        }
        Not | And | Or => {
            let a = solver.pop(stack, span)?;
            exact(solver, a, Type::Bool)?;
            if op != Not {
                let b = solver.pop(stack, span)?;
                exact(solver, b, Type::Bool)?;
            }
            *stack = solver.push(*stack, solver.concrete(Type::Bool, span)?, span)?;
        }
        Neg | CastI32 | CastI64 | CastF32 | CastF64 => {
            let a = solver.pop(stack, span)?;
            solver.require(a, NUMERIC, "numeric operand required", span)?;
            let result = match op {
                CastI32 => solver.concrete(Type::I32, span)?,
                CastI64 => solver.concrete(Type::I64, span)?,
                CastF32 => solver.concrete(Type::F32, span)?,
                CastF64 => solver.concrete(Type::F64, span)?,
                _ => a,
            };
            *stack = solver.push(*stack, result, span)?;
        }
        BufferNew => {
            let t = solver.pop(stack, span)?;
            exact(solver, t, Type::I64)?;
            *stack = solver.push(*stack, solver.concrete(Type::BufferI64, span)?, span)?;
        }
        BufferLen | BufferGet | BufferSet | BufferDrop => {
            if op == BufferSet {
                let t = solver.pop(stack, span)?;
                exact(solver, t, Type::I64)?;
            }
            if matches!(op, BufferGet | BufferSet) {
                let t = solver.pop(stack, span)?;
                exact(solver, t, Type::I64)?;
            }
            let t = solver.pop(stack, span)?;
            exact(solver, t, Type::BufferI64)?;
            if matches!(op, BufferLen | BufferGet) {
                *stack = solver.push(*stack, solver.concrete(Type::I64, span)?, span)?;
            }
        }
        Add | Sub | Mul | Div | Rem | Shl | Shr | BitAnd | BitOr | BitXor | Eq | Ne | Lt | Le
        | Gt | Ge => {
            let b = solver.pop(stack, span)?;
            let a = solver.pop(stack, span)?;
            solver.unify_type(a, b, span)?;
            let equality = matches!(op, Eq | Ne);
            let integer = matches!(op, Rem | Shl | Shr | BitAnd | BitOr | BitXor);
            solver.require(
                a,
                if integer {
                    INTEGER
                } else if equality {
                    SCALAR
                } else {
                    NUMERIC
                },
                &format!("{name} requires compatible scalar operands"),
                span,
            )?;
            let result = if equality || matches!(op, Lt | Le | Gt | Ge) {
                solver.concrete(Type::Bool, span)?
            } else {
                a
            };
            *stack = solver.push(*stack, result, span)?;
        }
    }
    Ok(())
}

/// Concrete adapter used by effect analysis; only the at-most-three required
/// operands enter the same primitive constraint engine. The caller prefix is
/// neither traversed nor copied.
pub(crate) fn builtin_with_context(
    name: &str,
    stack: &mut Vec<InterfaceSort>,
    span: Span,
    context: &crate::type_context::TypeContext,
    shared: bool,
) -> Result<(), Diagnostic> {
    let required = Primitive::parse(name)
        .ok_or_else(|| Diagnostic::new("E0203", format!("unknown word or binding {name}"), span))?
        .transfer()
        .inputs as usize;
    let start = stack.len().saturating_sub(required);
    let mut solver = if shared {
        Solver::with_shared_context(&Limits::default(), context)?
    } else {
        Solver::with_context(&Limits::default(), context, true)?
    };
    let mut row = solver.row_from_sorts(&stack[start..], span)?;
    primitive(name, &mut row, &mut solver, span)?;
    let (_, values) = solver.split(row, span)?;
    let values: Result<Vec<_>, _> = values
        .into_iter()
        .map(|t| solver.resolve_sort(t, span))
        .collect();
    stack.truncate(start);
    stack.extend(values?);
    Ok(())
}

#[cfg(test)]
mod dead_loop_typing_tests {
    use super::*;

    #[test]
    fn balanced_dead_loop_branch_joins_preserve_condition_body_and_carried_owner() {
        for source in [
            "fn main() effects [trap] {trap while {false} {true if {} else {}}}",
            "fn main() effects [trap] {trap while {true if {false} else {false}} {}}",
            "fn main() effects [trap] {trap 1 buffer.new while {true if {false} else {false}} {} buffer.drop}",
        ] {
            crate::compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::RowEffectsExperiment0,
            )
            .unwrap_or_else(|error| panic!("{source}: {error}"));
        }
    }

    #[test]
    fn an_unreachable_context_does_not_erase_a_continuing_loop_stack_invariant() {
        let source = "fn main() effects [trap] {trap 1 while {dup 0 >} {true}}";
        let error = crate::compile_with_profile(
            source,
            &Limits::default(),
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.code, "E0208", "{error}");
    }
}
