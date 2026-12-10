//! Authenticated, bounded standalone source-type compilation.
//!
//! This witness grants metadata origin only. It is not a checked program,
//! an ownership certificate, or permission to execute a shared descriptor.
use crate::ast::{Type, TypeConstraint, TypeExpr};
use crate::constructors::{
    ApplicationTarget, Catalogue, ConstructorDeclaration, GroundInstance, Intrinsic,
};
use crate::type_context::{
    Capabilities, Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits,
    TypeDefinition, TypeId, Variant,
};
use crate::{Diagnostic, Limits, Span};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub struct SourceTypeLimits {
    pub source: Limits,
    pub types: TypeContextLimits,
}

/// Immutable source-origin evidence, deliberately separate from CheckedProgram.
#[derive(Debug)]
pub struct SourceTypes {
    source: String,
    digest: [u8; 32],
    catalogue: Catalogue,
    context: TypeContext,
    roots: Vec<TypeId>,
    cpu_source: bool,
}
impl SourceTypes {
    /// CPU metadata origin is distinct from executable sharing or carrier authority.
    pub(crate) fn is_cpu_source(&self) -> bool {
        self.cpu_source
    }

    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn source_digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn declarations(&self) -> &[ConstructorDeclaration] {
        &self.catalogue.declarations
    }
    pub fn context(&self) -> &TypeContext {
        &self.context
    }
    pub fn roots(&self) -> &[TypeId] {
        &self.roots
    }

    /// Authenticate a requested root, not an arbitrary raw or foreign type.
    pub fn declaration_origins(
        &self,
        root: &TypeId,
    ) -> Result<&[ConstructorDeclaration], Diagnostic> {
        self.context.type_definition(root).map_err(context_error)?;
        if !self.roots.contains(root) {
            return Err(error(
                "type is not an authenticated requested source root",
                Span::default(),
            ));
        }
        Ok(self.declarations())
    }

    /// One existing carrier adaptation arena; obtain children from this result.
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    pub fn carrier(
        &self,
        root: &TypeId,
        limits: crate::shared_payload_adapter::AdapterLimits,
    ) -> Result<crate::shared_payload::PayloadType, crate::shared_payload_adapter::AdapterError>
    {
        let limits = self.carrier_limits(std::slice::from_ref(root), limits)?;
        crate::shared_payload_adapter::adapt(&self.context, root, limits)
    }

    /// Adapt requested roots together so independently named payloads compose.
    /// Order and repetitions are preserved within one retained carrier arena.
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    pub fn carriers(
        &self,
        roots: &[TypeId],
        limits: crate::shared_payload_adapter::AdapterLimits,
    ) -> Result<Vec<crate::shared_payload::PayloadType>, crate::shared_payload_adapter::AdapterError>
    {
        let limits = self.carrier_limits(roots, limits)?;
        crate::shared_payload_adapter::adapt_many(&self.context, roots, limits)
    }

    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    fn carrier_limits(
        &self,
        roots: &[TypeId],
        mut limits: crate::shared_payload_adapter::AdapterLimits,
    ) -> Result<
        crate::shared_payload_adapter::AdapterLimits,
        crate::shared_payload_adapter::AdapterError,
    > {
        use crate::shared_payload::SchemaError;
        if self.is_cpu_source() {
            return Err(crate::shared_payload_adapter::AdapterError::CpuSourceContract);
        }
        if roots.len() > 4096 {
            return Err(SchemaError::Nodes.into());
        }
        // Charge the complete worst-case membership scan before performing it.
        // This needs no new source-witness index or primitive-path allocation.
        let work = self
            .roots
            .len()
            .checked_add(1)
            .and_then(|available| roots.len().checked_mul(available))
            .ok_or(SchemaError::Overflow)?;
        limits.max_work = limits.max_work.checked_sub(work).ok_or(SchemaError::Work)?;
        for root in roots {
            self.context.type_definition(root)?;
            if !self.roots.contains(root) {
                return Err(crate::type_context::TypeContextError::ForeignTypeId.into());
            }
        }
        Ok(limits)
    }
}

/// Private proof that requested roots belong to this source invocation.
/// It authenticates type origin, not KIR function source or resource behavior.
pub(crate) struct SharedAffineAuthority<'a> {
    source: &'a SourceTypes,
    roots: &'a [TypeId],
    contracts: BTreeMap<Type, crate::type_context::OwnershipAlternatives>,
    unions: BTreeMap<Type, crate::type_context::UnionOwnershipShape>,
    payload_projections: BTreeMap<Type, crate::type_context::SharedPayloadProjection>,
    result_projections:
        std::cell::RefCell<BTreeMap<(usize, usize), crate::type_context::SourceLoanProjection>>,
    shape_limits: crate::type_context::OwnershipShapeLimits,
    metadata_bytes: std::cell::Cell<usize>,
    work: std::cell::Cell<usize>,
    max_metadata_bytes: usize,
    max_work: usize,
}
impl<'a> SharedAffineAuthority<'a> {
    pub(crate) fn new(
        source: &'a SourceTypes,
        roots: &'a [TypeId],
        limits: &crate::kir::VerificationLimits,
    ) -> Result<Self, Diagnostic> {
        if source.is_cpu_source() || source.context().has_numeric_cells() {
            return Err(error(
                "CPU source requires its separate source-bound data authority",
                Span::default(),
            ));
        }
        Self::new_data(source, roots, limits)
    }

    /// Reuse mathematical data shapes only after exact CPU source authority.
    /// This does not prepare an old shared carrier, schema or executable image.
    pub(crate) fn new_cpu_data(
        source: &'a SourceTypes,
        roots: &'a [TypeId],
        limits: &crate::kir::VerificationLimits,
        authority: &crate::check::CpuSourceAuthority<'_>,
    ) -> Result<Self, Diagnostic> {
        if !source.is_cpu_source()
            || !authority.source().profile.is_cpu()
            || !std::ptr::eq(source, authority.source_types())
            || !source
                .context()
                .matches_raw_table(&authority.program().types)
        {
            return Err(error(
                "CPU data shapes require the exact source-bound CPU authority",
                Span::default(),
            ));
        }
        Self::new_data(source, roots, limits)
    }

    fn new_data(
        source: &'a SourceTypes,
        roots: &'a [TypeId],
        limits: &crate::kir::VerificationLimits,
    ) -> Result<Self, Diagnostic> {
        if roots.len() > limits.max_values.min(4096)
            || source.context.len() > limits.max_values.min(4096)
        {
            return Err(limit("affine root/type count"));
        }
        // The certificate retains the caller's complete selected-root list,
        // including repetitions, rather than only the distinct shape keys.
        let root_bytes = roots
            .len()
            .checked_mul(std::mem::size_of::<TypeId>())
            .ok_or_else(exhausted)?;
        let mut bytes = source
            .context
            .len()
            .checked_mul(256)
            .and_then(|bytes| bytes.checked_add(root_bytes))
            .ok_or_else(exhausted)?;
        if bytes > limits.max_metadata_bytes.min(1_048_576) {
            return Err(limit("affine root metadata"));
        }
        let max_work = limits.max_steps.min(1_000_000);
        let max_bytes = limits.max_metadata_bytes.min(1_048_576);
        let mut work = 0usize;
        let mut allowed = BTreeSet::new();
        let mut pending = Vec::new();
        // Primitive admission is unchanged. Retain their charged contracts too,
        // so Copy sharing never derives a fresh descriptor at each instruction.
        Budget::add(
            &mut work,
            source.context.len(),
            max_work,
            "affine primitive work",
        )?;
        for index in 0..source.context.len() {
            let ty = source.context.ground_type(index).map_err(context_error)?;
            if !matches!(ty, Type::Defined(_)) && allowed.insert(ty) {
                pending.push(ty);
            }
        }
        for root in roots {
            Budget::add(
                &mut work,
                source.roots.len().saturating_add(1),
                max_work,
                "affine root work",
            )?;
            source.declaration_origins(root)?;
            let ty = source.context.ground_type_of(root).map_err(context_error)?;
            if allowed.insert(ty) {
                pending.push(ty);
            }
        }
        let shape_limits = crate::type_context::OwnershipShapeLimits {
            max_nodes: limits.max_values.min(4096),
            max_edges: limits.max_values.min(65_536),
            max_depth: 256,
            max_leaves: limits.max_values.min(4096),
        };
        let mut contracts = BTreeMap::new();
        let mut unions = BTreeMap::new();
        while let Some(ty) = pending.pop() {
            let definition = source.context.definition_of(ty).map_err(context_error)?;
            let is_union = matches!(
                definition,
                TypeDefinition::TaggedUnion { .. }
                    | TypeDefinition::LocalUpgrade { .. }
                    | TypeDefinition::AtomicUpgrade { .. }
                    | TypeDefinition::LocalUnwrap { .. }
                    | TypeDefinition::AtomicUnwrap { .. }
            );
            // Charge both tree entries before derivation or retention. The
            // context-sized base above covers the traversal set and frontier.
            let entry_bytes = std::mem::size_of::<Type>()
                + std::mem::size_of::<crate::type_context::OwnershipAlternatives>()
                + 64
                + if is_union {
                    std::mem::size_of::<Type>()
                        + std::mem::size_of::<crate::type_context::UnionOwnershipShape>()
                        + 64
                } else {
                    0
                };
            Budget::add(
                &mut bytes,
                entry_bytes,
                max_bytes,
                "affine contract metadata",
            )?;
            Budget::add(&mut work, 1, max_work, "affine contract work")?;
            let contract: crate::type_context::OwnershipAlternatives = if is_union {
                let union = source
                    .context
                    .affine_union_shape_budgeted(
                        ty,
                        shape_limits,
                        max_bytes.saturating_sub(bytes),
                        max_work.saturating_sub(work),
                    )
                    .map_err(context_error)?;
                let contract = union.clone().into();
                unions.insert(ty, union);
                contract
            } else {
                source
                    .context
                    .affine_ownership_alternatives_budgeted(
                        ty,
                        shape_limits,
                        max_bytes.saturating_sub(bytes),
                        max_work.saturating_sub(work),
                    )
                    .map_err(context_error)?
            };
            let (metadata, operations) = contract.derivation_cost();
            Budget::add(&mut bytes, metadata, max_bytes, "affine contract metadata")?;
            Budget::add(&mut work, operations, max_work, "affine contract work")?;
            contracts.insert(ty, contract);

            // Only authenticated by-value edges grant child identities. Opaque
            // shared/weak handles never grant access to their payload metadata.
            if let TypeDefinition::TaggedUnion { variants, .. } = definition {
                // Charge empty arms too, before scanning any variant row.
                Budget::add(&mut work, variants.len(), max_work, "affine variant work")?;
            }
            let mut admit_fields = |fields: &[Field]| -> Result<(), Diagnostic> {
                Budget::add(&mut work, fields.len(), max_work, "affine field work")?;
                for field in fields {
                    let child = source
                        .context
                        .ground_type(field.ty)
                        .map_err(context_error)?;
                    if allowed.insert(child) {
                        pending.push(child);
                    }
                }
                Ok(())
            };
            match definition {
                TypeDefinition::Record { fields, .. } => admit_fields(fields)?,
                TypeDefinition::TaggedUnion { variants, .. } => {
                    for variant in variants {
                        admit_fields(&variant.fields)?;
                    }
                }
                _ => {}
            }
            let arms = match definition {
                TypeDefinition::LocalUpgrade { .. } | TypeDefinition::AtomicUpgrade { .. } => 1,
                TypeDefinition::LocalUnwrap { .. } | TypeDefinition::AtomicUnwrap { .. } => 2,
                _ => 0,
            };
            Budget::add(&mut work, arms, max_work, "affine outcome field work")?;
            for variant in 0..arms {
                let child = unions[&ty].payload_type(variant).ok_or_else(|| {
                    error(
                        "intrinsic outcome has no authenticated payload",
                        Span::default(),
                    )
                })?;
                if allowed.insert(child) {
                    pending.push(child);
                }
            }
        }
        // A payload view does not authorize its opaque type for general owning
        // operations. Nominal payloads must also be authenticated requested
        // roots or by-value fields; primitive contracts are already present.
        let mut payload_projections = BTreeMap::new();
        for (ty, handle_contract) in &contracts {
            Budget::add(&mut work, 1, max_work, "payload projection cache work")?;
            let definition = source.context.definition_of(*ty).map_err(context_error)?;
            let payload_index = match definition {
                TypeDefinition::LocalShared { payload }
                | TypeDefinition::AtomicShared { payload } => *payload,
                _ => continue,
            };
            let payload_type = source
                .context
                .ground_type(payload_index)
                .map_err(context_error)?;
            let Some(payload) = contracts.get(&payload_type) else {
                continue;
            };
            if payload.capabilities().copy {
                continue;
            }
            let (wrapper_bytes, validation_work) =
                crate::type_context::SharedPayloadProjection::FROM_CONTRACTS_COST;
            Budget::add(
                &mut bytes,
                wrapper_bytes
                    .checked_add(std::mem::size_of::<Type>() + 64)
                    .ok_or_else(exhausted)?,
                max_bytes,
                "payload projection cache metadata",
            )?;
            Budget::add(
                &mut work,
                validation_work,
                max_work,
                "payload projection cache work",
            )?;
            let handle = handle_contract
                .single()
                .ok_or_else(|| error("shared handle requires one sealed leaf", Span::default()))?;
            let projection = crate::type_context::SharedPayloadProjection::from_contracts(
                handle.clone(),
                payload.clone(),
            )
            .map_err(context_error)?;
            payload_projections.insert(*ty, projection);
        }
        Ok(Self {
            source,
            roots,
            contracts,
            unions,
            payload_projections,
            result_projections: std::cell::RefCell::new(BTreeMap::new()),
            shape_limits,
            metadata_bytes: std::cell::Cell::new(bytes),
            work: std::cell::Cell::new(work),
            max_metadata_bytes: max_bytes,
            max_work,
        })
    }
    pub(crate) fn context(&self) -> &TypeContext {
        self.source.context()
    }
    pub(crate) fn roots(&self) -> &[TypeId] {
        self.roots
    }
    pub(crate) fn source_digest(&self) -> [u8; 32] {
        self.source.source_digest()
    }
    pub(crate) fn shape(
        &self,
        ty: Type,
    ) -> Result<&crate::type_context::OwnershipShape, Diagnostic> {
        self.ownership_contract(ty)?
            .single()
            .filter(|shape| shape.variant_count().is_none())
            .ok_or_else(|| {
                error(
                    "KIR type requires a full selected ownership contract",
                    Span::default(),
                )
            })
    }
    pub(crate) fn ownership_contract(
        &self,
        ty: Type,
    ) -> Result<&crate::type_context::OwnershipAlternatives, Diagnostic> {
        self.contracts.get(&ty).ok_or_else(|| {
            error(
                "KIR type is not an authenticated requested root or by-value field",
                Span::default(),
            )
        })
    }
    pub(crate) fn union_shape(
        &self,
        ty: Type,
    ) -> Result<&crate::type_context::UnionOwnershipShape, Diagnostic> {
        self.unions.get(&ty).ok_or_else(|| {
            error(
                "KIR union is not an authenticated requested root or by-value field",
                Span::default(),
            )
        })
    }
    pub(crate) fn payload_projection(
        &self,
        ty: Type,
    ) -> Option<&crate::type_context::SharedPayloadProjection> {
        self.payload_projections.get(&ty)
    }
    pub(crate) fn authenticate_result_projection(
        &self,
        function: usize,
        result: usize,
        input: Type,
        path: &[crate::ast::LoanPathStep],
    ) -> Result<crate::type_context::SourceLoanProjection, Diagnostic> {
        let mut bytes = self.metadata_bytes.get();
        let mut work = self.work.get();
        Budget::add(
            &mut bytes,
            std::mem::size_of::<(usize, usize)>()
                + std::mem::size_of::<crate::type_context::SourceLoanProjection>()
                + 64,
            self.max_metadata_bytes,
            "returned projection cache metadata",
        )?;
        Budget::add(
            &mut work,
            1,
            self.max_work,
            "returned projection cache work",
        )?;
        let projection = self
            .context()
            .source_loan_projection_from_contracts(
                input,
                path,
                &self.contracts,
                &self.payload_projections,
                self.shape_limits,
                (
                    self.max_metadata_bytes.saturating_sub(bytes),
                    self.max_work.saturating_sub(work),
                ),
            )
            .map_err(context_error)?;
        let (metadata, operations) = projection.derivation_cost();
        Budget::add(
            &mut bytes,
            metadata,
            self.max_metadata_bytes,
            "returned projection metadata",
        )?;
        Budget::add(
            &mut work,
            operations,
            self.max_work,
            "returned projection work",
        )?;
        self.result_projections
            .borrow_mut()
            .insert((function, result), projection.clone());
        self.metadata_bytes.set(bytes);
        self.work.set(work);
        Ok(projection)
    }
    pub(crate) fn result_projection(
        &self,
        function: usize,
        result: usize,
    ) -> Result<crate::type_context::SourceLoanProjection, Diagnostic> {
        self.result_projections
            .borrow()
            .get(&(function, result))
            .cloned()
            .ok_or_else(|| {
                error(
                    "result lacks authenticated source projection",
                    Span::default(),
                )
            })
    }
    pub(crate) fn validate_type(&self, ty: Type) -> Result<(), Diagnostic> {
        self.ownership_contract(ty).map(|_| ())
    }
    pub(crate) fn outcome_shape(
        &self,
        ty: Type,
    ) -> Result<&crate::type_context::UnionOwnershipShape, Diagnostic> {
        let union = self.union_shape(ty)?;
        union.shared_outcome().ok_or_else(|| {
            error(
                "KIR outcome is not an authenticated intrinsic root",
                Span::default(),
            )
        })?;
        Ok(union)
    }
}
fn error(message: &str, span: Span) -> Diagnostic {
    Diagnostic::new("ST001", message, span)
}
fn limit(resource: &str) -> Diagnostic {
    Diagnostic::new(
        "ST900",
        format!("source-type {resource} limit exceeded"),
        Span::default(),
    )
}
fn exhausted() -> Diagnostic {
    limit("arithmetic")
}
fn context_error(error: crate::type_context::TypeContextError) -> Diagnostic {
    crate::check::type_context_error(error, Span::default())
}

struct Budget {
    work: usize,
    bytes: usize,
    edges: usize,
    max_work: usize,
    max_bytes: usize,
    max_edges: usize,
    max_types: usize,
    max_depth: usize,
}
impl Budget {
    fn new(limits: &SourceTypeLimits) -> Result<Self, Diagnostic> {
        let hard = TypeContextLimits::default();
        if limits.source.max_steps == 0
            || limits.types.max_work == 0
            || limits.types.max_metadata_bytes == 0
            || limits.source.max_depth == 0
        {
            return Err(limit("configured zero work, metadata or depth"));
        }
        Ok(Self {
            work: 0,
            bytes: 0,
            edges: 0,
            max_work: limits
                .source
                .max_steps
                .min(limits.types.max_work)
                .min(hard.max_work),
            max_bytes: limits.types.max_metadata_bytes.min(hard.max_metadata_bytes),
            max_edges: limits.types.max_edges.min(hard.max_edges),
            max_types: limits.types.max_types.min(hard.max_types),
            max_depth: limits
                .source
                .max_depth
                .min(crate::generics::GenericLimits::default().max_depth),
        })
    }
    fn add(value: &mut usize, amount: usize, cap: usize, resource: &str) -> Result<(), Diagnostic> {
        *value = value
            .checked_add(amount)
            .filter(|n| *n <= cap)
            .ok_or_else(|| limit(resource))?;
        Ok(())
    }
    fn work(&mut self, count: usize) -> Result<(), Diagnostic> {
        Self::add(&mut self.work, count, self.max_work, "work")
    }
    fn bytes(&mut self, count: usize) -> Result<(), Diagnostic> {
        Self::add(&mut self.bytes, count, self.max_bytes, "metadata bytes")
    }
    fn edges(&mut self, count: usize) -> Result<(), Diagnostic> {
        Self::add(&mut self.edges, count, self.max_edges, "descriptor edges")?;
        self.work(count)?;
        self.bytes(count.checked_mul(32).ok_or_else(exhausted)?)
    }
    fn array(&mut self, count: usize, size: usize) -> Result<(), Diagnostic> {
        self.bytes(count.checked_mul(size).ok_or_else(exhausted)?)
    }
    fn validator_limits(&self) -> TypeContextLimits {
        TypeContextLimits {
            max_types: self.max_types,
            max_edges: self.max_edges,
            max_metadata_bytes: self.max_bytes.saturating_sub(self.bytes),
            max_work: self.max_work.saturating_sub(self.work),
        }
    }
}

/// Compile actual Khan record/enum declarations and explicitly requested roots.
/// Imports, words, functions and operation bodies reject in this standalone API.
/// All source and root bytes/tokens/work share one budget. No partial cache survives.
/// Elaborate executable source with the same bounded graph builder used by
/// standalone metadata. Existing descriptor ordinals never change.
pub(crate) fn ground_executable(
    catalogue: &mut Catalogue,
    expression: TypeExpr,
    arguments: Option<&[Type]>,
    table: &mut RawTypeTable,
    limits: &Limits,
) -> Result<Type, Diagnostic> {
    catalogue.admit(
        0,
        table
            .types
            .len()
            .saturating_add(arguments.map_or(0, <[Type]>::len)),
        limits,
        Span::default(),
    )?;
    let mut budget = Budget::new(&SourceTypeLimits {
        source: limits.clone(),
        types: TypeContextLimits::default(),
    })?;
    let arguments = arguments.unwrap_or(&[]);
    if arguments.len() > 8 {
        return Err(limit("ground parameter count"));
    }
    let mut builder = seeded_builder(catalogue, table, &mut budget)?;
    let mut parameters = [0; 8];
    for (slot, ty) in parameters.iter_mut().zip(arguments) {
        *slot = index(*ty);
        if *slot >= table.types.len() {
            return Err(error("invalid ground parameter", Span::default()));
        }
    }
    let result = builder.expression(expression, &parameters[..arguments.len()], 0)?;
    builder.complete()?;
    let Builder {
        table: completed,
        instances,
        ..
    } = builder;
    catalogue.admit(0, budget.work, limits, Span::default())?;
    *table = completed;
    catalogue.instances = instances;
    Ok(ground(result))
}

fn seeded_builder<'a, 'b>(
    catalogue: &'a Catalogue,
    table: &RawTypeTable,
    budget: &'b mut Budget,
) -> Result<Builder<'a, 'b>, Diagnostic> {
    budget.array(table.types.len(), 256)?;
    // Executable elaboration can contain incomplete nominal shells. Admit all
    // nested bytes without interpreting those shells or cloning their storage.
    budget.work(table.types.len())?;
    for definition in &table.types {
        let identity = match definition {
            TypeDefinition::Record { identity, fields } => {
                admit_raw_fields(fields, budget)?;
                Some(identity)
            }
            TypeDefinition::TaggedUnion { identity, variants } => {
                budget.array(variants.len(), std::mem::size_of::<Variant>())?;
                budget.work(variants.len())?;
                for variant in variants {
                    budget.bytes(variant.name.len())?;
                    budget.work(variant.name.len())?;
                    admit_raw_fields(&variant.fields, budget)?;
                }
                Some(identity)
            }
            _ => None,
        };
        if let Some(identity) = identity {
            budget.bytes(identity.declaration.len())?;
            budget.work(identity.declaration.len())?;
            budget.array(identity.arguments.len(), std::mem::size_of::<usize>())?;
            budget.work(identity.arguments.len())?;
        }
    }
    budget.array(catalogue.instances.len(), 256)?;
    let mut builder = Builder::new(catalogue, budget)?;
    builder.table = table.clone();
    builder.depths = vec![0; table.types.len()];
    for (at, definition) in table.types.iter().enumerate() {
        let pair = match definition {
            TypeDefinition::LocalShared { payload } => Some((Intrinsic::LocalShared, *payload)),
            TypeDefinition::LocalWeak { payload } => Some((Intrinsic::LocalWeak, *payload)),
            TypeDefinition::AtomicShared { payload } => Some((Intrinsic::AtomicShared, *payload)),
            TypeDefinition::AtomicWeak { payload } => Some((Intrinsic::AtomicWeak, *payload)),
            TypeDefinition::LocalUpgrade { payload } => Some((Intrinsic::LocalUpgrade, *payload)),
            TypeDefinition::AtomicUpgrade { payload } => Some((Intrinsic::AtomicUpgrade, *payload)),
            TypeDefinition::LocalUnwrap { payload } => Some((Intrinsic::LocalUnwrap, *payload)),
            TypeDefinition::AtomicUnwrap { payload } => Some((Intrinsic::AtomicUnwrap, *payload)),
            TypeDefinition::ProcessAtomic { scalar } => Some((Intrinsic::Atomic, index(*scalar))),
            TypeDefinition::ThreadAtomic { scalar } => {
                Some((Intrinsic::ThreadAtomic, index(*scalar)))
            }
            _ => None,
        };
        if let Some(pair) = pair
            && builder.families.insert(pair, at).is_some()
        {
            return Err(error("duplicate intrinsic descriptor", Span::default()));
        }
    }
    for instance in &catalogue.instances {
        if instance.arguments.len() > 8
            || instance.constructor >= catalogue.declarations.len()
            || index(instance.ty) >= table.types.len()
            || instance
                .arguments
                .iter()
                .any(|ty| index(*ty) >= table.types.len())
        {
            return Err(error("invalid source instance", Span::default()));
        }
        let mut args = [0usize; 8];
        for (slot, ty) in args.iter_mut().zip(&instance.arguments) {
            *slot = index(*ty);
        }
        let key = (instance.constructor, instance.arguments.len() as u8, args);
        if builder.nominals.insert(key, index(instance.ty)).is_some() {
            return Err(error("duplicate source instance", Span::default()));
        }
        builder.per_declaration[instance.constructor] += 1;
    }
    builder.instances = catalogue.instances.clone();
    Ok(builder)
}

fn admit_raw_fields(fields: &[Field], budget: &mut Budget) -> Result<(), Diagnostic> {
    budget.array(fields.len(), std::mem::size_of::<Field>())?;
    budget.edges(fields.len())?;
    budget.work(fields.len())?;
    for field in fields {
        budget.bytes(field.name.len())?;
        budget.work(field.name.len())?;
    }
    Ok(())
}

pub(crate) fn validate_executable_catalogue(
    catalogue: &Catalogue,
    table: &RawTypeTable,
    limits: &Limits,
) -> Result<(), Diagnostic> {
    let mut budget = Budget::new(&SourceTypeLimits {
        source: limits.clone(),
        types: TypeContextLimits::default(),
    })?;
    validate_declarations(catalogue, &mut budget)?;
    let mut builder = seeded_builder(catalogue, table, &mut budget)?;
    for instance in &catalogue.instances {
        let declaration = &catalogue.declarations[instance.constructor];
        if instance.arguments.len() != declaration.binders.len() {
            return Err(error("source instance arity mismatch", declaration.span));
        }
        let parameters = instance
            .arguments
            .iter()
            .map(|ty| index(*ty))
            .collect::<Vec<_>>();
        let definition = table
            .types
            .get(index(instance.ty))
            .ok_or_else(|| error("missing source instance", declaration.span))?;
        let (identity, fields): (_, Vec<_>) = match definition {
            TypeDefinition::Record { identity, fields } if !declaration.tagged_union => {
                (identity, fields.clone())
            }
            TypeDefinition::TaggedUnion { identity, variants } if declaration.tagged_union => {
                let mut fields = Vec::new();
                for variant in variants {
                    if variant.fields.len() != 1 || variant.fields[0].name != "payload" {
                        return Err(error("invalid source variant fields", declaration.span));
                    }
                    fields.push(Field {
                        name: variant.name.clone(),
                        ty: variant.fields[0].ty,
                    });
                }
                (identity, fields)
            }
            _ => return Err(error("source instance kind mismatch", declaration.span)),
        };
        if identity.source_digest != declaration.source_digest
            || identity.declaration != declaration.name
            || identity.arguments != parameters
            || fields.len() != declaration.fields.len()
        {
            return Err(error("source instance identity mismatch", declaration.span));
        }
        for (actual, field) in fields.iter().zip(&declaration.fields) {
            let expected = builder.expression(field.expression, &parameters, 0)?;
            if actual.name != field.name || actual.ty != expected {
                return Err(error("source field substitution mismatch", field.span));
            }
        }
    }
    builder.complete()?;
    if builder.table != *table || builder.instances != catalogue.instances {
        return Err(error("source instance closure mismatch", Span::default()));
    }
    let context =
        TypeContext::validate(table, &TypeContextLimits::default()).map_err(context_error)?;
    if context.has_numeric_cells() && !catalogue.cpu_source {
        return Err(Diagnostic::new(
            "DT001",
            "numeric atomic descriptors have no source constructor authority, including unused entries",
            Span::default(),
        ));
    }
    for instance in &catalogue.instances {
        for (argument, binder) in instance
            .arguments
            .iter()
            .zip(&catalogue.declarations[instance.constructor].binders)
        {
            if !binder
                .bounds
                .satisfied_by(context.capabilities_of(*argument).map_err(context_error)?)
            {
                return Err(error(
                    "source argument violates capability conjunction",
                    binder.span,
                ));
            }
        }
    }
    Ok(())
}

/// Only the original-source compiler calls this producer after universal
/// template validation and complete bounded elaboration.
pub(crate) fn executable_source_types(
    source: &str,
    catalogue: &Catalogue,
    table: &RawTypeTable,
    limits: &Limits,
) -> Result<SourceTypes, Diagnostic> {
    if catalogue.cpu_source {
        return Err(error(
            "CPU source cannot use the old shared metadata producer",
            Span::default(),
        ));
    }
    source_types_for_profile(source, catalogue, table, limits, false)
}

/// CPU source metadata only; the caller separately authenticates the original source
/// graph, control sorts, resource proof and all native carrier/lease obligations.
pub(crate) fn cpu_executable_source_types(
    source: &str,
    catalogue: &Catalogue,
    table: &RawTypeTable,
    limits: &Limits,
) -> Result<SourceTypes, Diagnostic> {
    if !catalogue.cpu_source || !catalogue.shared_source {
        return Err(error(
            "CPU metadata requires the exact CPU source constructor graph",
            Span::default(),
        ));
    }
    source_types_for_profile(source, catalogue, table, limits, true)
}

fn source_types_for_profile(
    source: &str,
    catalogue: &Catalogue,
    table: &RawTypeTable,
    limits: &Limits,
    cpu_source: bool,
) -> Result<SourceTypes, Diagnostic> {
    if source.len() > limits.max_source_bytes {
        return Err(limit("original source bytes"));
    }
    validate_executable_catalogue(catalogue, table, limits)?;
    let context =
        TypeContext::validate(table, &TypeContextLimits::default()).map_err(context_error)?;
    let roots = (0..table.types.len())
        .map(|at| context.type_id_of(ground(at)).map_err(context_error))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SourceTypes {
        source: source.to_owned(),
        digest: crate::digest::sha256_bytes(source.as_bytes()),
        catalogue: catalogue.clone(),
        context,
        roots,
        cpu_source,
    })
}

pub fn compile(
    source: &str,
    roots: &[&str],
    limits: &SourceTypeLimits,
) -> Result<SourceTypes, Diagnostic> {
    let mut budget = Budget::new(limits)?;
    let max_roots = limits
        .source
        .max_stack_items
        .min(crate::generics::GenericLimits::default().max_instances);
    if roots.len() > max_roots {
        return Err(limit("requested roots"));
    }
    // Bound count before visiting roots, then bound total text before lexing/copying.
    let mut bytes = source.len();
    for root in roots {
        bytes = bytes.checked_add(root.len()).ok_or_else(exhausted)?;
    }
    if bytes
        > limits
            .source
            .max_source_bytes
            .min(Limits::default().max_source_bytes)
    {
        return Err(limit("source and root bytes"));
    }
    budget.work(bytes.checked_mul(16).ok_or_else(exhausted)?)?;
    budget.array(bytes, 16)?;
    budget.array(roots.len(), 128)?;
    let token_storage = std::mem::size_of::<crate::lexer::Token>() + 512;
    let lex_limits = Limits {
        max_tokens: limits
            .source
            .max_tokens
            .min(Limits::default().max_tokens)
            .min(budget.max_bytes.saturating_sub(budget.bytes) / token_storage),
        ..limits.source.clone()
    };
    let tokens = crate::lexer::lex(source, &lex_limits)?;
    let mut token_count = tokens.len();
    if token_count > limits.source.max_tokens.min(Limits::default().max_tokens) {
        return Err(limit("source and root tokens"));
    }
    // Preflight token storage, both declaration inventories and expression
    // scratch before invoking the common parser's own metadata admission.
    budget.array(
        token_count,
        std::mem::size_of::<crate::lexer::Token>() + 512,
    )?;
    let digest = crate::digest::sha256_bytes(source.as_bytes());
    let (mut catalogue, scope) =
        crate::parser::parse_source_types(&tokens, &limits.source, digest)?;
    budget.work(catalogue.construction_work())?;
    // Re-derive origins from immutable original bytes, not supplied metadata.
    // Retain no externally supplied digest, catalogue, or raw type table as authority.
    let (rederived, _) = crate::parser::parse_source_types(&tokens, &limits.source, digest)?;
    budget.work(rederived.construction_work())?;
    if rederived != catalogue {
        return Err(error("declaration origin mismatch", Span::default()));
    }
    drop(rederived);
    drop(tokens);
    let mut expressions = Vec::with_capacity(roots.len());
    for root in roots {
        let remaining = limits
            .source
            .max_tokens
            .min(Limits::default().max_tokens)
            .saturating_sub(token_count);
        let root_limits = Limits {
            max_tokens: remaining.min(
                budget.max_bytes.saturating_sub(budget.bytes)
                    / (std::mem::size_of::<crate::lexer::Token>() + 256),
            ),
            ..limits.source.clone()
        };
        let tokens = crate::lexer::lex(root, &root_limits)?;
        token_count = token_count
            .checked_add(tokens.len())
            .ok_or_else(exhausted)?;
        budget.array(
            tokens.len(),
            std::mem::size_of::<crate::lexer::Token>() + 256,
        )?;
        expressions.push(crate::parser::parse_source_type_root(
            &tokens,
            &limits.source,
            &mut catalogue,
            &scope,
        )?);
    }
    // Validate unused declarations structurally too. i64 satisfies every
    // supported binder fact; universal implications are checked separately.
    // These are internal ground instances, never extra requested root authority.
    budget.array(catalogue.declarations.len(), 256)?;
    let mut representatives = Vec::with_capacity(catalogue.declarations.len());
    for constructor in 0..catalogue.declarations.len() {
        let declaration = &catalogue.declarations[constructor];
        representatives.push(catalogue.application(
            constructor,
            vec![TypeExpr::Ground(Type::I64); declaration.binders.len()],
            declaration.span,
            &limits.source,
        )?);
    }
    validate_declarations(&catalogue, &mut budget)?;
    let mut builder = Builder::new(&catalogue, &mut budget)?;
    for expression in representatives {
        builder.expression(expression, &[], 0)?;
    }
    let mut root_indices = Vec::with_capacity(expressions.len());
    for expression in expressions {
        root_indices.push(builder.expression(expression, &[], 0)?);
    }
    builder.complete()?;
    let Builder {
        table, instances, ..
    } = builder;
    // Charge bound queries before handing the remaining canonical/hash work to
    // the existing raw validator, which computes graph capabilities independently.
    for instance in &instances {
        budget.work(1 + instance.arguments.len())?;
    }
    let context =
        TypeContext::validate(&table, &budget.validator_limits()).map_err(context_error)?;
    for instance in &instances {
        let declaration = &catalogue.declarations[instance.constructor];
        let definition = context.definition_of(instance.ty).map_err(context_error)?;
        let identity = match definition {
            TypeDefinition::Record { identity, .. }
            | TypeDefinition::TaggedUnion { identity, .. } => identity,
            _ => {
                return Err(error(
                    "nominal source origin has no nominal descriptor",
                    declaration.span,
                ));
            }
        };
        if identity.source_digest != digest
            || identity.declaration != declaration.name
            || !identity
                .arguments
                .iter()
                .copied()
                .eq(instance.arguments.iter().copied().map(index))
        {
            return Err(error("ground nominal origin mismatch", declaration.span));
        }
        for (argument, binder) in instance.arguments.iter().zip(&declaration.binders) {
            if !binder
                .bounds
                .satisfied_by(context.capabilities_of(*argument).map_err(context_error)?)
            {
                return Err(Diagnostic::new(
                    "G002",
                    "source type argument does not satisfy every declared capability",
                    binder.span,
                ));
            }
        }
    }
    let roots = root_indices
        .into_iter()
        .map(|index| context.type_id(index).expect("validated source root"))
        .collect();
    catalogue.instances = instances;
    Ok(SourceTypes {
        source: source.to_owned(),
        digest,
        catalogue,
        context,
        roots,
        cpu_source: false,
    })
}

/// A structural capability is a conjunction of parameter facts plus a constant.
/// At most eight binders times five facts fit in one word. No per-binder Vec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Proof {
    possible: bool,
    requirements: u64,
}
impl Proof {
    const YES: Self = Self {
        possible: true,
        requirements: 0,
    };
    const NO: Self = Self {
        possible: false,
        requirements: 0,
    };
    fn and(self, other: Self) -> Self {
        if !self.possible || !other.possible {
            Self::NO
        } else {
            Self {
                possible: true,
                requirements: self.requirements | other.requirements,
            }
        }
    }
    fn implied(self, assumptions: u64) -> bool {
        self.possible && assumptions & self.requirements == self.requirements
    }
}
type Summary = [Proof; 5];
const TOP: Summary = [Proof::YES, Proof::NO, Proof::NO, Proof::YES, Proof::YES];
fn ground_summary(ty: Type) -> Summary {
    caps_summary(crate::type_context::primitive_capabilities(ty))
}
fn caps_summary(caps: Capabilities) -> Summary {
    [
        caps.copy,
        caps.numeric,
        caps.integer,
        caps.transfer,
        caps.share,
    ]
    .map(|yes| if yes { Proof::YES } else { Proof::NO })
}
fn intrinsic_summary(tag: Intrinsic, payload: Summary) -> Summary {
    if tag == Intrinsic::Atomic {
        return [Proof::NO, Proof::NO, Proof::NO, Proof::YES, Proof::YES];
    }
    if tag == Intrinsic::ThreadAtomic {
        return [Proof::NO; 5];
    }
    let remote = if tag.local() {
        Proof::NO
    } else {
        payload[3].and(payload[4])
    };
    [Proof::NO, Proof::NO, Proof::NO, remote, remote]
}
fn symbolic(
    catalogue: &Catalogue,
    expression: TypeExpr,
    arity: usize,
    summaries: &[Summary],
    budget: &mut Budget,
) -> Result<Summary, Diagnostic> {
    enum Task {
        Eval(TypeExpr, usize),
        Apply(usize, usize),
    }
    let mut tasks = vec![Task::Eval(expression, 0)];
    let mut values: Vec<Summary> = Vec::new();
    while let Some(task) = tasks.pop() {
        budget.work(1)?;
        match task {
            Task::Eval(expression, depth) => {
                if depth > budget.max_depth {
                    return Err(limit("type expression depth"));
                }
                match expression {
                    TypeExpr::Ground(Type::Defined(6 | 7)) => {
                        values.push([Proof::NO, Proof::NO, Proof::NO, Proof::YES, Proof::YES])
                    }
                    TypeExpr::Ground(Type::Defined(_)) => {
                        return Err(error("unauthenticated source ground type", Span::default()));
                    }
                    TypeExpr::Ground(ty) => values.push(ground_summary(ty)),
                    TypeExpr::Parameter(ordinal) => {
                        if ordinal as usize >= arity {
                            return Err(error(
                                "parameter is outside its declaration",
                                Span::default(),
                            ));
                        }
                        values.push(std::array::from_fn(|fact| Proof {
                            possible: true,
                            requirements: 1 << (ordinal as usize * 5 + fact),
                        }));
                    }
                    TypeExpr::Application(index) => {
                        let app = catalogue
                            .applications
                            .get(index)
                            .ok_or_else(|| error("invalid source application", Span::default()))?;
                        tasks.push(Task::Apply(index, app.arguments.len()));
                        for argument in app.arguments.iter().rev() {
                            tasks.push(Task::Eval(*argument, depth + 1));
                        }
                    }
                }
            }
            Task::Apply(index, count) => {
                let app = &catalogue.applications[index];
                let start = values
                    .len()
                    .checked_sub(count)
                    .ok_or_else(|| error("invalid source application arguments", app.span))?;
                let arguments = &values[start..];
                let result = match app.target {
                    ApplicationTarget::Intrinsic(tag) => {
                        if count != 1 {
                            return Err(error(
                                "intrinsic type requires exactly one argument",
                                app.span,
                            ));
                        }
                        intrinsic_summary(tag, arguments[0])
                    }
                    ApplicationTarget::Nominal(target) => {
                        let summary = summaries
                            .get(target)
                            .ok_or_else(|| error("unknown source nominal", app.span))?;
                        if count != catalogue.declarations[target].binders.len() {
                            return Err(error("source nominal arity mismatch", app.span));
                        }
                        let mut result = *summary;
                        for proof in &mut result {
                            let mut required = proof.requirements;
                            proof.requirements = 0;
                            while required != 0 {
                                budget.work(1)?;
                                let bit = required.trailing_zeros() as usize;
                                required &= required - 1;
                                *proof = proof.and(arguments[bit / 5][bit % 5]);
                            }
                        }
                        result
                    }
                };
                values.truncate(start);
                values.push(result);
            }
        }
    }
    values
        .pop()
        .ok_or_else(|| error("missing source type expression", Span::default()))
}

fn validate_declarations(catalogue: &Catalogue, budget: &mut Budget) -> Result<(), Diagnostic> {
    let count = catalogue.declarations.len();
    budget.array(count, 512)?;
    if count > budget.max_types
        || catalogue
            .declarations
            .iter()
            .any(|declaration| declaration.binders.len() > 8)
    {
        return Err(limit("source declaration or binder count"));
    }
    budget.array(catalogue.applications.len(), std::mem::size_of::<usize>())?;
    let mut graph = vec![BTreeSet::new(); count];
    let mut reverse = vec![Vec::new(); count];
    // Every application, even an unused one, must be an acyclic expression DAG.
    let mut depths: Vec<usize> = Vec::with_capacity(catalogue.applications.len());
    for (index, app) in catalogue.applications.iter().enumerate() {
        budget.work(1 + app.arguments.len())?;
        let arity = match app.target {
            ApplicationTarget::Nominal(target) => catalogue
                .declarations
                .get(target)
                .ok_or_else(|| error("unknown source nominal", app.span))?
                .binders
                .len(),
            ApplicationTarget::Intrinsic(_) => 1,
        };
        if arity != app.arguments.len() {
            return Err(error("source type application arity mismatch", app.span));
        }
        if let ApplicationTarget::Intrinsic(Intrinsic::Atomic | Intrinsic::ThreadAtomic) =
            app.target
        {
            if !catalogue.cpu_source {
                return Err(error(
                    "numeric atomic source types require the CPU profile",
                    app.span,
                ));
            }
            if matches!(app.arguments[0], TypeExpr::Ground(ty) if !matches!(ty, Type::I32 | Type::I64 | Type::Bool))
                || matches!(app.arguments[0], TypeExpr::Application(_))
            {
                return Err(error(
                    "numeric atomic payload must be a supported scalar",
                    app.span,
                ));
            }
        }
        let mut depth = 0;
        for argument in &app.arguments {
            if let TypeExpr::Application(child) = argument {
                if *child >= index {
                    return Err(error(
                        "source application arena is not a backward DAG",
                        app.span,
                    ));
                }
                depth = depth.max(depths[*child] + 1);
            }
        }
        if depth > budget.max_depth {
            return Err(limit("type expression depth"));
        }
        depths.push(depth);
    }
    let mut uses = Vec::new();
    for (owner, declaration) in catalogue.declarations.iter().enumerate() {
        budget.work(1 + declaration.binders.len() + declaration.fields.len())?;
        let mut visited = BTreeSet::new();
        for field in &declaration.fields {
            let mut pending = vec![field.expression];
            while let Some(expression) = pending.pop() {
                budget.work(1)?;
                match expression {
                    TypeExpr::Parameter(ordinal)
                        if ordinal as usize >= declaration.binders.len() =>
                    {
                        return Err(error(
                            "parameter is outside its declaration",
                            field.type_span,
                        ));
                    }
                    TypeExpr::Application(index) if visited.insert(index) => {
                        let app = catalogue
                            .applications
                            .get(index)
                            .ok_or_else(|| error("invalid source application", field.type_span))?;
                        if let ApplicationTarget::Nominal(target) = app.target {
                            budget.edges(1)?;
                            if graph[owner].insert(target) {
                                reverse[target].push(owner);
                            }
                            uses.push((owner, target, index));
                        }
                        pending.extend(app.arguments.iter().copied());
                    }
                    _ => {}
                }
            }
        }
    }
    // Iterative Kosaraju: no native call-stack dependence for declaration SCCs.
    let mut seen = vec![false; count];
    let mut order = Vec::with_capacity(count);
    for start in 0..count {
        if seen[start] {
            continue;
        }
        let mut stack = vec![(start, false)];
        while let Some((node, exit)) = stack.pop() {
            budget.work(1)?;
            if exit {
                order.push(node);
                continue;
            }
            if seen[node] {
                continue;
            }
            seen[node] = true;
            stack.push((node, true));
            for next in graph[node].iter().rev() {
                if !seen[*next] {
                    stack.push((*next, false));
                }
            }
        }
    }
    let mut components = vec![usize::MAX; count];
    for start in order.into_iter().rev() {
        if components[start] != usize::MAX {
            continue;
        }
        let mut stack = vec![start];
        components[start] = start;
        while let Some(node) = stack.pop() {
            budget.work(1)?;
            for next in &reverse[node] {
                budget.work(1)?;
                if components[*next] == usize::MAX {
                    components[*next] = start;
                    stack.push(*next);
                }
            }
        }
    }
    for (owner, target, index) in uses {
        budget.work(1)?;
        if components[owner] != components[target] {
            continue;
        }
        let app = &catalogue.applications[index];
        let arity = catalogue.declarations[owner].binders.len();
        if arity != catalogue.declarations[target].binders.len()
            || app
                .arguments
                .iter()
                .enumerate()
                .any(|(ordinal, arg)| *arg != TypeExpr::Parameter(ordinal as u8))
        {
            return Err(error(
                "recursive source applications require equal arity and position-preserving direct parameters",
                app.span,
            ));
        }
    }
    // Greatest structural fixed point. Each fact can only gain requirements or
    // become false. Actual ground capabilities still come from TypeContext.
    let mut summaries = vec![TOP; count];
    loop {
        let mut changed = false;
        for (index, declaration) in catalogue.declarations.iter().enumerate() {
            let mut summary = TOP;
            for field in &declaration.fields {
                let field = symbolic(
                    catalogue,
                    field.expression,
                    declaration.binders.len(),
                    &summaries,
                    budget,
                )?;
                for fact in [0, 3, 4] {
                    summary[fact] = summary[fact].and(field[fact]);
                }
            }
            if summary != summaries[index] {
                summaries[index] = summary;
                changed = true;
            }
        }
        if !changed {
            break;
        }
        budget.work(count)?;
    }
    // Universally check argument-bound implications in every declaration,
    // including declarations which no requested ground root reaches.
    for declaration in &catalogue.declarations {
        let assumptions = declaration
            .binders
            .iter()
            .enumerate()
            .fold(0u64, |bits, (ordinal, binder)| {
                bits | (u64::from(binder.bounds.bits()) << (ordinal * 5))
            });
        let mut visited = BTreeSet::new();
        for field in &declaration.fields {
            let mut pending = vec![field.expression];
            while let Some(expression) = pending.pop() {
                budget.work(1)?;
                let TypeExpr::Application(index) = expression else {
                    continue;
                };
                if !visited.insert(index) {
                    continue;
                }
                let app = &catalogue.applications[index];
                if let ApplicationTarget::Intrinsic(Intrinsic::Atomic | Intrinsic::ThreadAtomic) =
                    app.target
                    && let TypeExpr::Parameter(ordinal) = app.arguments[0]
                    && !declaration
                        .binders
                        .get(ordinal as usize)
                        .is_some_and(|binder| binder.bounds.contains(TypeConstraint::Integer))
                {
                    return Err(Diagnostic::new(
                        "G002",
                        "generic numeric atomic scalar requires a universal Integer bound",
                        app.span,
                    ));
                }
                if let ApplicationTarget::Nominal(target) = app.target {
                    for (argument, binder) in app
                        .arguments
                        .iter()
                        .zip(&catalogue.declarations[target].binders)
                    {
                        let proof = symbolic(
                            catalogue,
                            *argument,
                            declaration.binders.len(),
                            &summaries,
                            budget,
                        )?;
                        for bound in TypeConstraint::ALL {
                            if binder.bounds.contains(bound)
                                && !proof[bound as usize].implied(assumptions)
                            {
                                return Err(Diagnostic::new(
                                    "G002",
                                    "declaration argument does not universally imply every required capability",
                                    app.span,
                                ));
                            }
                        }
                    }
                }
                pending.extend(app.arguments.iter().copied());
            }
        }
    }
    validate_symbolic_layouts(catalogue, budget)
}

/// Track which parameters are represented by value, not merely named as
/// phantom arguments or behind handles. The least fixed point substitutes
/// these facts through applications without inventing concrete binder types.
fn validate_symbolic_layouts(catalogue: &Catalogue, budget: &mut Budget) -> Result<(), Diagnostic> {
    let count = catalogue.declarations.len();
    budget.array(count, 256)?;
    let mut represented = vec![0u8; count];
    let mut graph = vec![BTreeSet::new(); count];
    budget.work(catalogue.applications.len().saturating_add(count))?;
    let max_fields = catalogue
        .declarations
        .iter()
        .map(|declaration| declaration.fields.len())
        .max()
        .unwrap_or(0);
    let scratch_count = catalogue
        .applications
        .iter()
        .try_fold(max_fields, |count, app| {
            count.checked_add(app.arguments.len())
        })
        .ok_or_else(|| limit("layout scratch size"))?;
    budget.array(catalogue.applications.len(), std::mem::size_of::<usize>())?;
    budget.array(scratch_count, std::mem::size_of::<TypeExpr>())?;
    let mut visited = vec![0usize; catalogue.applications.len()];
    let mut epoch = 0usize;
    let mut pending = Vec::new();
    pending
        .try_reserve_exact(scratch_count)
        .map_err(|_| limit("layout scratch allocation"))?;
    loop {
        let mut changed = false;
        for (owner, declaration) in catalogue.declarations.iter().enumerate() {
            epoch = epoch
                .checked_add(1)
                .ok_or_else(|| limit("layout traversal count"))?;
            pending.extend(declaration.fields.iter().map(|field| field.expression));
            let mut parameters = 0u8;
            while let Some(expression) = pending.pop() {
                budget.work(1)?;
                match expression {
                    TypeExpr::Parameter(ordinal) => parameters |= 1u8 << ordinal,
                    TypeExpr::Ground(_) => {}
                    TypeExpr::Application(index) => {
                        let marker = visited
                            .get_mut(index)
                            .ok_or_else(|| error("invalid source application", declaration.span))?;
                        if *marker == epoch {
                            continue;
                        }
                        *marker = epoch;
                        let app = &catalogue.applications[index];
                        match app.target {
                            ApplicationTarget::Nominal(target) => {
                                if !graph[owner].contains(&target) {
                                    budget.edges(1)?;
                                    graph[owner].insert(target);
                                }
                                let mask = represented[target];
                                for (ordinal, argument) in app.arguments.iter().enumerate() {
                                    budget.work(1)?;
                                    if mask & (1u8 << ordinal) != 0 {
                                        pending.push(*argument);
                                    }
                                }
                            }
                            ApplicationTarget::Intrinsic(
                                Intrinsic::LocalUnwrap | Intrinsic::AtomicUnwrap,
                            ) => {
                                pending.extend(app.arguments.iter().copied());
                            }
                            ApplicationTarget::Intrinsic(_) => {}
                        }
                    }
                }
            }
            if parameters != represented[owner] {
                represented[owner] = parameters;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut incoming = vec![0usize; count];
    for dependencies in &graph {
        for target in dependencies {
            budget.work(1)?;
            incoming[*target] += 1;
        }
    }
    let mut ready = incoming
        .iter()
        .enumerate()
        .filter_map(|(index, incoming)| (*incoming == 0).then_some(index))
        .collect::<Vec<_>>();
    let mut removed = 0;
    while let Some(owner) = ready.pop() {
        budget.work(1)?;
        removed += 1;
        for target in &graph[owner] {
            budget.work(1)?;
            incoming[*target] -= 1;
            if incoming[*target] == 0 {
                ready.push(*target);
            }
        }
    }
    if removed != count {
        let owner = incoming
            .iter()
            .position(|incoming| *incoming != 0)
            .expect("cycle has an incoming edge");
        return Err(error(
            "infinite substituted by-value constructor recursion",
            catalogue.declarations[owner].span,
        ));
    }
    Ok(())
}

fn index(ty: Type) -> usize {
    match ty {
        Type::Defined(index) => index,
        primitive => crate::type_context::primitive_tag(primitive).expect("primitive") as usize,
    }
}
fn ground(index: usize) -> Type {
    match index {
        0 => Type::I64,
        1 => Type::I32,
        2 => Type::Bool,
        3 => Type::F32,
        4 => Type::F64,
        5 => Type::BufferI64,
        index => Type::Defined(index),
    }
}
struct Builder<'a, 'b> {
    catalogue: &'a Catalogue,
    budget: &'b mut Budget,
    table: RawTypeTable,
    nominals: BTreeMap<(usize, u8, [usize; 8]), usize>,
    families: BTreeMap<(Intrinsic, usize), usize>,
    instances: Vec<GroundInstance>,
    queue: Vec<(usize, usize, u8, [usize; 8])>,
    depths: Vec<usize>,
    per_declaration: Vec<usize>,
}
impl<'a, 'b> Builder<'a, 'b> {
    fn new(catalogue: &'a Catalogue, budget: &'b mut Budget) -> Result<Self, Diagnostic> {
        if budget.max_types < 8 {
            return Err(limit("descriptor count"));
        }
        budget.array(8, 256)?;
        budget.array(catalogue.declarations.len(), std::mem::size_of::<usize>())?;
        let mut table = RawTypeTable::legacy();
        table.types.push(TypeDefinition::OwnedText);
        table.types.push(TypeDefinition::OwnedBytes);
        Ok(Self {
            catalogue,
            budget,
            table,
            nominals: BTreeMap::new(),
            families: BTreeMap::new(),
            instances: Vec::new(),
            queue: Vec::new(),
            depths: vec![0; 8],
            per_declaration: vec![0; catalogue.declarations.len()],
        })
    }
    fn reserve_type(&mut self, bytes: usize, depth: usize) -> Result<usize, Diagnostic> {
        if self.table.types.len() >= self.budget.max_types {
            return Err(limit("descriptor count"));
        }
        if depth > self.budget.max_depth {
            return Err(limit("ground argument depth"));
        }
        self.budget.work(1)?;
        self.budget.bytes(bytes)?;
        self.depths.push(depth);
        Ok(self.table.types.len())
    }
    fn expression(
        &mut self,
        expression: TypeExpr,
        parameters: &[usize],
        initial_depth: usize,
    ) -> Result<usize, Diagnostic> {
        enum Task {
            Eval(TypeExpr, usize),
            Apply(usize),
        }
        let mut tasks = vec![Task::Eval(expression, initial_depth)];
        let mut values = Vec::new();
        while let Some(task) = tasks.pop() {
            self.budget.work(1)?;
            match task {
                Task::Eval(expression, depth) => {
                    if depth > self.budget.max_depth {
                        return Err(limit("type expression depth"));
                    }
                    match expression {
                        TypeExpr::Ground(ty) => {
                            let index = index(ty);
                            if index >= self.table.types.len()
                                || (!self.catalogue.shared_source && index >= 8)
                            {
                                return Err(error(
                                    "unauthenticated source ground type",
                                    Span::default(),
                                ));
                            }
                            values.push(index);
                        }
                        TypeExpr::Parameter(ordinal) => {
                            let index = *parameters.get(ordinal as usize).ok_or_else(|| {
                                error("ungrounded requested type parameter", Span::default())
                            })?;
                            if index >= self.table.types.len() {
                                return Err(error("invalid ground parameter", Span::default()));
                            }
                            values.push(index);
                        }
                        TypeExpr::Application(index) => {
                            let app = self.catalogue.applications.get(index).ok_or_else(|| {
                                error("invalid source application", Span::default())
                            })?;
                            let arity = match app.target {
                                ApplicationTarget::Intrinsic(_) => 1,
                                ApplicationTarget::Nominal(target) => self
                                    .catalogue
                                    .declarations
                                    .get(target)
                                    .ok_or_else(|| error("unknown source nominal", app.span))?
                                    .binders
                                    .len(),
                            };
                            if arity > 8 || app.arguments.len() != arity {
                                return Err(error(
                                    "source type application arity mismatch",
                                    app.span,
                                ));
                            }
                            self.budget.work(1 + app.arguments.len())?;
                            tasks.push(Task::Apply(index));
                            for argument in app.arguments.iter().rev() {
                                tasks.push(Task::Eval(*argument, depth + 1));
                            }
                        }
                    }
                }
                Task::Apply(application) => {
                    let app = &self.catalogue.applications[application];
                    let start = values
                        .len()
                        .checked_sub(app.arguments.len())
                        .ok_or_else(|| error("invalid ground application", app.span))?;
                    let count = app.arguments.len();
                    if count > 8 {
                        return Err(error("source type argument count exceeded", app.span));
                    }
                    let mut arguments = [0; 8];
                    arguments[..count].copy_from_slice(&values[start..]);
                    values.truncate(start);
                    let result = match app.target {
                        ApplicationTarget::Intrinsic(tag) => self.family(tag, arguments[0])?,
                        ApplicationTarget::Nominal(constructor) => {
                            let key = (constructor, count as u8, arguments);
                            if let Some(index) = self.nominals.get(&key) {
                                *index
                            } else {
                                let declaration = self
                                    .catalogue
                                    .declarations
                                    .get(constructor)
                                    .ok_or_else(|| error("unknown source nominal", app.span))?;
                                if self.instances.len()
                                    >= crate::generics::GenericLimits::default().max_instances
                                    || self.per_declaration[constructor]
                                        >= crate::generics::GenericLimits::default()
                                            .max_instances_per_declaration
                                {
                                    return Err(limit("total or per-declaration ground instances"));
                                }
                                let arguments = &arguments[..count];
                                self.budget.edges(count + declaration.fields.len())?;
                                let depth = arguments
                                    .iter()
                                    .map(|index| self.depths[*index])
                                    .max()
                                    .unwrap_or(0)
                                    + 1;
                                let index = self.reserve_type(
                                    768 + declaration.name.len()
                                        + 64 * count
                                        + declaration
                                            .fields
                                            .iter()
                                            .map(|field| 128 + field.name.len())
                                            .sum::<usize>(),
                                    depth,
                                )?;
                                self.per_declaration[constructor] += 1;
                                let identity = NominalIdentity {
                                    source_digest: declaration.source_digest,
                                    declaration: declaration.name.clone(),
                                    arguments: arguments.to_vec(),
                                };
                                let definition = if declaration.tagged_union {
                                    TypeDefinition::TaggedUnion {
                                        identity,
                                        variants: Vec::new(),
                                    }
                                } else {
                                    TypeDefinition::Record {
                                        identity,
                                        fields: Vec::new(),
                                    }
                                };
                                // Install incomplete entry before visiting any field. Exact ground
                                // argument keys, not constructor-only recursion, close regular cycles.
                                self.table.types.push(definition);
                                self.queue.push((index, constructor, count as u8, key.2));
                                self.instances.push(GroundInstance {
                                    constructor,
                                    arguments: arguments
                                        .iter()
                                        .map(|index| ground(*index))
                                        .collect(),
                                    ty: Type::Defined(index),
                                });
                                self.nominals.insert(key, index);
                                index
                            }
                        }
                    };
                    values.push(result);
                }
            }
        }
        values
            .pop()
            .ok_or_else(|| error("missing ground requested root", Span::default()))
    }
    fn family(&mut self, tag: Intrinsic, payload: usize) -> Result<usize, Diagnostic> {
        if matches!(tag, Intrinsic::Atomic | Intrinsic::ThreadAtomic)
            && (!self.catalogue.cpu_source
                || !matches!(ground(payload), Type::I32 | Type::I64 | Type::Bool))
        {
            return Err(error(
                "numeric atomic constructor requires CPU source and exact supported scalar",
                Span::default(),
            ));
        }
        self.budget.work(1)?;
        if let Some(index) = self.families.get(&(tag, payload)) {
            return Ok(*index);
        }
        // Outcome arms name a real strong descriptor in this same arena.
        // Companions are interned metadata, never additional requested roots.
        let companion = match tag {
            Intrinsic::LocalUpgrade | Intrinsic::LocalUnwrap => Some(Intrinsic::LocalShared),
            Intrinsic::AtomicUpgrade | Intrinsic::AtomicUnwrap => Some(Intrinsic::AtomicShared),
            _ => None,
        };
        if let Some(companion) = companion {
            self.family(companion, payload)?;
        }
        self.budget.edges(1)?;
        let depth = self
            .depths
            .get(payload)
            .ok_or_else(|| error("invalid intrinsic payload", Span::default()))?
            .checked_add(1)
            .ok_or_else(|| limit("ground argument depth"))?;
        let index = self.reserve_type(256, depth)?;
        self.table.types.push(tag.definition(payload));
        self.families.insert((tag, payload), index);
        Ok(index)
    }
    fn complete(&mut self) -> Result<(), Diagnostic> {
        let mut cursor = 0;
        while cursor < self.queue.len() {
            self.budget.work(1)?;
            let (index, constructor, arity, arguments) = self.queue[cursor];
            let catalogue = self.catalogue;
            let declaration = &catalogue.declarations[constructor];
            let mut fields = Vec::with_capacity(declaration.fields.len());
            for field in &declaration.fields {
                let ty = self.expression(field.expression, &arguments[..arity as usize], 0)?;
                fields.push(Field {
                    name: field.name.clone(),
                    ty,
                });
            }
            match &mut self.table.types[index] {
                TypeDefinition::Record { fields: target, .. } => *target = fields,
                TypeDefinition::TaggedUnion { variants, .. } => {
                    *variants = fields
                        .into_iter()
                        .map(|field| Variant {
                            name: field.name,
                            fields: vec![Field {
                                name: "payload".into(),
                                ty: field.ty,
                            }],
                        })
                        .collect();
                }
                _ => return Err(error("incomplete nominal changed kind", declaration.span)),
            }
            cursor += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod cpu_metadata_tests {
    use super::*;

    #[test]
    fn cpu_metadata_keeps_numeric_scope_and_cannot_enter_old_shared_authority() {
        let source = "record Process { cell AtomicShared[Atomic[i64]] } record Confined { cell AtomicShared[ThreadAtomic[i64]] } fn main() effects [] {}";
        let limits = Limits::default();
        let tokens = crate::lexer::lex(source, &limits).unwrap();
        let parsed = crate::parser::parse_source(
            &tokens,
            &limits,
            crate::check::LanguageProfile::CpuConcurrencyExperiment0,
        )
        .unwrap();
        let metadata =
            cpu_executable_source_types(source, &parsed.constructors, &parsed.types, &limits)
                .unwrap();
        assert!(metadata.is_cpu_source());
        for (name, transferable) in [("Process", true), ("Confined", false)] {
            let ty = parsed
                .type_origins
                .iter()
                .find(|origin| origin.name == name)
                .unwrap()
                .ty;
            let capabilities = metadata.context().capabilities_of(ty).unwrap();
            assert!(!capabilities.copy);
            assert_eq!(capabilities.transfer, transferable);
            assert_eq!(capabilities.share, transferable);
            metadata
                .context()
                .affine_ownership_alternatives(ty, Default::default())
                .unwrap();
        }
        for (index, definition) in parsed.types.types.iter().enumerate() {
            let transferable = match definition {
                TypeDefinition::ProcessAtomic { .. } => true,
                TypeDefinition::ThreadAtomic { .. } => false,
                _ => continue,
            };
            let ty = Type::Defined(index);
            let context = metadata.context();
            assert!(context.executable_owner(ty).is_err());
            assert!(context.ownership_shape(ty, Default::default()).is_err());
            let alternatives = context
                .affine_ownership_alternatives(ty, Default::default())
                .unwrap();
            let shape = alternatives.single().unwrap();
            assert_eq!(shape.leaf_count(), 1);
            assert!(!shape.capabilities().copy);
            assert_eq!(shape.capabilities().transfer, transferable);
            assert_eq!(shape.capabilities().share, transferable);
            let mut budget = crate::type_context::PathBudget::new(Default::default()).unwrap();
            let whole = shape.record_path(&[], &mut budget).unwrap();
            for initialized in [false, true] {
                let mask = crate::type_context::InitializedPaths::new(
                    shape.clone(),
                    initialized,
                    &mut budget,
                )
                .unwrap();
                assert_eq!(
                    mask.is_initialized(&whole, &mut budget).unwrap(),
                    initialized
                );
            }
        }
        assert!(
            SharedAffineAuthority::new(
                &metadata,
                metadata.roots(),
                &crate::kir::VerificationLimits::default(),
            )
            .is_err()
        );
        assert!(
            executable_source_types(source, &parsed.constructors, &parsed.types, &limits,).is_err()
        );
        let mut relabeled = parsed.constructors.clone();
        relabeled.cpu_source = false;
        assert!(executable_source_types(source, &relabeled, &parsed.types, &limits).is_err());
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        {
            let scalar = metadata.context().type_id_of(Type::I64).unwrap();
            assert_eq!(
                metadata.carrier(&scalar, Default::default()).unwrap_err(),
                crate::shared_payload_adapter::AdapterError::CpuSourceContract,
            );
        }
    }
}
