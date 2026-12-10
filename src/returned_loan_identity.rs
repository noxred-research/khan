//! RL019 relationship identity. Digests describe validated types; they never grant
//! source, nominal-context, projection, or object-file execution authority.
use crate::ast::{InterfaceSort, LoanPathStep, ParameterMode, ResultLoan};
use crate::type_context::{TypeContext, TypeDefinition, TypeId};
use sha2::{Digest, Sha256};

pub const DOMAIN: &[u8] = b"khan-returned-loans\0v2\0";
pub const MAX_BYTES: usize = 16_777_216;
pub const MAX_PATH_STEPS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContractError {
    Budget,
    Allocation,
    Inventory,
    Type,
    Mode,
    Input,
    Path,
    CopyBoundary,
    UnsupportedFamily,
}

/// Complete canonical bytes, not a decoded or caller-claimed descriptor.
#[derive(Debug, PartialEq, Eq)]
pub struct RelationshipContract {
    bytes: Vec<u8>,
}
impl RelationshipContract {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }
}

fn supported(context: &TypeContext, ty: &TypeId) -> Result<bool, ContractError> {
    // The current returned-loan ABI excludes intrinsic shared/weak and outcome families.
    match context
        .type_definition(ty)
        .map_err(|_| ContractError::Type)?
    {
        TypeDefinition::Primitive(_)
        | TypeDefinition::Record { .. }
        | TypeDefinition::OwnedText
        | TypeDefinition::OwnedBytes => {}
        TypeDefinition::TaggedUnion { .. }
        | TypeDefinition::LocalShared { .. }
        | TypeDefinition::LocalWeak { .. }
        | TypeDefinition::AtomicShared { .. }
        | TypeDefinition::AtomicWeak { .. }
        | TypeDefinition::LocalUpgrade { .. }
        | TypeDefinition::AtomicUpgrade { .. }
        | TypeDefinition::LocalUnwrap { .. }
        | TypeDefinition::ProcessAtomic { .. }
        | TypeDefinition::ThreadAtomic { .. }
        | TypeDefinition::AtomicUnwrap { .. } => return Err(ContractError::UnsupportedFamily),
    }
    Ok(context
        .capabilities(ty)
        .map_err(|_| ContractError::Type)?
        .copy)
}

fn count(value: usize) -> Result<[u8; 8], ContractError> {
    Ok(u64::try_from(value)
        .map_err(|_| ContractError::Budget)?
        .to_le_bytes())
}

/// Recompute each step from this exact sealed context. Equal hashes from another
/// context cannot supply input/result handles. No persistent decoder is exposed.
pub fn encode(
    context: &TypeContext,
    inputs: &[TypeId],
    modes: &[ParameterMode],
    outputs: &[TypeId],
    result_loans: &[Option<ResultLoan>],
    max_bytes: usize,
) -> Result<RelationshipContract, ContractError> {
    if context.has_shared_descriptors() {
        return Err(ContractError::UnsupportedFamily);
    }
    for index in 0..context.len() {
        let ty = context
            .ground_type(index)
            .map_err(|_| ContractError::Type)?;
        if context.cpu_atomic(ty).is_some() {
            return Err(ContractError::UnsupportedFamily);
        }
    }
    if modes.len() != inputs.len() || result_loans.len() != outputs.len() {
        return Err(ContractError::Inventory);
    }
    if max_bytes == 0 || max_bytes > MAX_BYTES || inputs.len() > max_bytes {
        return Err(ContractError::Budget);
    }
    let mut size = DOMAIN.len().checked_add(8).ok_or(ContractError::Budget)?;
    for relation in result_loans {
        size = size.checked_add(33).ok_or(ContractError::Budget)?;
        if let Some(relation) = relation {
            if relation.path.len() > MAX_PATH_STEPS {
                return Err(ContractError::Budget);
            }
            size = relation
                .path
                .len()
                .checked_mul(42)
                .and_then(|steps| steps.checked_add(48))
                .and_then(|extra| size.checked_add(extra))
                .ok_or(ContractError::Budget)?;
        }
        if size > max_bytes {
            return Err(ContractError::Budget);
        }
    }
    if size > max_bytes {
        return Err(ContractError::Budget);
    }
    for (input, mode) in inputs.iter().zip(modes) {
        if supported(context, input)? != (*mode == ParameterMode::Copy) {
            return Err(ContractError::Mode);
        }
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| ContractError::Allocation)?;
    bytes.extend_from_slice(DOMAIN);
    bytes.extend_from_slice(&count(outputs.len())?);
    for (output, relation) in outputs.iter().zip(result_loans) {
        let copy = supported(context, output)?;
        let tag = match relation {
            None => {
                if copy {
                    0
                } else {
                    1
                }
            }
            Some(_) if copy => return Err(ContractError::CopyBoundary),
            Some(relation) => match relation.mode {
                ParameterMode::In => 2,
                ParameterMode::InOut => 3,
                _ => return Err(ContractError::Mode),
            },
        };
        bytes.push(tag);
        bytes.extend_from_slice(
            &context
                .canonical_hash(output)
                .map_err(|_| ContractError::Type)?,
        );
        let Some(relation) = relation else { continue };
        let input = inputs.get(relation.input).ok_or(ContractError::Input)?;
        let mode = modes[relation.input];
        if !matches!(mode, ParameterMode::In | ParameterMode::InOut)
            || (relation.mode == ParameterMode::InOut && mode != ParameterMode::InOut)
        {
            return Err(ContractError::Mode);
        }
        if supported(context, input)? {
            return Err(ContractError::CopyBoundary);
        }
        bytes.extend_from_slice(&count(relation.input)?);
        bytes.extend_from_slice(
            &context
                .canonical_hash(input)
                .map_err(|_| ContractError::Type)?,
        );
        bytes.extend_from_slice(&count(relation.path.len())?);
        let mut projected = input.clone();
        for step in &relation.path {
            let LoanPathStep::RecordField(index) = step else {
                return Err(ContractError::UnsupportedFamily);
            };
            if supported(context, &projected)? {
                return Err(ContractError::CopyBoundary);
            }
            let TypeDefinition::Record { fields, .. } = context
                .type_definition(&projected)
                .map_err(|_| ContractError::Type)?
            else {
                return Err(ContractError::Path);
            };
            let field = fields.get(*index).ok_or(ContractError::Path)?;
            bytes.push(0);
            bytes.extend_from_slice(
                &context
                    .canonical_hash(&projected)
                    .map_err(|_| ContractError::Type)?,
            );
            bytes.push(0);
            bytes.extend_from_slice(&count(*index)?);
            projected = context.type_id(field.ty).ok_or(ContractError::Type)?;
        }
        if supported(context, &projected)? {
            return Err(ContractError::CopyBoundary);
        }
        if projected != *output {
            return Err(ContractError::Type);
        }
        if matches!(
            context
                .type_definition(&projected)
                .map_err(|_| ContractError::Type)?,
            TypeDefinition::OwnedText | TypeDefinition::OwnedBytes
        ) && relation.mode != ParameterMode::In
        {
            return Err(ContractError::Mode);
        }
    }
    Ok(RelationshipContract { bytes })
}

/// Raw descriptor indices originate only in the captured, checked source graph.
/// Resolve them here before canonicalization; never import claimed object contracts.
/// This legacy data-only identity rejects control sorts; CPU profiles require a separate identity.
pub(crate) fn encode_function(
    context: &TypeContext,
    function: &crate::kir::Function,
    max_bytes: usize,
) -> Result<RelationshipContract, ContractError> {
    fn ids(
        context: &TypeContext,
        types: &[InterfaceSort],
        max_bytes: usize,
    ) -> Result<Vec<TypeId>, ContractError> {
        if types
            .len()
            .checked_mul(std::mem::size_of::<TypeId>())
            .is_none_or(|bytes| bytes > max_bytes)
        {
            return Err(ContractError::Budget);
        }
        let mut ids = Vec::new();
        ids.try_reserve_exact(types.len())
            .map_err(|_| ContractError::Allocation)?;
        for ty in types {
            let ty = ty.data().ok_or(ContractError::Type)?;
            ids.push(context.type_id_of(ty).map_err(|_| ContractError::Type)?);
        }
        Ok(ids)
    }
    encode(
        context,
        &ids(context, &function.inputs, max_bytes)?,
        &function.input_modes,
        &ids(context, &function.outputs, max_bytes)?,
        &function.result_loans,
        max_bytes,
    )
}

/// One artifact binds every relationship, including private, recursive, imported
/// and unused concrete bodies. The enclosing artifact separately binds source,
/// profile, inputs/modes, effects, visibility, toolchain and target ABI.
pub fn program_digest(
    program: &crate::kir::VerifiedProgram,
    max_bytes: usize,
) -> Result<[u8; 32], ContractError> {
    if program.program().profile != crate::check::LanguageProfile::ReturnedLoansExperiment0 {
        return Err(ContractError::Mode);
    }
    const PROGRAM_DOMAIN: &[u8] = b"khan-returned-loans-package-relationships\0v2\0";
    let mut remaining = max_bytes
        .checked_sub(PROGRAM_DOMAIN.len() + 8)
        .filter(|_| max_bytes <= MAX_BYTES)
        .ok_or(ContractError::Budget)?;
    let mut hash = Sha256::new();
    hash.update(PROGRAM_DOMAIN);
    hash.update(count(program.program().functions.len())?);
    for function in &program.program().functions {
        remaining = remaining.checked_sub(8).ok_or(ContractError::Budget)?;
        let contract = encode_function(program.type_context(), function, remaining)?;
        remaining = remaining
            .checked_sub(contract.bytes().len())
            .ok_or(ContractError::Budget)?;
        hash.update(count(contract.bytes().len())?);
        hash.update(contract.bytes());
    }
    Ok(hash.finalize().into())
}
