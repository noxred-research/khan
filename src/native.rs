//! Experimental scalar/resource/verified record SSA lowering to LLVM IR.
//! The planned MLIR driver is separate; this module never silently substitutes it.
use crate::ast::{InterfaceSort, Literal, LoanPathStep, Type};
use crate::check::CheckedProgram;
use crate::source::{Diagnostic, Span};
use std::collections::{BTreeMap, BTreeSet};

#[path = "native_debug.rs"]
mod debug;

#[path = "native_shared.rs"]
mod shared;

pub(crate) use shared::wasm::{
    SharedWasmEmission, SharedWasmTarget, checked_shared_wasm_identity, emit_checked_shared_wasm,
};

pub(crate) const SHARED_NATIVE_ABI_ID: &str = "khan-shared-native-v2";
pub(crate) const SHARED_CHECKED_JIT_ABI_ID: &str = "khan-shared-checked-jit-v2";
pub(crate) const SHARED_ARTIFACT_VERSION: u32 = 2;

/// Extract an old compiled-route data sort without granting CPU control authority.
pub(crate) fn data_sort(sort: InterfaceSort) -> Result<Type, Diagnostic> {
    match sort {
        InterfaceSort::Data(ty) => Ok(ty),
        InterfaceSort::Control(_) => Err(cpu_unsupported(Span::default())),
    }
}

fn cpu_unsupported(span: Span) -> Diagnostic {
    Diagnostic::new(
        "B008",
        "CPU concurrency profiles, control sorts and operations are unsupported by this compiled route",
        span,
    )
}

/// Reject CPU authority before an existing compiled route plans or emits anything.
pub(crate) fn reject_cpu_checked(program: &CheckedProgram) -> Result<(), Diagnostic> {
    if program.profile().is_cpu()
        || !program.program().controls.is_empty()
        || program.generics().is_some_and(|g| g.profile().is_cpu())
    {
        return Err(cpu_unsupported(Span::default()));
    }
    for signature in program.signatures().values() {
        for &sort in signature.inputs.iter().chain(&signature.outputs) {
            data_sort(sort)?;
        }
    }
    for function in &program.program().functions {
        for sort in function
            .inputs
            .iter()
            .chain(&function.outputs)
            .copied()
            .chain(function.params.iter().map(|p| p.ty))
        {
            data_sort(sort)?;
        }
        reject_cpu_nodes(&function.body)?;
    }
    reject_cpu_verified(&program.typed_ir)
}

fn reject_cpu_nodes(nodes: &[crate::ast::Node]) -> Result<(), Diagnostic> {
    use crate::ast::NodeKind as N;
    for node in nodes {
        match &node.kind {
            N::Cpu(_) => return Err(cpu_unsupported(node.span)),
            N::If {
                then_body,
                else_body,
            } => {
                reject_cpu_nodes(then_body)?;
                reject_cpu_nodes(else_body)?;
            }
            N::While { condition, body } => {
                reject_cpu_nodes(condition)?;
                reject_cpu_nodes(body)?;
            }
            N::SharedMatch {
                success_body,
                failure_body,
                ..
            } => {
                reject_cpu_nodes(success_body)?;
                reject_cpu_nodes(failure_body)?;
            }
            N::VariantMatch { arms, .. } | N::VariantMatchExpr { arms, .. } => {
                for (_, body) in arms {
                    reject_cpu_nodes(body)?;
                }
            }
            N::FieldWith { body, .. }
            | N::FieldWithExpr { body, .. }
            | N::OctetWith { body, .. } => reject_cpu_nodes(body)?,
            _ => {}
        }
    }
    Ok(())
}

/// Raw verified KIR never grants execution authority for CPU controls.
pub(crate) fn reject_cpu_verified(program: &crate::kir::VerifiedProgram) -> Result<(), Diagnostic> {
    use crate::kir::Terminator as T;
    let ir = program.program();
    if ir.profile.is_cpu()
        || !ir.controls.is_empty()
        || ir.types.types.iter().any(|definition| {
            matches!(
                definition,
                crate::type_context::TypeDefinition::ProcessAtomic { .. }
                    | crate::type_context::TypeDefinition::ThreadAtomic { .. }
            )
        })
    {
        return Err(cpu_unsupported(Span::default()));
    }
    for function in &ir.functions {
        for &sort in function.inputs.iter().chain(&function.outputs) {
            data_sort(sort)?;
        }
        for block in &function.blocks {
            match &block.terminator {
                T::CpuInvoke { .. } | T::CpuFailure { .. } => {
                    return Err(cpu_unsupported(Span::default()));
                }
                T::Branch { condition, .. } => {
                    data_sort(condition.ty)?;
                }
                T::TagSwitch { input, .. } => {
                    data_sort(input.ty)?;
                }
                T::Return(values) => {
                    for value in values {
                        data_sort(value.ty)?;
                    }
                }
                T::Jump(_) | T::Trap { .. } => {}
            }
            for value in &block.parameters {
                data_sort(value.ty)?;
            }
            for instruction in &block.instructions {
                if matches!(instruction.kind, crate::kir::InstructionKind::Cpu(_)) {
                    return Err(cpu_unsupported(instruction.span));
                }
                for value in instruction
                    .kind
                    .operands()
                    .into_iter()
                    .chain(instruction.kind.outputs())
                {
                    data_sort(value.ty)?;
                }
            }
            for edge in block.terminator.edges() {
                for value in &edge.arguments {
                    data_sort(value.ty)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn checked_shared_contract(program: &CheckedProgram) -> Result<Vec<u8>, Diagnostic> {
    shared::checked_contract(program)
}

pub(crate) fn shared_source_contract(program: &CheckedProgram) -> Result<Vec<u8>, Diagnostic> {
    reject_cpu_checked(program)?;
    if !program.profile().is_shared() || program.source_witness().is_none() {
        return Err(failure(
            "shared contract requires original checked source",
            Span::default(),
        ));
    }
    if !cfg!(all(
        target_arch = "x86_64",
        target_os = "linux",
        target_env = "gnu"
    )) {
        return Err(failure(
            "shared native target is not admitted",
            Span::default(),
        ));
    }
    let mut bytes = format!(
        "{SHARED_NATIVE_ABI_ID}\n{SHARED_CHECKED_JIT_ABI_ID}\nx86_64-unknown-linux-gnu/little-endian/pointer64/count64/handle24-align8/clang-C-record-union-layout-v1\nRuntimeContext-first-v1/bit-cell-entry-v1/status-return-v1/invocation-drain-before-code-release-v1/source-loans-v1\n"
    );
    emit_jit_declarations(&mut bytes)?;
    use sha2::{Digest, Sha256};
    let mut bytes = bytes.into_bytes();
    for (name, source) in [
        ("native.rs", include_str!("native.rs")),
        (
            "native_shared_glue.rs",
            include_str!("native_shared_glue.rs"),
        ),
        (
            "native_shared_values.rs",
            include_str!("native_shared_values.rs"),
        ),
        (
            "native_shared_layout.rs",
            include_str!("native_shared_layout.rs"),
        ),
        (
            "native_shared_checked.rs",
            include_str!("native_shared_checked.rs"),
        ),
        (
            "native_shared_wasm.rs",
            include_str!("native_shared_wasm.rs"),
        ),
        ("native_shared.rs", include_str!("native_shared.rs")),
        (
            "native_shared_instructions.rs",
            include_str!("native_shared_instructions.rs"),
        ),
        ("jit_runtime.rs", include_str!("jit_runtime.rs")),
        (
            "jit_shared_runtime.rs",
            include_str!("jit_shared_runtime.rs"),
        ),
        (
            "shared_kernel.rs",
            include_str!("../runtime/shared_kernel.rs"),
        ),
        (
            "shared_native.rs",
            include_str!("../runtime/shared_native.rs"),
        ),
        ("buffer_heap.rs", include_str!("../runtime/buffer_heap.rs")),
        ("native_runtime.rs", include_str!("../runtime/native.rs")),
        ("buffers.rs", include_str!("../runtime/buffers.rs")),
        ("octet_heap.rs", include_str!("../runtime/octet_heap.rs")),
        ("octet_views.rs", include_str!("../runtime/octet_views.rs")),
        (
            "returned_views.rs",
            include_str!("../runtime/returned_views.rs"),
        ),
        (
            "partial_runtime.rs",
            include_str!("../runtime/partial_runtime.rs"),
        ),
    ] {
        let mut digest = Sha256::new();
        digest.update(b"KHAN-SHARED-COMPILER-IMPLEMENTATION-V1\0");
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        digest.update((source.len() as u64).to_le_bytes());
        digest.update(source.as_bytes());
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&digest.finalize());
    }
    Ok(bytes)
}

#[cfg(not(target_family = "wasm"))]
fn emit_jit_declarations(text: &mut String) -> Result<(), Diagnostic> {
    emit_checked_declarations(text, "khan_jit_")
}

#[cfg(not(target_family = "wasm"))]
fn emit_checked_declarations(text: &mut String, namespace: &str) -> Result<(), Diagnostic> {
    use std::fmt::Write;
    for symbol in crate::jit_runtime::symbols() {
        let (result, arguments) = symbol
            .prototype
            .split_once(" (")
            .expect("runtime symbol prototype");
        let suffix = symbol
            .name
            .strip_prefix("khan_jit_")
            .expect("checked callback namespace");
        writeln!(text, "declare {result} @{namespace}{suffix}({arguments}").unwrap();
    }
    Ok(())
}

#[cfg(target_family = "wasm")]
fn emit_jit_declarations(_: &mut String) -> Result<(), Diagnostic> {
    Err(failure(
        "checked native JIT emission is unavailable on a Wasm host",
        Span::default(),
    ))
}

#[cfg(target_family = "wasm")]
fn emit_checked_declarations(_: &mut String, _: &str) -> Result<(), Diagnostic> {
    Err(failure(
        "checked compiler emission is unavailable on a Wasm host",
        Span::default(),
    ))
}

#[derive(Clone, Debug)]
struct Operand {
    value: String,
    ty: Type,
}
fn scalar_ty(t: Type) -> &'static str {
    match t {
        Type::I64 => "i64",
        Type::I32 => "i32",
        Type::Bool => "i1",
        Type::F32 => "float",
        Type::F64 => "double",
        // Internal generation-checked buffer token; resource KIR validates ownership.
        Type::BufferI64 => "i64",
        Type::Defined(_) => unreachable!("scalar representation requires prior positive admission"),
    }
}
pub(crate) fn symbol(name: &str) -> String {
    let encoded = name.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    format!("@khan_{encoded}")
}
/// LLVM spellings of every ground type under the plain native layout, the only
/// record layout the C export wrappers use. Wrappers convert to and from the C
/// layout field by field; these names never cross the foreign boundary.
pub(crate) fn plain_type_names(
    context: &crate::type_context::TypeContext,
) -> Result<BTreeMap<Type, String>, Diagnostic> {
    Ok(NativeTypes::new(context)?.names)
}
fn failure(message: impl Into<String>, span: Span) -> Diagnostic {
    Diagnostic::new("B001", message, span)
}

fn returned_handoff_cells(function: &crate::kir::Function) -> Result<usize, Diagnostic> {
    let exhausted = || {
        failure(
            "returned-loan handoff scratch budget exhausted",
            Span::default(),
        )
    };
    let mut cells = function.inputs.len().checked_add(2).ok_or_else(exhausted)?;
    for relation in function.result_loans.iter().flatten() {
        if relation.path.len() > crate::returned_loan_identity::MAX_PATH_STEPS {
            return Err(exhausted());
        }
        let extra = relation
            .path
            .len()
            .checked_mul(2)
            .and_then(|steps| steps.checked_add(4))
            .ok_or_else(exhausted)?;
        cells = cells
            .checked_add(extra)
            .filter(|n| *n <= 262144)
            .ok_or_else(exhausted)?;
        for step in &relation.path {
            if !matches!(step, LoanPathStep::RecordField(_)) {
                return Err(failure(
                    "unsupported returned-loan path step",
                    Span::default(),
                ));
            }
        }
    }
    if cells > 262144 {
        return Err(exhausted());
    }
    Ok(cells)
}

struct NativeTypes {
    names: BTreeMap<Type, String>,
    declarations: String,
    owner_paths: BTreeMap<Type, Vec<Vec<usize>>>,
    partial: Option<PartialTypes>,
    unions: BTreeMap<Type, Vec<Type>>,
    owners: BTreeSet<Type>,
}
struct PartialTypes {
    context: crate::type_context::TypeContext,
    descriptor: crate::partial_abi::Descriptor,
    members: BTreeMap<Type, Vec<PartialMember>>,
    returned: bool,
    record_bytes: BTreeMap<Type, usize>,
}
impl PartialTypes {
    fn returned_scratch_bytes(&self, function: &crate::kir::Function) -> Result<usize, Diagnostic> {
        let mut sorts = function
            .inputs
            .iter()
            .chain(&function.outputs)
            .copied()
            .chain(function.blocks.iter().flat_map(|b| {
                b.parameters
                    .iter()
                    .map(|v| v.ty)
                    .chain(b.instructions.iter().flat_map(|i| {
                        i.kind
                            .outputs()
                            .into_iter()
                            .chain(i.kind.operands())
                            .map(|v| v.ty)
                    }))
            }));
        sorts.try_fold(0usize, |bytes, sort| {
            let ty = data_sort(sort)?;
            Ok(bytes.max(self.record_bytes.get(&ty).copied().unwrap_or(0)))
        })
    }
}
#[derive(Clone)]
struct PartialMember {
    ty: Type,
    token: Vec<u32>,
    revision: Option<Vec<u32>>,
}
fn partial_failure(error: crate::partial_abi::Error) -> Diagnostic {
    Diagnostic::new(
        "B008",
        format!("partial native layout: {error:?}"),
        Span::default(),
    )
}
/// Reserve the complete partial module's rendered-byte allowance before any
/// instruction chunk is built. Occurrence-path storage is a separate budget.
fn partial_result_spelling(
    mut types: impl ExactSizeIterator<Item = InterfaceSort>,
    names: &NativeTypes,
) -> Result<usize, Diagnostic> {
    let count = types.len();
    if count == 0 {
        return Ok(4);
    }
    if count == 1 {
        return Ok(names.names[&data_sort(types.next().expect("one result"))?].len());
    }
    let separator = count
        .checked_sub(1)
        .and_then(|n| n.checked_mul(2))
        .and_then(|n| n.checked_add(4))
        .ok_or_else(|| {
            failure(
                "partial native LLVM expansion reservation exhausted",
                Span::default(),
            )
        })?;
    types.try_fold(separator, |n, t| {
        n.checked_add(names.names[&data_sort(t)?].len())
            .ok_or_else(|| {
                failure(
                    "partial native LLVM expansion reservation exhausted",
                    Span::default(),
                )
            })
    })
}
fn reserve_partial_expansion(
    program: &crate::kir::VerifiedProgram,
    names: &NativeTypes,
    entry: Option<&str>,
) -> Result<usize, Diagnostic> {
    use crate::kir::InstructionKind as I;
    let p = names.partial.as_ref().expect("selected partial module");
    let mut reserved = 0usize;
    let mut charge = |bytes: usize, span: Span| -> Result<(), Diagnostic> {
        reserved = reserved
            .checked_add(bytes)
            .filter(|n| *n <= MAX_CHECKED_IR_BYTES)
            .ok_or_else(|| failure("partial native LLVM expansion reservation exhausted", span))?;
        Ok(())
    };
    let product = |a: usize, b: usize| {
        a.checked_mul(b).ok_or_else(|| {
            failure(
                "partial native LLVM expansion reservation exhausted",
                Span::default(),
            )
        })
    };
    // Descriptor byte escapes, wire declarations, context and scalar wrapper.
    charge(names.declarations.len(), Span::default())?;
    charge(product(p.descriptor.bytes.len(), 3)?, Span::default())?;
    charge(16_384, Span::default())?;
    let remap = |ty: Type| -> Result<usize, Diagnostic> {
        let Some(members) = p.members.get(&ty) else {
            return Ok(0);
        };
        let mut bytes = 4096usize; // Loop control, row loads and aggregate phis.
        for member in members {
            // A field ordinal is at most five decimal digits (65536 edges).
            // At most four extracts/inserts render either path; 64 bytes per
            // stored index covers commas and every repeated path spelling.
            let path_indices = member.token.len() + member.revision.as_ref().map_or(0, Vec::len);
            bytes = bytes
                .checked_add(2048)
                .and_then(|n| n.checked_add(path_indices.checked_mul(64)?))
                .ok_or_else(|| {
                    failure(
                        "partial native LLVM expansion reservation exhausted",
                        Span::default(),
                    )
                })?;
        }
        Ok(bytes)
    };
    for f in &program.program().functions {
        let result_spelling = partial_result_spelling(f.outputs.iter().copied(), names)?;
        charge(4096 + product(f.name.len(), 4)?, Span::default())?;
        charge(
            product(f.inputs.len() + f.outputs.len(), 512)?,
            Span::default(),
        )?;
        if entry == Some(f.name.as_str()) {
            let owned = f.outputs.iter().try_fold(0usize, |count, &sort| {
                Ok::<_, Diagnostic>(count + usize::from(p.members.contains_key(&data_sort(sort)?)))
            })?;
            charge(product(result_spelling, owned)?, Span::default())?;
            charge(product(owned, 4096)?, Span::default())?;
        }
        for b in &f.blocks {
            charge(4096 + product(b.parameters.len(), 256)?, Span::default())?;
            for edge in b.terminator.edges() {
                charge(product(edge.arguments.len(), 128)?, Span::default())?;
            }
            if let crate::kir::Terminator::Return(values) = &b.terminator {
                let repeats = values.len().checked_add(1).ok_or_else(|| {
                    failure(
                        "partial native LLVM expansion reservation exhausted",
                        Span::default(),
                    )
                })?;
                charge(product(result_spelling, repeats)?, Span::default())?;
            }
            for instruction in &b.instructions {
                charge(4096, instruction.span)?;
                if let I::OctetLiteral { data, .. } = &instruction.kind {
                    charge(product(data.bytes().len(), 4)?, instruction.span)?;
                }
                charge(
                    product(
                        instruction.kind.operands().len() + instruction.kind.outputs().len(),
                        512,
                    )?,
                    instruction.span,
                )?;
                let scratch = partial_instruction_scratch(&instruction.kind, p)?;
                if let Some(scratch) = scratch {
                    charge(product(scratch.path_count, 256)?, instruction.span)?;
                    charge(product(scratch.operand_count, 4096)?, instruction.span)?;
                }
                if scratch.is_some_and(|s| s.result_capacity > 0) {
                    match &instruction.kind {
                        I::OwnerRecordConstruct { output, .. } | I::OwnerMove { output, .. } => {
                            charge(remap(data_sort(output.ty)?)?, instruction.span)?
                        }
                        I::OwnerFieldTake {
                            parent_out, output, ..
                        } => {
                            charge(remap(data_sort(parent_out.ty)?)?, instruction.span)?;
                            charge(remap(data_sort(output.ty)?)?, instruction.span)?;
                        }
                        I::OwnerFieldInit { parent_out, .. }
                        | I::OwnerFieldReplace { parent_out, .. } => {
                            charge(remap(data_sort(parent_out.ty)?)?, instruction.span)?
                        }
                        _ => {}
                    }
                }
                if let I::Call { callee, .. } | I::ForeignCall { callee, .. } = &instruction.kind {
                    charge(product(callee.len(), 2)?, instruction.span)?;
                }
                if let I::Call { outputs, .. } = &instruction.kind {
                    let spelling = partial_result_spelling(outputs.iter().map(|v| v.ty), names)?;
                    let repeats = outputs.len().checked_add(1).ok_or_else(|| {
                        failure(
                            "partial native LLVM expansion reservation exhausted",
                            instruction.span,
                        )
                    })?;
                    charge(product(spelling, repeats)?, instruction.span)?;
                }
            }
        }
    }
    Ok(reserved)
}
impl NativeTypes {
    fn new_partial(context: &crate::type_context::TypeContext) -> Result<Self, Diagnostic> {
        Self::new_partial_for(context, crate::partial_abi::Target::NativeLittle64)
    }
    fn new_partial_for(
        context: &crate::type_context::TypeContext,
        target: crate::partial_abi::Target,
    ) -> Result<Self, Diagnostic> {
        Self::new_partial_version(context, target, crate::partial_abi::Version::RecordsV1)
    }
    fn new_partial_version(
        context: &crate::type_context::TypeContext,
        target: crate::partial_abi::Target,
        version: crate::partial_abi::Version,
    ) -> Result<Self, Diagnostic> {
        use crate::partial_abi::{PhysicalLayouts, Target};
        if target == Target::NativeLittle64 {
            Target::checked(
                true,
                cfg!(target_endian = "little"),
                usize::BITS,
                std::mem::align_of::<i64>() as u32,
                std::mem::align_of::<f64>() as u32,
            )
            .map_err(partial_failure)?;
        }
        let descriptor = if version == crate::partial_abi::Version::OctetsV2 {
            crate::partial_abi::Descriptor::build_octets_v2(context)
        } else {
            crate::partial_abi::Descriptor::build(context)
        }
        .map_err(partial_failure)?;
        let layouts =
            PhysicalLayouts::build_for(context, target, version).map_err(partial_failure)?;
        let declarations = if version == crate::partial_abi::Version::RecordsV1 {
            PhysicalLayouts::llvm_declarations(context)
        } else {
            PhysicalLayouts::llvm_declarations_for(context, version)
        }
        .map_err(partial_failure)?;
        let mut names = BTreeMap::new();
        let mut members = BTreeMap::new();
        let mut owner_paths = BTreeMap::new();
        let mut record_bytes = BTreeMap::new();
        let mut path_bytes = 0usize;
        for (index, row) in layouts.rows.iter().enumerate().take(context.len()) {
            let ty = context
                .ground_type(index)
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            names.insert(
                ty,
                if version == crate::partial_abi::Version::RecordsV1 {
                    crate::partial_abi::llvm_type(context, ty)
                } else {
                    crate::partial_abi::llvm_type_for(context, ty, version)
                }
                .map_err(partial_failure)?,
            );
            if context.capabilities_of(ty).is_ok_and(|c| c.copy) {
                continue;
            }
            if matches!(
                context.definition_of(ty),
                Ok(crate::type_context::TypeDefinition::Record { .. })
            ) {
                record_bytes.insert(ty, row.bytes);
            }
            let mut found = Vec::with_capacity(row.roots + row.leaves);
            let mut pending = vec![(ty, Vec::<u32>::new())];
            while let Some((current, path)) = pending.pop() {
                if context.capabilities_of(current).is_ok_and(|c| c.copy) {
                    continue;
                }
                let record = matches!(
                    context.definition_of(current),
                    Ok(crate::type_context::TypeDefinition::Record { .. })
                );
                let bytes = std::mem::size_of::<PartialMember>()
                    + (path.len() + usize::from(record)) * 4 * (1 + usize::from(record));
                path_bytes = path_bytes
                    .checked_add(bytes)
                    .filter(|n| *n <= MAX_CHECKED_IR_BYTES)
                    .ok_or_else(|| {
                        failure(
                            "partial ownership path expansion exhausted",
                            Span::default(),
                        )
                    })?;
                let mut token = path.clone();
                if record {
                    token.push(0);
                }
                let revision = record.then(|| {
                    let mut p = path.clone();
                    p.push(1);
                    p
                });
                found.push(PartialMember {
                    ty: current,
                    token,
                    revision,
                });
                if let Ok(crate::type_context::TypeDefinition::Record { fields, .. }) =
                    context.definition_of(current)
                {
                    for (index, field) in fields.iter().enumerate().rev() {
                        let child = context
                            .ground_type(field.ty)
                            .map_err(|e| failure(e.to_string(), Span::default()))?;
                        if context.capabilities_of(child).is_ok_and(|c| c.copy) {
                            continue;
                        }
                        let mut next = path.clone();
                        next.extend([2, index as u32]);
                        pending.push((child, next));
                    }
                }
            }
            owner_paths.insert(
                ty,
                found
                    .iter()
                    .filter(|m| m.revision.is_none())
                    .map(|m| m.token.iter().map(|x| *x as usize).collect())
                    .collect(),
            );
            members.insert(ty, found);
        }
        Ok(Self {
            names,
            declarations,
            owner_paths,
            unions: BTreeMap::new(),
            owners: BTreeSet::new(),
            partial: Some(PartialTypes {
                context: context.clone(),
                descriptor,
                members,
                returned: false,
                record_bytes,
            }),
        })
    }
    fn new_views(
        context: &crate::type_context::TypeContext,
        target: crate::partial_abi::Target,
    ) -> Result<Self, Diagnostic> {
        if context.has_shared_descriptors() {
            return Err(failure(
                "shared descriptors have no native storage contract",
                Span::default(),
            ));
        }
        use crate::type_context::TypeDefinition as D;
        fn size(
            context: &crate::type_context::TypeContext,
            ty: Type,
            depth: usize,
            memo: &mut BTreeMap<Type, usize>,
        ) -> Result<usize, Diagnostic> {
            if let Some(size) = memo.get(&ty) {
                return Ok(*size);
            }
            if depth > 64 {
                return Err(Diagnostic::new(
                    "NV004",
                    "native view type depth exceeds bounded layout contract",
                    Span::default(),
                ));
            }
            let mut bytes = 8usize;
            match context
                .definition_of(ty)
                .map_err(|e| failure(e.to_string(), Span::default()))?
            {
                D::Record { fields, .. } => {
                    bytes = 16;
                    for field in fields {
                        let child = context
                            .ground_type(field.ty)
                            .map_err(|e| failure(e.to_string(), Span::default()))?;
                        bytes = bytes
                            .checked_add(size(context, child, depth + 1, memo)?)
                            .ok_or_else(|| {
                                failure("native view layout size overflow", Span::default())
                            })?;
                    }
                }
                D::TaggedUnion { variants, .. } => {
                    for variant in variants {
                        for field in &variant.fields {
                            let child = context
                                .ground_type(field.ty)
                                .map_err(|e| failure(e.to_string(), Span::default()))?;
                            bytes = bytes
                                .checked_add(size(context, child, depth + 1, memo)?)
                                .ok_or_else(|| {
                                    failure("native view union size overflow", Span::default())
                                })?;
                        }
                    }
                }
                _ => {}
            }
            if bytes > 4096 {
                return Err(Diagnostic::new(
                    "NV004",
                    "native view type product exceeds bounded layout contract",
                    Span::default(),
                ));
            }
            memo.insert(ty, bytes);
            Ok(bytes)
        }
        let mut sizes = BTreeMap::new();
        for index in 0..context.len() {
            size(
                context,
                context
                    .ground_type(index)
                    .map_err(|e| failure(e.to_string(), Span::default()))?,
                0,
                &mut sizes,
            )?;
        }
        let mut raw = context.raw_table();
        let mut unions = BTreeMap::new();
        let mut owners = BTreeSet::new();
        for (index, definition) in raw.types.iter().enumerate() {
            let ty = context
                .ground_type(index)
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            if !context.capabilities_of(ty).is_ok_and(|c| c.copy) {
                owners.insert(ty);
            }
            if let D::TaggedUnion { variants, .. } = definition {
                let payloads = variants
                    .iter()
                    .map(|v| {
                        context
                            .ground_type(v.fields[0].ty)
                            .map_err(|e| failure(e.to_string(), Span::default()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                unions.insert(ty, payloads);
            }
            if let D::Record { fields, .. } = definition
                && fields
                    .iter()
                    .any(|f| matches!(raw.types[f.ty], D::TaggedUnion { .. }))
            {
                return Err(Diagnostic::new(
                    "NV003",
                    "native records containing sums require the separate product/sum storage contract",
                    Span::default(),
                ));
            }
        }
        // The old descriptor describes only actual record/primitive payload storage.
        // Union carriers have a separate private tag/product LLVM representation;
        // their placeholder rows are never ownership or runtime sum authority.
        for definition in &mut raw.types {
            if let D::TaggedUnion { identity, .. } = definition {
                *definition = D::Record {
                    identity: identity.clone(),
                    fields: Vec::new(),
                };
            }
        }
        let payload_context = crate::type_context::TypeContext::validate(&raw, &Default::default())
            .map_err(|e| failure(e.to_string(), Span::default()))?;
        let mut out = Self::new_partial_version(
            &payload_context,
            target,
            crate::partial_abi::Version::OctetsV2,
        )?;
        for ty in unions.keys() {
            out.names.insert(
                *ty,
                format!(
                    "%khan.views.union{}",
                    match ty {
                        Type::Defined(index) => *index,
                        _ => unreachable!(),
                    }
                ),
            );
            out.owner_paths.insert(*ty, Vec::new());
        }
        for (ty, payloads) in &unions {
            out.declarations.push_str(&format!(
                "{} = type {{ i32, {} }}\n",
                out.ty(*ty),
                payloads
                    .iter()
                    .map(|t| out.ty(*t))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out.unions = unions;
        out.owners = owners;
        Ok(out)
    }
    fn new(context: &crate::type_context::TypeContext) -> Result<Self, Diagnostic> {
        use crate::type_context::TypeDefinition;
        let mut names = BTreeMap::new();
        for index in 0..context.len() {
            let value = context
                .ground_type(index)
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            let name = match context
                .definition_of(value)
                .map_err(|e| failure(e.to_string(), Span::default()))?
            {
                TypeDefinition::Primitive(t) => scalar_ty(*t).to_owned(),
                TypeDefinition::Record { .. } => {
                    let hash = context
                        .hash_of(value)
                        .map_err(|e| failure(e.to_string(), Span::default()))?;
                    format!(
                        "%khan_record_{}",
                        hash.iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>()
                    )
                }
                _ => {
                    return Err(failure(
                        "native LLVM currently admits scalar/resource and verified record descriptors only",
                        Span::default(),
                    ));
                }
            };
            names.insert(value, name);
        }
        // Acyclic nominal metadata does not by itself bound its physical
        // by-value expansion. Charge each child occurrence before rendering.
        let mut sizes = vec![None; context.len()];
        for index in 0..context.len() {
            let mut pending = vec![(index, false)];
            while let Some((current, children_ready)) = pending.pop() {
                if sizes[current].is_some() {
                    continue;
                }
                let value = context
                    .ground_type(current)
                    .map_err(|e| failure(e.to_string(), Span::default()))?;
                let definition = context
                    .definition_of(value)
                    .map_err(|e| failure(e.to_string(), Span::default()))?;
                match definition {
                    TypeDefinition::Primitive(_) => sizes[current] = Some(8usize),
                    TypeDefinition::Record { fields, .. } if !children_ready => {
                        pending.push((current, true));
                        pending.extend(
                            fields
                                .iter()
                                .filter(|f| sizes[f.ty].is_none())
                                .map(|f| (f.ty, false)),
                        );
                    }
                    TypeDefinition::Record { fields, .. } => {
                        let bytes = fields
                            .iter()
                            .try_fold(8usize, |total, field| {
                                total
                                    .checked_add(
                                        sizes[field.ty]
                                            .expect("validated acyclic child was visited"),
                                    )
                                    .filter(|bytes| *bytes <= 16 * 1024 * 1024)
                            })
                            .ok_or_else(|| {
                                failure(
                                    "native record physical expansion allowance exhausted",
                                    Span::default(),
                                )
                            })?;
                        sizes[current] = Some(bytes);
                    }
                    _ => {
                        return Err(failure(
                            "unsupported native type descriptor",
                            Span::default(),
                        ));
                    }
                }
            }
        }
        let mut declarations = String::new();
        for index in 0..context.len() {
            let value = context
                .ground_type(index)
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            if let TypeDefinition::Record { fields, .. } = context
                .definition_of(value)
                .map_err(|e| failure(e.to_string(), Span::default()))?
            {
                let fields = fields
                    .iter()
                    .map(|field| {
                        context
                            .ground_type(field.ty)
                            .map(|ty| names[&ty].clone())
                            .map_err(|e| failure(e.to_string(), Span::default()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                declarations.push_str(&format!(
                    "{} = type {{ {} }}\n",
                    names[&value],
                    fields.join(", ")
                ));
            }
        }
        let mut owner_paths = BTreeMap::new();
        let mut path_bytes = 0usize;
        for index in 0..context.len() {
            let value = context
                .ground_type(index)
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            if context
                .capabilities_of(value)
                .map_err(|e| failure(e.to_string(), Span::default()))?
                .copy
            {
                continue;
            }
            let shape = context
                .ownership_shape(value, Default::default())
                .map_err(|e| failure(e.to_string(), Span::default()))?;
            // Bound all persistent occurrence-path storage before expanding any
            // path. The conservative depth bound is the shape API's 256 nodes.
            path_bytes = shape
                .leaf_count()
                .checked_mul(256 * std::mem::size_of::<usize>() + std::mem::size_of::<Vec<usize>>())
                .and_then(|bytes| path_bytes.checked_add(bytes))
                .filter(|bytes| *bytes <= 16 * 1024 * 1024)
                .ok_or_else(|| {
                    failure(
                        "native ownership path expansion allowance exhausted",
                        Span::default(),
                    )
                })?;
            owner_paths.insert(value, shape.leaf_paths());
        }
        Ok(Self {
            names,
            declarations,
            owner_paths,
            partial: None,
            unions: BTreeMap::new(),
            owners: BTreeSet::new(),
        })
    }
    fn ty(&self, value: Type) -> String {
        self.names[&value].clone()
    }
    fn results(&self, values: &[InterfaceSort]) -> Result<String, Diagnostic> {
        Ok(match values {
            [] => "void".into(),
            [value] => self.ty(data_sort(*value)?),
            _ => {
                let mut result = String::from("{ ");
                for (index, &sort) in values.iter().enumerate() {
                    if index != 0 {
                        result.push_str(", ");
                    }
                    result.push_str(&self.ty(data_sort(sort)?));
                }
                result.push_str(" }");
                result
            }
        })
    }
}

pub fn emit_llvm(program: &CheckedProgram, entry: Option<&str>) -> Result<String, Diagnostic> {
    reject_cpu_checked(program)?;
    let kir = crate::kir::lower(program)?;
    emit_verified_llvm(&kir, entry)
}

/// Private, opt-in scalar-dwarf-native-v1. A basename is debugger identity,
/// not filesystem authority; exact source must match the compiler-owned witness.
pub fn emit_debug_llvm(
    program: &CheckedProgram,
    entry: &str,
    source: &str,
    source_basename: &str,
) -> Result<String, Diagnostic> {
    reject_cpu_checked(program)?;
    debug::validate_source(program, source, source_basename)?;
    let kir = crate::kir::lower(program)?;
    let mut debug = debug::DebugInfo::new(program, &kir, source, source_basename)?;
    emit_module_selected_contract(
        &kir,
        Some(entry),
        false,
        None,
        None,
        None,
        EmissionContract::ScalarDebug(&mut debug),
    )
}

pub fn emit_verified_llvm(
    program: &crate::kir::VerifiedProgram,
    entry: Option<&str>,
) -> Result<String, Diagnostic> {
    reject_cpu_verified(program)?;
    if program.program().profile.is_shared() {
        return shared::emit(program, entry);
    }
    emit_module(program, entry, false, None)
}

/// Original schema 4 emission only: no native registration or public aggregate ABI.
pub struct PartialWasmEmission {
    pub llvm_ir: String,
    pub layout_sha256: String,
}
pub fn returned_wasm_layout_sha256(
    program: &crate::kir::VerifiedProgram,
) -> Result<String, Diagnostic> {
    reject_cpu_verified(program)?;
    if program.program().profile != crate::check::LanguageProfile::ReturnedLoansExperiment0 {
        return Err(failure(
            "returned-loans-wasm-v2 requires its exact source profile",
            Span::default(),
        ));
    }
    let descriptor = crate::partial_abi::Descriptor::build_octets_v2(program.type_context())
        .map_err(partial_failure)?;
    Ok(descriptor
        .digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
/// Versioned private resource-Wasm contract. Only scalar exports leave the instance.
pub fn emit_returned_wasm_llvm(
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
) -> Result<PartialWasmEmission, Diagnostic> {
    let digest = returned_wasm_layout_sha256(program)?;
    emit_record_wasm_llvm(program, exports, digest)
}
pub fn uses_partial_storage(program: &crate::kir::VerifiedProgram) -> bool {
    use crate::kir::InstructionKind as I;
    program
        .program()
        .functions
        .iter()
        .flat_map(|f| &f.blocks)
        .flat_map(|b| &b.instructions)
        .any(|i| {
            matches!(
                i.kind,
                I::OwnerFieldTake { .. } | I::OwnerFieldInit { .. } | I::OwnerFieldReplace { .. }
            )
        })
}
/// NUL cannot occur in a checked source identifier, so wrappers cannot collide
/// with ordinary body symbols, including adversarial prefix-shaped source names.
pub fn partial_wasm_export_symbol(name: &str) -> String {
    format!(
        "khan_00{}",
        name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
    )
}
pub fn partial_wasm_layout_sha256(
    program: &crate::kir::VerifiedProgram,
) -> Result<String, Diagnostic> {
    reject_cpu_verified(program)?;
    if program.program().profile.is_active_variants() {
        return Err(failure(
            "active-variants-reference-v1 has no schema4 partial Wasm layout identity",
            Span::default(),
        ));
    }
    if program.program().profile.is_text_bytes() {
        return Err(Diagnostic::new(
            "TX900",
            "text-bytes profile has no admitted legacy Wasm layout identity",
            Span::default(),
        ));
    }

    let descriptor =
        crate::partial_abi::Descriptor::build(program.type_context()).map_err(partial_failure)?;
    Ok(descriptor
        .digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
/// Explicit schema-5 authority; legacy Wasm emitters retain their original gate.
pub fn text_wasm_layout_sha256(
    program: &crate::kir::VerifiedProgram,
) -> Result<String, Diagnostic> {
    reject_cpu_verified(program)?;
    if program.program().profile != crate::check::LanguageProfile::TextBytesExperiment0 {
        return Err(Diagnostic::new(
            "TX900",
            "Text/Bytes Wasm requires the exact text-bytes profile",
            Span::default(),
        ));
    }
    let descriptor = crate::partial_abi::Descriptor::build_octets_v2(program.type_context())
        .map_err(partial_failure)?;
    Ok(descriptor
        .digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
pub fn emit_text_wasm_llvm(
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
) -> Result<PartialWasmEmission, Diagnostic> {
    let digest = text_wasm_layout_sha256(program)?;
    emit_record_wasm_llvm(program, exports, digest)
}

/// Separate standalone lexical ABI. Existing Wasm schemas cannot select this path.
pub fn emit_views_wasm_llvm(
    program: &CheckedProgram,
    exports: &[String],
) -> Result<PartialWasmEmission, Diagnostic> {
    reject_cpu_checked(program)?;
    if !matches!(
        program.profile(),
        crate::check::LanguageProfile::TextViewsExperiment0
            | crate::check::LanguageProfile::TextViewsVariantsExperiment0
    ) || program.source_witness().is_none()
        || program
            .source_witness()
            .is_some_and(|w| w.root_id().is_some())
    {
        return Err(Diagnostic::new(
            "WV001",
            "lexical Wasm requires original checked standalone view source",
            Span::default(),
        ));
    }
    let ir = crate::kir::lower(program)?;
    crate::kir::reject_foreign_calls(&ir, None, "lexical Wasm")?;
    let mut seen = BTreeSet::new();
    for name in exports {
        let f = ir
            .program()
            .functions
            .iter()
            .find(|f| &f.name == name)
            .ok_or_else(|| failure("unknown lexical Wasm export", Span::default()))?;
        let terminal =
            name == "main" && f.inputs.is_empty() && f.outputs.iter().any(|t| !t.is_scalar());
        if !seen.insert(name)
            || !ir.export_eligible(name)
            || (!terminal
                && (f.outputs.len() > 1
                    || !f.inputs.iter().chain(&f.outputs).all(|t| t.is_scalar())))
        {
            return Err(failure(
                "lexical Wasm exports require unique eligible scalar interfaces",
                Span::default(),
            ));
        }
    }
    let names = NativeTypes::new_views(ir.type_context(), crate::partial_abi::Target::WasmMvp32)?;
    let layout_sha256 = names
        .partial
        .as_ref()
        .unwrap()
        .descriptor
        .digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let llvm_ir = emit_module_selected_contract(
        &ir,
        None,
        true,
        None,
        None,
        Some(exports),
        EmissionContract::LexicalViews,
    )?;
    Ok(PartialWasmEmission {
        llvm_ir,
        layout_sha256,
    })
}
pub fn emit_partial_wasm_llvm(
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
) -> Result<PartialWasmEmission, Diagnostic> {
    reject_cpu_verified(program)?;
    if !uses_partial_storage(program) {
        return Err(Diagnostic::new(
            "B008",
            "partial Wasm mode requires verified partial storage operations",
            Span::default(),
        ));
    }
    let digest = partial_wasm_layout_sha256(program)?;
    emit_record_wasm_llvm(program, exports, digest)
}
fn emit_record_wasm_llvm(
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
    layout_sha256: String,
) -> Result<PartialWasmEmission, Diagnostic> {
    crate::kir::reject_foreign_calls(program, None, "partial Wasm")?;
    let mut seen = std::collections::BTreeSet::new();
    for name in exports {
        let f = program
            .program()
            .functions
            .iter()
            .find(|f| &f.name == name)
            .ok_or_else(|| {
                Diagnostic::new(
                    "B008",
                    "unknown partial Wasm export function",
                    Span::default(),
                )
            })?;
        if !seen.insert(name)
            || !program.export_eligible(name)
            || f.outputs.len() > 1
            || !f.inputs.iter().chain(&f.outputs).all(|t| t.is_scalar())
        {
            return Err(Diagnostic::new(
                "B008",
                "partial Wasm exports require unique eligible scalar interfaces",
                Span::default(),
            ));
        }
    }
    let llvm_ir = emit_module_selected(program, None, true, None, None, Some(exports))?;
    Ok(PartialWasmEmission {
        llvm_ir,
        layout_sha256,
    })
}

pub(crate) fn emit_library_llvm(
    program: &crate::kir::VerifiedProgram,
) -> Result<String, Diagnostic> {
    emit_module(program, None, true, None)
}

/// Recoverable local JIT emission. Only checked original scalar source entries
/// may cross the uniform bit-cell ABI; resource values remain internal.
pub fn emit_checked_llvm(program: &CheckedProgram, entry: &str) -> Result<String, Diagnostic> {
    reject_cpu_checked(program)?;
    crate::jit_metadata::admit(program)?;
    let original = program
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .ok_or_else(|| {
            failure(
                "checked JIT entry is not an original source declaration",
                Span::default(),
            )
        })?;
    if program.jit_leaf_module_origin
        || program
            .generics()
            .is_some_and(|p| p.instances().iter().any(|i| i.symbol() == entry))
    {
        return Err(failure(
            "checked JIT entry requires an original standalone source declaration",
            original.span,
        ));
    }
    let signature = program
        .signatures()
        .get(entry)
        .ok_or_else(|| failure("missing checked JIT signature", original.span))?;
    if signature
        .inputs
        .iter()
        .chain(&signature.outputs)
        .any(|t| !t.is_scalar())
    {
        return Err(failure(
            "checked JIT entry requires scalar parameters and results",
            original.span,
        ));
    }
    emit_checked_verified_llvm(program, entry, original.span)
}

/// Caller must establish the original source/package entry authority before use.
pub(crate) fn emit_checked_verified_llvm(
    program: &CheckedProgram,
    entry: &str,
    entry_span: Span,
) -> Result<String, Diagnostic> {
    if entry.len() > 128
        || entry_span.start > u32::MAX as usize
        || entry_span.end > u32::MAX as usize
    {
        return Err(failure(
            "checked JIT wrapper allowance exhausted",
            entry_span,
        ));
    }
    emit_checked_entries(program, &[(entry.to_string(), entry_span)], false)
}

/// A generation has one set of internal functions and one private wrapper per
/// admitted source entry. Entry authority is established by the JIT caller.
pub(crate) fn emit_checked_generation_llvm(
    program: &CheckedProgram,
    entries: &[(String, Span)],
) -> Result<String, Diagnostic> {
    emit_checked_entries(program, entries, true)
}

/// Private compiler output. Dependency signatures include ownership modes even
/// though those modes have no additional LLVM parameter representation.
#[derive(Debug)]
pub(crate) struct CheckedBatchEmission {
    pub(crate) ir: String,
    pub(crate) external_dependencies: BTreeMap<String, crate::check::Signature>,
}

/// Admission of the entire actual candidate precedes planning and cache lookup.
/// This never accepts a sliced or caller-reverified KIR certificate.
pub(crate) fn admit_checked_batch_candidate(program: &CheckedProgram) -> Result<(), Diagnostic> {
    reject_cpu_checked(program)?;
    crate::jit_metadata::admit(program)?;
    admit_checked(&program.typed_ir)?;
    if program.typed_ir.program().profile.is_shared() {
        return shared::admit_checked(program);
    }
    if program
        .program()
        .functions
        .iter()
        .any(|f| f.kind == crate::ast::FunctionKind::ExternC)
    {
        return Err(failure(
            "checked JIT foreign declarations are unsupported",
            Span::default(),
        ));
    }
    // Whole logical expansion remains an admission gate, including prospective
    // scalar wrappers, even when the later selection is empty. No names, KIR or
    // checked source are cloned during this traversal.
    let mut reservation = reserve_checked_expansion(program, &[])?;
    for source in &program.program().functions {
        if program
            .signatures()
            .get(&source.name)
            .is_some_and(|signature| {
                signature
                    .inputs
                    .iter()
                    .chain(&signature.outputs)
                    .all(|t| t.is_scalar())
            })
        {
            reservation = reservation
                .checked_add(16_384 + source.name.len() * 4)
                .filter(|bytes| *bytes <= MAX_CHECKED_IR_BYTES)
                .ok_or_else(|| {
                    failure(
                        "checked JIT LLVM expansion reservation exhausted",
                        source.span,
                    )
                })?;
        }
    }
    Ok(())
}

// The actual checked source borrow stays alive through normalized verification
// and rendering. Selection cannot replace the source authority with raw KIR.
struct CheckedBatchSelection<'a> {
    program: &'a CheckedProgram,
    definitions: &'a BTreeSet<String>,
    external_dependencies: BTreeMap<&'a str, &'a crate::check::Signature>,
}

pub(crate) fn emit_checked_batch_llvm(
    program: &CheckedProgram,
    definitions: &BTreeSet<String>,
    entries: &[(String, Span)],
) -> Result<CheckedBatchEmission, Diagnostic> {
    admit_checked_batch_candidate(program)?;
    let span = entries.first().map(|(_, span)| *span).unwrap_or_default();
    if definitions.len() > 128
        || entries.len() > 128
        || entries.iter().any(|(name, span)| {
            name.len() > 128 || span.start > u32::MAX as usize || span.end > u32::MAX as usize
        })
    {
        return Err(failure(
            "checked JIT selection/wrapper allowance exhausted",
            span,
        ));
    }
    let functions: BTreeMap<_, _> = program
        .typed_ir
        .program()
        .functions
        .iter()
        .map(|function| (function.name.as_str(), function))
        .collect();
    for name in definitions {
        if !functions.contains_key(name.as_str()) {
            return Err(failure(
                "checked JIT selection contains an unknown concrete function",
                span,
            ));
        }
    }
    let mut seen = BTreeSet::new();
    for (entry, span) in entries {
        if !seen.insert(entry.as_str()) {
            return Err(failure("duplicate checked JIT entry", *span));
        }
        if !definitions.contains(entry) {
            return Err(failure(
                "checked JIT wrapper requires a selected definition",
                *span,
            ));
        }
        if program.jit_leaf_module_origin
            || program.generics().is_some_and(|p| {
                p.instances()
                    .iter()
                    .any(|instance| instance.symbol() == entry)
            })
        {
            return Err(failure(
                "checked JIT entry requires an original standalone source declaration",
                *span,
            ));
        }
        if !program
            .program()
            .functions
            .iter()
            .any(|source| source.name == *entry)
        {
            return Err(failure(
                "checked JIT entry is not an original source declaration",
                *span,
            ));
        }
        let target = functions[entry.as_str()];
        if target
            .inputs
            .iter()
            .chain(&target.outputs)
            .any(|t| !t.is_scalar())
        {
            return Err(failure(
                "checked JIT entry requires scalar parameters and results",
                *span,
            ));
        }
    }
    if program.typed_ir.program().profile.is_shared() {
        return Ok(CheckedBatchEmission {
            ir: shared::emit_checked(program, entries, true, true)?,
            external_dependencies: BTreeMap::new(),
        });
    }
    let mut external_dependencies = BTreeMap::new();
    for function in functions.values() {
        // Retain exact physical/source contracts, including ownership modes.
        let signature = program
            .signatures()
            .get(&function.name)
            .ok_or_else(|| failure("missing checked JIT function signature", span))?;
        if signature.inputs != function.inputs
            || signature.outputs != function.outputs
            || signature.modes != function.input_modes
        {
            return Err(failure("checked JIT concrete signature mismatch", span));
        }
        for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let crate::kir::InstructionKind::Call { callee, .. } = &instruction.kind {
                if !functions.contains_key(callee.as_str()) {
                    return Err(failure(
                        "missing checked JIT concrete callee",
                        instruction.span,
                    ));
                }
                if definitions.contains(&function.name) && !definitions.contains(callee) {
                    let signature = program.signatures().get(callee).ok_or_else(|| {
                        failure("missing checked JIT callee signature", instruction.span)
                    })?;
                    external_dependencies.insert(callee.as_str(), signature);
                }
            }
        }
    }
    // A selected recursive component cannot bind one of its members from a
    // previous batch. Bounded iterative traversal uses at most 128 vertices.
    let mut visited: BTreeSet<_> = external_dependencies.keys().copied().collect();
    let mut pending: Vec<_> = external_dependencies.keys().copied().collect();
    while let Some(name) = pending.pop() {
        if definitions.contains(name) {
            return Err(failure(
                "checked JIT selection splits a recursive component",
                span,
            ));
        }
        for instruction in functions[name]
            .blocks
            .iter()
            .flat_map(|block| &block.instructions)
        {
            if let crate::kir::InstructionKind::Call { callee, .. } = &instruction.kind
                && visited.insert(callee.as_str())
            {
                pending.push(callee.as_str());
            }
        }
    }
    let reservation = reserve_checked_expansion_selected(
        program,
        entries,
        Some(definitions),
        external_dependencies.len(),
    )?;
    let selection = CheckedBatchSelection {
        program,
        definitions,
        external_dependencies,
    };
    let mut spans = program
        .program()
        .functions
        .iter()
        .map(|source| (source.name.clone(), source.span))
        .collect::<BTreeMap<_, _>>();
    let wrappers = entries
        .iter()
        .map(|(name, span)| {
            spans.insert(name.clone(), *span);
            CheckedWrapper {
                entry: name.clone(),
                span: *span,
                symbol: checked_wrapper_symbol(name),
            }
        })
        .collect();
    let ir = emit_module_selected(
        &selection.program.typed_ir,
        None,
        false,
        Some(CheckedEmission {
            wrappers,
            spans,
            reservation,
        }),
        Some(&selection),
        None,
    )?;
    Ok(CheckedBatchEmission {
        ir,
        external_dependencies: selection
            .external_dependencies
            .into_iter()
            .map(|(name, signature)| (name.to_string(), signature.clone()))
            .collect(),
    })
}

pub(crate) fn checked_wrapper_symbol(entry: &str) -> String {
    format!(
        "khan_jit_entry_{}",
        entry
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

fn emit_checked_entries(
    program: &CheckedProgram,
    entries: &[(String, Span)],
    generation: bool,
) -> Result<String, Diagnostic> {
    reject_cpu_checked(program)?;
    crate::jit_metadata::admit(program)?;
    let entry_span = entries.first().map(|(_, span)| *span).unwrap_or_default();
    if entries.len() > 128
        || entries.iter().any(|(entry, span)| {
            entry.len() > 128 || span.start > u32::MAX as usize || span.end > u32::MAX as usize
        })
    {
        return Err(failure(
            "checked JIT wrapper allowance exhausted",
            entry_span,
        ));
    }
    // Reserve output expansion while every source/KIR object is still borrowed.
    // The following catalog and normalization allocations happen only on success.
    admit_checked(&program.typed_ir)?;
    if program.typed_ir.program().profile.is_shared() {
        return shared::emit_checked(program, entries, generation, false);
    }
    let reservation = reserve_checked_expansion(program, entries)?;
    let mut seen = std::collections::BTreeSet::new();
    for (entry, span) in entries {
        if !seen.insert(entry.as_str()) {
            return Err(failure("duplicate checked JIT entry", *span));
        }
    }
    if program
        .program()
        .functions
        .iter()
        .any(|f| f.kind == crate::ast::FunctionKind::ExternC)
    {
        return Err(failure(
            "checked JIT foreign declarations are unsupported",
            entry_span,
        ));
    }
    if program.program().functions.len() > 128
        || entry_span.start > u32::MAX as usize
        || entry_span.end > u32::MAX as usize
        || program.program().functions.iter().any(|f| {
            f.name.len() > 128 || f.span.start > u32::MAX as usize || f.span.end > u32::MAX as usize
        })
    {
        return Err(failure(
            "checked JIT original source metadata allowance exhausted",
            entry_span,
        ));
    }
    for (entry, span) in entries {
        let target = program
            .typed_ir
            .program()
            .functions
            .iter()
            .find(|f| f.name == *entry)
            .ok_or_else(|| failure("missing checked JIT physical entry", *span))?;
        if target
            .inputs
            .iter()
            .chain(&target.outputs)
            .any(|t| !t.is_scalar())
        {
            return Err(failure(
                "checked JIT entry requires scalar parameters and results",
                *span,
            ));
        }
    }
    if entries.is_empty() {
        return Ok(String::new());
    }
    let mut spans: std::collections::BTreeMap<_, _> = program
        .program()
        .functions
        .iter()
        .map(|f| (f.name.clone(), f.span))
        .collect();
    let wrappers = entries
        .iter()
        .map(|(entry, span)| {
            spans.insert(entry.clone(), *span);
            let wrapper = if generation {
                checked_wrapper_symbol(entry)
            } else {
                "khan_jit_entry".into()
            };
            CheckedWrapper {
                entry: entry.clone(),
                span: *span,
                symbol: wrapper,
            }
        })
        .collect();
    emit_module(
        &program.typed_ir,
        None,
        true,
        Some(CheckedEmission {
            wrappers,
            spans,
            reservation,
        }),
    )
}

fn admit_checked(program: &crate::kir::VerifiedProgram) -> Result<(), Diagnostic> {
    reject_cpu_verified(program)?;
    if !program.program().profile.is_shared()
        && (program.program().profile.is_data()
            || program
                .program()
                .types
                .types
                .iter()
                .any(|t| !matches!(t, crate::type_context::TypeDefinition::Primitive(_))))
    {
        return Err(failure(
            "checked JIT does not yet admit nominal data descriptors",
            Span::default(),
        ));
    }
    let mut blocks = 0usize;
    let mut instructions = 0usize;
    let mut metadata = 0usize;
    if program.program().functions.len() > 128 || program.program().source_interfaces.len() > 128 {
        return Err(failure(
            "checked JIT function allowance exhausted",
            Span::default(),
        ));
    }
    for f in &program.program().functions {
        blocks = blocks
            .checked_add(f.blocks.len())
            .ok_or_else(|| failure("checked JIT block allowance exhausted", Span::default()))?;
        if f.inputs.len() + f.outputs.len() > 32 || f.name.len() > 128 {
            return Err(failure(
                "checked JIT frame/signature allowance exhausted",
                Span::default(),
            ));
        }
        metadata = metadata.saturating_add(f.name.len());
        let mut values = 0usize;
        for (value, names) in &f.source_names {
            if names.len() > 32 || names.iter().any(|n| n.len() > 128) {
                return Err(failure(
                    "checked JIT source-name allowance exhausted",
                    Span::default(),
                ));
            }
            if value.0 >= 256 {
                return Err(failure(
                    "checked JIT SSA/frame allowance exhausted",
                    Span::default(),
                ));
            }
            metadata = metadata.saturating_add(names.iter().map(String::len).sum::<usize>());
        }
        for b in &f.blocks {
            if b.parameters.iter().any(|v| v.id.0 >= 256) {
                return Err(failure(
                    "checked JIT SSA identifier allowance exhausted",
                    Span::default(),
                ));
            }
            values = values.saturating_add(b.parameters.len());
            instructions = instructions.saturating_add(b.instructions.len());
            for i in &b.instructions {
                if i.span.start > u32::MAX as usize || i.span.end > u32::MAX as usize {
                    return Err(failure(
                        "checked JIT source span allowance exhausted",
                        i.span,
                    ));
                }
                let outputs = i.kind.outputs();
                if outputs.iter().any(|v| v.id.0 >= 256) {
                    return Err(failure(
                        "checked JIT SSA identifier allowance exhausted",
                        i.span,
                    ));
                }
                values = values.saturating_add(outputs.len());
                if matches!(i.kind, crate::kir::InstructionKind::ForeignCall { .. }) {
                    return Err(failure("checked JIT foreign calls are unsupported", i.span));
                }
            }
            if let crate::kir::Terminator::Trap { span } = b.terminator
                && (span.start > u32::MAX as usize || span.end > u32::MAX as usize)
            {
                return Err(failure("checked JIT source span allowance exhausted", span));
            }
        }
        if values > 256 {
            return Err(failure(
                "checked JIT SSA/frame allowance exhausted",
                Span::default(),
            ));
        }
    }
    if blocks > 4096 || instructions > 32768 || metadata > 1_048_576 {
        return Err(failure(
            "checked JIT module allowance exhausted",
            Span::default(),
        ));
    }
    if !crate::kir::foreign_prototypes(program).is_empty() {
        return Err(failure(
            "checked JIT foreign declarations are unsupported",
            Span::default(),
        ));
    }
    Ok(())
}

const MAX_CHECKED_IR_BYTES: usize = 16 * 1024 * 1024;

fn reserve_checked_expansion(
    program: &CheckedProgram,
    entries: &[(String, Span)],
) -> Result<usize, Diagnostic> {
    reserve_checked_expansion_selected(program, entries, None, 0)
}

fn reserve_checked_expansion_selected(
    program: &CheckedProgram,
    entries: &[(String, Span)],
    definitions: Option<&BTreeSet<String>>,
    external_declarations: usize,
) -> Result<usize, Diagnostic> {
    let span = entries.first().map(|(_, span)| *span).unwrap_or_default();
    let mut reserved = 0usize;
    let mut charge = |count: usize, unit: usize| -> Result<(), Diagnostic> {
        let bytes = count
            .checked_mul(unit)
            .and_then(|bytes| reserved.checked_add(bytes))
            .filter(|bytes| *bytes <= MAX_CHECKED_IR_BYTES)
            .ok_or_else(|| failure("checked JIT LLVM expansion reservation exhausted", span))?;
        reserved = bytes;
        Ok(())
    };
    // These are conservative logical rendered-byte reservations, not allocator
    // or RSS estimates. Admission has already bounded names to 128 UTF-8 bytes,
    // spans to 10 decimal digits, original SSA identifiers below 256, each
    // signature to 32 combined scalars, and blocks/instructions to 4096/32768.
    // At most 96 fresh identifiers per instruction/normalized block therefore
    // need at most 7 decimal digits; hex symbols need at most 262 bytes.
    // A 32-member result type needs at most 258 bytes. Its 32 extractvalue or
    // insertvalue lines take under 11 KiB. 16 KiB also covers instruction fuel,
    // depth/status guards and neutral returns, or a terminator plus its guard.
    // Phi prefixes/entry inputs use 64 bytes per declared value, and each actual
    // incoming argument another 64 bytes. Parallel edges preserve their argument
    // count but add two prospective blocks, charged before normalization clones.
    charge(1, 4096)?; // All callback declarations and module header.
    charge(external_declarations, 4096)?; // Exact checked callee declarations.
    charge(entries.len(), 16_384)?; // Up to 32 input/output bit-cell conversions.
    for (name, _) in entries {
        charge(name.len(), 4)?;
    }
    for source in &program.program().functions {
        charge(source.name.len(), 4)?;
    }
    for name in program.typed_ir.program().source_interfaces.keys() {
        charge(name.len(), 4)?;
    }
    for function in &program.typed_ir.program().functions {
        if definitions.is_some_and(|names| !names.contains(&function.name)) {
            continue;
        }
        charge(1, 4096)?; // Function signature, prologue and parameter spelling.
        charge(function.name.len(), 4)?;
        for names in function.source_names.values() {
            for name in names {
                charge(name.len(), 4)?;
            }
        }
        for block in &function.blocks {
            charge(1, 16_384)?;
            charge(block.parameters.len(), 64)?;
            for instruction in &block.instructions {
                charge(1, 16_384)?;
                // Outputs is a bounded, transient value list; no IR/catalog/name
                // data is cloned by this reservation traversal.
                charge(instruction.kind.outputs().len(), 64)?;
            }
            match &block.terminator {
                crate::kir::Terminator::CpuInvoke { .. }
                | crate::kir::Terminator::CpuFailure { .. } => {
                    return Err(cpu_unsupported(Span::default()));
                }
                crate::kir::Terminator::TagSwitch { .. } => {
                    return Err(failure(
                        "tag switch native contract is closed",
                        Span::default(),
                    ));
                }
                crate::kir::Terminator::Jump(edge) => charge(edge.arguments.len(), 64)?,
                crate::kir::Terminator::Branch {
                    then_edge,
                    else_edge,
                    ..
                } => {
                    charge(then_edge.arguments.len(), 64)?;
                    charge(else_edge.arguments.len(), 64)?;
                    if then_edge.target == else_edge.target {
                        charge(2, 16_384)?;
                    }
                }
                crate::kir::Terminator::Return(_) | crate::kir::Terminator::Trap { .. } => {}
            }
        }
    }
    Ok(reserved)
}

struct CheckedWrapper {
    entry: String,
    span: Span,
    symbol: String,
}
struct CheckedEmission {
    wrappers: Vec<CheckedWrapper>,
    spans: std::collections::BTreeMap<String, Span>,
    reservation: usize,
}

fn emit_module(
    program: &crate::kir::VerifiedProgram,
    entry: Option<&str>,
    internal: bool,
    checked: Option<CheckedEmission>,
) -> Result<String, Diagnostic> {
    emit_module_selected(program, entry, internal, checked, None, None)
}

fn emit_module_selected(
    program: &crate::kir::VerifiedProgram,
    entry: Option<&str>,
    internal: bool,
    checked: Option<CheckedEmission>,
    selection: Option<&CheckedBatchSelection<'_>>,
    wasm_exports: Option<&[String]>,
) -> Result<String, Diagnostic> {
    emit_module_selected_contract(
        program,
        entry,
        internal,
        checked,
        selection,
        wasm_exports,
        EmissionContract::Standard,
    )
}

pub fn emit_views_llvm(program: &CheckedProgram, entry: &str) -> Result<String, Diagnostic> {
    emit_views_llvm_with_limits(program, entry, &NativeViewLimits::default())
}
#[derive(Clone, Debug)]
pub struct NativeViewLimits {
    pub max_heap_bytes: usize,
    pub max_owners: usize,
    pub max_views: usize,
    pub max_work: usize,
}
impl Default for NativeViewLimits {
    fn default() -> Self {
        Self {
            max_heap_bytes: 16 * 1024 * 1024,
            max_owners: 4096,
            max_views: 1024,
            max_work: 262_144,
        }
    }
}
pub fn emit_views_llvm_with_limits(
    program: &CheckedProgram,
    entry: &str,
    limits: &NativeViewLimits,
) -> Result<String, Diagnostic> {
    reject_cpu_checked(program)?;
    if limits.max_heap_bytes > 16 * 1024 * 1024
        || limits.max_owners > 4096
        || limits.max_views == 0
        || limits.max_views > 1024
        || limits.max_work > 262_144
    {
        return Err(Diagnostic::new(
            "NV002",
            "native view ceilings exceed the fixed contract",
            Span::default(),
        ));
    }
    if !matches!(
        program.profile(),
        crate::check::LanguageProfile::TextViewsExperiment0
            | crate::check::LanguageProfile::TextViewsVariantsExperiment0
    ) || program.source_witness().is_none()
        || program
            .source_witness()
            .is_some_and(|w| w.root_id().is_some())
    {
        return Err(Diagnostic::new(
            "NV001",
            "native views require original checked view source and their explicit contract",
            Span::default(),
        ));
    }
    let ir = crate::kir::lower(program)?;
    crate::kir::reject_foreign_calls(&ir, None, "native lexical views")?;
    let mut text = emit_module_selected_contract(
        &ir,
        Some(entry),
        false,
        None,
        None,
        None,
        EmissionContract::LexicalViews,
    )?;
    text = text.replace(
        "declare i64 @khan_partial_types_register_views_v1(ptr, i64)",
        "declare i64 @khan_partial_types_register_views_v1(ptr, i64, i64, i64, i64, i64)",
    );
    if let Some(line) = text
        .lines()
        .find(|l| l.contains("%partial_context = call i64 @khan_partial_types_register_views_v1"))
    {
        let old = line.to_owned();
        let new = old.strip_suffix(')').unwrap().to_owned()
            + &format!(
                ", i64 {}, i64 {}, i64 {}, i64 {})",
                limits.max_heap_bytes, limits.max_owners, limits.max_views, limits.max_work
            );
        text = text.replace(&old, &new);
    }
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"KHAN-LEXICAL-OCTETS-NATIVE-V1\0");
    digest.update(program.profile().name());
    for unit in program.source_witness().unwrap().raw_sources() {
        digest.update((unit.text().len() as u64).to_le_bytes());
        digest.update(unit.text());
    }
    digest.update(text.as_bytes());
    let hash = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    text.push_str(&format!(
        "; lexical native source/layout/helper/limits sha256 {hash}\n"
    ));
    Ok(text)
}

enum EmissionContract<'a, 'source> {
    Standard,
    LexicalViews,
    ScalarDebug(&'a mut debug::DebugInfo<'source>),
}

fn emit_module_selected_contract(
    program: &crate::kir::VerifiedProgram,
    entry: Option<&str>,
    internal: bool,
    checked: Option<CheckedEmission>,
    selection: Option<&CheckedBatchSelection<'_>>,
    wasm_exports: Option<&[String]>,
    contract: EmissionContract<'_, '_>,
) -> Result<String, Diagnostic> {
    reject_cpu_verified(program)?;
    if program.program().profile.is_shared() {
        return Err(failure(
            "source sharing has no admitted native/Wasm execution contract",
            Span::default(),
        ));
    }
    if program.type_context().has_shared_descriptors() {
        return Err(failure(
            "shared descriptors have no native/Wasm storage contract, including unused entries",
            Span::default(),
        ));
    }
    let (view_contract, mut debug) = match contract {
        EmissionContract::Standard => (false, None),
        EmissionContract::LexicalViews => (true, None),
        EmissionContract::ScalarDebug(info) => (false, Some(info)),
    };
    if program.program().profile.is_active_variants() && !view_contract {
        return Err(failure(
            "active-variants-reference-v1 requires a distinct reviewed native/Wasm tag and payload storage contract",
            Span::default(),
        ));
    }
    if program.program().profile.is_text_views()
        && !view_contract
        && !program.program().profile.is_returned_loans()
    {
        return Err(Diagnostic::new(
            "TX900",
            "lexical octet views have no admitted native/Wasm contract",
            Span::default(),
        ));
    }
    let text_profile = program.program().profile.is_text_bytes();
    let returned_profile = program.program().profile.is_returned_loans();
    if returned_profile {
        crate::kir::reject_foreign_calls(program, None, "returned-loans native/Wasm")?;
        if checked.is_some() || selection.is_some() || debug.is_some() {
            return Err(failure(
                "returned loans cannot enter JIT, incremental or scalar-debug ABI",
                Span::default(),
            ));
        }
        if let Some(entry) = entry {
            let f = program
                .program()
                .functions
                .iter()
                .find(|f| f.name == entry)
                .ok_or_else(|| failure("unknown returned-loans entry", Span::default()))?;
            if f.result_loans.iter().any(Option::is_some) {
                return Err(failure(
                    "host entrypoints cannot return borrowed results",
                    Span::default(),
                ));
            }
        }
    }
    if text_profile && checked.is_some() {
        return Err(Diagnostic::new(
            "TX900",
            "octets contract grants no checked-JIT authority",
            Span::default(),
        ));
    }
    use crate::kir::{BasicBlock, BlockId, InstructionKind, Terminator};
    let partial = text_profile
        || program
            .program()
            .functions
            .iter()
            .flat_map(|f| &f.blocks)
            .flat_map(|b| &b.instructions)
            .any(|i| {
                matches!(
                    i.kind,
                    InstructionKind::OwnerFieldTake { .. }
                        | InstructionKind::OwnerFieldInit { .. }
                        | InstructionKind::OwnerFieldReplace { .. }
                )
            });
    if partial && checked.is_some() {
        return Err(Diagnostic::new(
            "B008",
            "partial records remain gated in checked aggregate JIT",
            Span::default(),
        ));
    }
    if partial && internal && entry.is_none() && wasm_exports.is_none() {
        return Err(Diagnostic::new(
            "B008",
            "partial records require scalar entry registration and remain gated in native library/C ABI lowering",
            Span::default(),
        ));
    }
    let mut names = if view_contract {
        NativeTypes::new_views(
            program.type_context(),
            if wasm_exports.is_some() {
                crate::partial_abi::Target::WasmMvp32
            } else {
                crate::partial_abi::Target::NativeLittle64
            },
        )?
    } else if text_profile {
        NativeTypes::new_partial_version(
            program.type_context(),
            if wasm_exports.is_some() {
                crate::partial_abi::Target::WasmMvp32
            } else {
                crate::partial_abi::Target::NativeLittle64
            },
            crate::partial_abi::Version::OctetsV2,
        )?
    } else if partial {
        if wasm_exports.is_some() {
            NativeTypes::new_partial_for(
                program.type_context(),
                crate::partial_abi::Target::WasmMvp32,
            )?
        } else {
            NativeTypes::new_partial(program.type_context())?
        }
    } else {
        NativeTypes::new(program.type_context())?
    };
    if returned_profile {
        names.partial.as_mut().unwrap().returned = true;
    }
    if view_contract || returned_profile {
        fn size(ty: Type, names: &NativeTypes, depth: usize) -> Result<usize, Diagnostic> {
            if depth > 64 {
                return Err(Diagnostic::new(
                    "NV004",
                    "native view type depth exceeds bounded layout contract",
                    Span::default(),
                ));
            }
            if let Some(payloads) = names.unions.get(&ty) {
                let mut bytes = 8usize;
                for t in payloads {
                    bytes = bytes
                        .checked_add(size(*t, names, depth + 1)?)
                        .ok_or_else(|| {
                            failure("native view frame size overflow", Span::default())
                        })?;
                }
                return Ok(bytes);
            }
            if let Ok(crate::type_context::TypeDefinition::Record { fields, .. }) =
                names.partial.as_ref().unwrap().context.definition_of(ty)
            {
                let mut bytes = 16usize;
                for field in fields {
                    let child = names
                        .partial
                        .as_ref()
                        .unwrap()
                        .context
                        .ground_type(field.ty)
                        .map_err(|e| failure(e.to_string(), Span::default()))?;
                    bytes = bytes
                        .checked_add(size(child, names, depth + 1)?)
                        .ok_or_else(|| {
                            failure("native view frame size overflow", Span::default())
                        })?;
                }
                return Ok(bytes);
            }
            Ok(8)
        }
        let scratch = 128
            + names
                .partial
                .as_ref()
                .unwrap()
                .members
                .values()
                .map(Vec::len)
                .max()
                .unwrap_or(0)
                * 64;
        for function in &program.program().functions {
            let values = function
                .inputs
                .iter()
                .chain(&function.outputs)
                .copied()
                .chain(function.blocks.iter().flat_map(|b| {
                    b.parameters.iter().map(|v| v.ty).chain(
                        b.instructions
                            .iter()
                            .flat_map(|i| i.kind.outputs().into_iter().map(|v| v.ty)),
                    )
                }));
            let mut bytes = scratch;
            if returned_profile {
                let record = names
                    .partial
                    .as_ref()
                    .unwrap()
                    .returned_scratch_bytes(function)?;
                let handoff = if function.input_modes.iter().any(|m| {
                    matches!(
                        m,
                        crate::ast::ParameterMode::In | crate::ast::ParameterMode::InOut
                    )
                }) {
                    returned_handoff_cells(function)?
                        .checked_mul(8)
                        .ok_or_else(|| {
                            failure(
                                "returned-loan handoff scratch budget exhausted",
                                Span::default(),
                            )
                        })?
                } else {
                    0
                };
                bytes = bytes
                    .checked_add(record)
                    .and_then(|n| n.checked_add(handoff))
                    .filter(|n| *n <= 8192)
                    .ok_or_else(|| {
                        failure(
                            "returned record/control scratch exceeds native frame allowance",
                            Span::default(),
                        )
                    })?;
            }
            for ty in values {
                bytes = bytes
                    .checked_add(size(data_sort(ty)?, &names, 0)?.saturating_mul(2))
                    .filter(|b| *b <= 8192)
                    .ok_or_else(|| {
                        Diagnostic::new(
                            "NV004",
                            "native view logical frame allowance exhausted",
                            Span::default(),
                        )
                    })?;
            }
        }
    }
    let partial_reservation = if partial {
        let mut reservation = reserve_partial_expansion(program, &names, entry)?;
        if let Some(exports) = wasm_exports {
            // Reserve wrappers and freestanding memory fill before rendering.
            reservation = reservation.checked_add(8192).ok_or_else(|| {
                failure(
                    "partial Wasm LLVM expansion reservation exhausted",
                    Span::default(),
                )
            })?;
            for name in exports {
                let f = program
                    .program()
                    .functions
                    .iter()
                    .find(|f| &f.name == name)
                    .unwrap();
                reservation = reservation
                    .checked_add(8192)
                    .and_then(|n| n.checked_add(name.len().checked_mul(8)?))
                    .and_then(|n| n.checked_add(f.inputs.len().checked_mul(512)?))
                    .filter(|n| *n <= MAX_CHECKED_IR_BYTES)
                    .ok_or_else(|| {
                        failure(
                            "partial Wasm LLVM expansion reservation exhausted",
                            Span::default(),
                        )
                    })?;
            }
            if reservation > MAX_CHECKED_IR_BYTES {
                return Err(failure(
                    "partial Wasm LLVM expansion reservation exhausted",
                    Span::default(),
                ));
            }
        }
        Some(reservation)
    } else {
        None
    };
    let ty = |value: Type| names.ty(value);
    let results = |values: &[InterfaceSort]| names.results(values);
    // Split every parallel conditional edge. LLVM phi validation preserves
    // incoming edge multiplicity even when both edges carry identical values.
    let mut normalized = program.program().clone();
    for f in &mut normalized.functions {
        let count = f.blocks.len();
        for index in 0..count {
            let replacement = match &f.blocks[index].terminator {
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. } => {
                    return Err(cpu_unsupported(Span::default()));
                }
                Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } if then_edge.target == else_edge.target => {
                    Some((*condition, then_edge.clone(), else_edge.clone()))
                }
                _ => None,
            };
            if let Some((condition, then_edge, else_edge)) = replacement {
                let a = BlockId(f.blocks.len());
                f.blocks.push(BasicBlock {
                    id: a,
                    parameters: vec![],
                    instructions: vec![],
                    terminator: Terminator::Jump(then_edge),
                });
                let b = BlockId(f.blocks.len());
                f.blocks.push(BasicBlock {
                    id: b,
                    parameters: vec![],
                    instructions: vec![],
                    terminator: Terminator::Jump(else_edge),
                });
                f.blocks[index].terminator = Terminator::Branch {
                    condition,
                    then_edge: crate::kir::Edge {
                        target: a,
                        arguments: vec![],
                    },
                    else_edge: crate::kir::Edge {
                        target: b,
                        arguments: vec![],
                    },
                };
            }
        }
    }
    let normalized = crate::kir::verify(normalized, &crate::kir::VerificationLimits::default())?;
    if selection.is_some_and(|selection| selection.definitions.is_empty()) {
        return Ok(String::new());
    }
    let mut text = String::from("; Khan verified KIR-Core scalar/resource LLVM backend.\n");
    text.push_str(&names.declarations);
    if returned_profile {
        text.push_str("; private returned-loans-native-v2 / returned-loans-wasm-v2; returned-loans-records-v1\n");
        text.push_str("declare i64 @khan_returned_borrow_v1(i64, i64, i32)\ndeclare i64 @khan_returned_move_v1(i64, i32)\ndeclare void @khan_returned_end_v1(i64, i8 zeroext)\ndeclare void @khan_returned_handoff_v2(ptr, i64)\n");
        text.push_str("declare void @khan_returned_tick_v1()\ndeclare void @khan_returned_enter_v1()\ndeclare void @khan_returned_leave_v1()\n");
        text.push_str("declare void @khan_returned_adopt_v1(i64)\n");
        text.push_str("declare i64 @khan_octets_view_begin_v1(i64, i32, i64, i64)\ndeclare void @khan_octets_view_end_v1(i64)\n");
        text.push_str("declare void @khan_returned_record_reserve_v1(i32)\ndeclare void @khan_returned_record_sync_v1(ptr, i64, i32, i8 zeroext)\n");
    }
    if text_profile {
        if wasm_exports.is_some() {
            text.push_str("; private Wasm storage contract text-bytes-wasm-0; typed descriptor v2\ndeclare i64 @khan_octets_new_wasm_v1(i32, i32, i32)\n");
        } else {
            text.push_str("; private native storage contract octets-native-0; typed descriptor v2\ndeclare i64 @khan_octets_new_v1(i32, ptr, i64)\n");
        }
        text.push_str("declare i64 @khan_octets_move_v1(i64, i32)\ndeclare void @khan_octets_drop_v1(i64, i32, i8 zeroext)\ndeclare i64 @khan_octets_len_v1(i64, i32)\ndeclare i64 @khan_octets_byte_v1(i64, i32, i64)\ndeclare i64 @khan_octets_scalars_v1(i64)\ndeclare i64 @khan_octets_scalar_v1(i64, i64)\ndeclare i64 @khan_octets_copy_v1(i64, i32, i64, i64)\ndeclare i64 @khan_octets_convert_v1(i64, i32)\ndeclare void @khan_octets_print_v1(i64)\n");
        for (function, f) in normalized.program().functions.iter().enumerate() {
            for block in &f.blocks {
                for instruction in &block.instructions {
                    if let InstructionKind::OctetLiteral { output, data } = &instruction.kind {
                        text.push_str(&format!("@khan_octet_{function}_{} = private unnamed_addr constant [{} x i8] c\"",output.id.0,data.bytes().len()));
                        for byte in data.bytes() {
                            use std::fmt::Write;
                            write!(&mut text, "\\{byte:02X}").unwrap();
                        }
                        text.push_str("\", align 1\n");
                    }
                }
            }
        }
    }
    if let Some(p) = &names.partial {
        text.push_str("; private partial layout-sha256 ");
        text.push_str(
            &p.descriptor
                .digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        );
        text.push('\n');
        text.push_str(&p.descriptor.llvm_global());
        text.push_str("@khan_partial_context = private global i64 0, align 8\n");
        text.push_str(if wasm_exports.is_some() {
            if p.descriptor.version == crate::partial_abi::Version::OctetsV2 {
                "declare void @khan_partial_owner_txn_v2(ptr, i64)\n"
            } else { crate::partial_abi::llvm_wasm_wire_declarations() }
        } else {
            if p.descriptor.version==crate::partial_abi::Version::OctetsV2{"declare i64 @khan_partial_types_register_v2(ptr, i64)\ndeclare void @khan_partial_owner_txn_v2(ptr, i64)\n"}else{crate::partial_abi::llvm_wire_declarations()}
        });
        text.push_str("declare void @llvm.memset.p0.i64(ptr, i8, i64, i1 immarg)\n");
    }
    if checked.is_some() {
        emit_jit_declarations(&mut text)?;
    } else {
        text.push_str("declare void @khan_fail(i32) noreturn\ndeclare void @khan_print_i64(i64, i8 zeroext)\ndeclare void @khan_print_i32(i32, i8 zeroext)\ndeclare void @khan_print_bool(i8 zeroext, i8 zeroext)\ndeclare void @khan_print_f32(float, i8 zeroext)\ndeclare void @khan_print_f64(double, i8 zeroext)\ndeclare float @llvm.trunc.f32(float)\ndeclare double @llvm.trunc.f64(double)\ndeclare double @llvm.fabs.f64(double)\n\n");
        text.push_str("declare i64 @khan_buffer_new(i64)\ndeclare i64 @khan_buffer_move(i64)\ndeclare i64 @khan_buffer_len(i64)\ndeclare i64 @khan_buffer_get(i64, i64)\ndeclare void @khan_buffer_set(i64, i64, i64)\ndeclare void @khan_buffer_drop(i64, i8 zeroext)\n\n");
    }
    if checked.is_none()
        && !partial
        && normalized
            .program()
            .functions
            .iter()
            .flat_map(|f| &f.blocks)
            .flat_map(|b| &b.instructions)
            .any(|i| {
                matches!(
                    i.kind,
                    InstructionKind::OwnerRecordConstruct { .. }
                        | InstructionKind::OwnerMove { .. }
                )
            })
    {
        text.push_str("declare void @khan_owning_record_rekey_v1(ptr, i64)\n\n");
    }
    let prototypes = crate::kir::foreign_prototypes(&normalized);
    if checked.is_none() && !prototypes.is_empty() {
        text.push_str(
            "declare void @khan_foreign_enter(i64)\ndeclare void @khan_foreign_leave(i64)\ndeclare void @khan_foreign_entry_check(i64)\ndeclare void @khan_foreign_unwind() noreturn\ndeclare ptr @llvm.frameaddress.p0(i32 immarg)\ndeclare i32 @__gcc_personality_v0(...)\n",
        );
    }
    let foreign =
        crate::c_abi::foreign_aggregates(normalized.type_context(), &names.names, &prototypes)?;
    if foreign.is_some() && names.partial.is_some() {
        return Err(failure(
            "aggregate C imports require the plain record layout",
            Span::default(),
        ));
    }
    for (name, signature) in prototypes {
        if let Some(aggregates) = foreign.as_ref().filter(|f| f.involves_record(&name)) {
            text.push_str(&aggregates.declaration(&name));
            continue;
        }
        let mut args = signature
            .inputs
            .iter()
            .map(|t| foreign_ty(*t))
            .collect::<Vec<_>>();
        let result = if signature.outputs.len() == 1 {
            foreign_ty(signature.outputs[0])
        } else {
            "void"
        };
        if signature.outputs.len() > 1 {
            args.extend(vec!["ptr"; signature.outputs.len()]);
        }
        text.push_str(&format!("declare {result} @{name}({})\n", args.join(", ")));
    }
    if let Some(selection) = selection {
        for (name, signature) in &selection.external_dependencies {
            let mut parameters = vec!["ptr".to_owned()];
            for &input in &signature.inputs {
                parameters.push(ty(data_sort(input)?));
            }
            text.push_str(&format!(
                "declare {} {}({})\n",
                results(&signature.outputs)?,
                symbol(name),
                parameters.join(", ")
            ));
        }
    }
    for (literal_function, f) in normalized.program().functions.iter().enumerate() {
        // Skip before block lowering, SSA allocation and string rendering.
        if selection.is_some_and(|selection| !selection.definitions.contains(&f.name)) {
            continue;
        }
        let maximum = f
            .blocks
            .iter()
            .flat_map(|b| {
                b.parameters
                    .iter()
                    .copied()
                    .chain(b.instructions.iter().flat_map(|i| i.kind.outputs()))
            })
            .map(|v| v.id.0)
            .max()
            .unwrap_or(0);
        let mut chunks = Vec::new();
        let mut next = maximum
            .checked_add(1)
            .ok_or_else(|| failure("SSA identifier limit", Span::default()))?;
        for b in &f.blocks {
            let mut emitter = Emitter {
                text: String::new(),
                next,
                label: format!("b{}", b.id.0),
                checked: checked.is_some(),
                checked_namespace: "khan_jit_",
                failure_target: None,
                result: results(&f.outputs)?,
                span: Span::default(),
                debug_location: None,
            };
            for (instruction_index, i) in b.instructions.iter().enumerate() {
                emitter.span = i.span;
                emitter.debug_location = debug
                    .as_deref_mut()
                    .map(|debug| debug.location(literal_function, i.span))
                    .transpose()?;
                if let Some(debug) = debug.as_deref() {
                    debug.emit_operand_locals(&mut emitter.text, literal_function, i)?;
                }
                emitter.tick();
                if view_contract {
                    emitter.line("call void @khan_views_tick_v1()");
                }
                if returned_profile {
                    emitter.line("call void @khan_returned_tick_v1()");
                }
                match &i.kind {
                    InstructionKind::Cpu(_) => return Err(cpu_unsupported(i.span)),
                    InstructionKind::SharedNew { .. }
                    | InstructionKind::SharedRetain { .. }
                    | InstructionKind::SharedDowngrade { .. }
                    | InstructionKind::SharedUpgrade { .. }
                    | InstructionKind::SharedUnwrap { .. }
                    | InstructionKind::WeakEmpty { .. }
                    | InstructionKind::WeakRetain { .. }
                    | InstructionKind::SharedPayloadBorrow { .. }
                    | InstructionKind::VariantPayloadBorrow { .. }
                    | InstructionKind::SharedDrop { .. } => {
                        return Err(Diagnostic::new(
                            "B008",
                            "shared binding primitives have no admitted native storage contract",
                            i.span,
                        ));
                    }
                    InstructionKind::ViewBorrow {
                        output,
                        input,
                        path,
                        mode,
                    } => {
                        let value =
                            emitter.returned_borrow_value(*input, *output, path, *mode, &names)?;
                        emitter.partial_assign(*output, value, &names)?;
                    }
                    InstructionKind::ViewMove {
                        output,
                        input,
                        mode,
                    } => {
                        let value = emitter.returned_move_value(*input, *mode, &names)?;
                        emitter.partial_assign(*output, value, &names)?;
                    }
                    InstructionKind::ViewEnd { input, conditional } => {
                        emitter.returned_end_value(*input, *conditional, &names)?;
                    }
                    InstructionKind::ViewAdopt { input } => {
                        let token = emitter.returned_token(
                            data_sort(input.ty)?,
                            &format!("%v{}", input.id.0),
                            &names,
                        );
                        emitter.line(format!("call void @khan_returned_adopt_v1(i64 {token})"));
                    }
                    InstructionKind::OctetProjectBegin {
                        output,
                        input,
                        start,
                        end,
                        ..
                    } if view_contract || returned_profile => {
                        let kind = if crate::octets::matches_type(
                            program.type_context(),
                            data_sort(input.ty)?,
                            true,
                        ) {
                            1
                        } else {
                            2
                        };
                        emitter.runtime_line(format!("%v{} = call i64 @khan_octets_view_begin_v1(i64 %v{}, i32 {kind}, i64 %v{}, i64 %v{})", output.id.0,input.id.0,start.id.0,end.id.0));
                    }
                    InstructionKind::OctetProjectEnd { projection, .. }
                        if view_contract || returned_profile =>
                    {
                        emitter.runtime_line(format!(
                            "call void @khan_octets_view_end_v1(i64 %v{})",
                            projection.id.0
                        ));
                    }
                    InstructionKind::OctetProjectBegin { .. }
                    | InstructionKind::OctetProjectEnd { .. } => {
                        return Err(Diagnostic::new(
                            "TX900",
                            "lexical octet views have no admitted backend contract",
                            i.span,
                        ));
                    }
                    InstructionKind::VariantConstruct {
                        output,
                        payload,
                        variant,
                    } if view_contract => {
                        let payload_value = if names.owners.contains(&data_sort(payload.ty)?) {
                            emitter.views_move_value(
                                data_sort(payload.ty)?,
                                format!("%v{}", payload.id.0),
                                &names,
                            )?
                        } else {
                            format!("%v{}", payload.id.0)
                        };
                        let base = emitter.partial_insert(
                            data_sort(output.ty)?,
                            "zeroinitializer",
                            "i32",
                            &variant.to_string(),
                            &[0],
                            &names,
                        );
                        let result = emitter.partial_insert(
                            data_sort(output.ty)?,
                            &base,
                            &names.ty(data_sort(payload.ty)?),
                            &payload_value,
                            &[(*variant + 1) as u32],
                            &names,
                        );
                        emitter.partial_assign(*output, result, &names)?;
                    }
                    InstructionKind::VariantTest {
                        output,
                        input,
                        variant,
                    } if view_contract => {
                        let tag = emitter.partial_extract(
                            data_sort(input.ty)?,
                            &format!("%v{}", input.id.0),
                            &[0],
                            &names,
                        );
                        emitter.line(format!("%v{} = icmp eq i32 {tag}, {variant}", output.id.0));
                    }
                    InstructionKind::VariantPayload {
                        output,
                        input,
                        variant,
                    } if view_contract => {
                        let tag = emitter.partial_extract(
                            data_sort(input.ty)?,
                            &format!("%v{}", input.id.0),
                            &[0],
                            &names,
                        );
                        let valid =
                            emitter.reg(Type::Bool, format!("icmp ne i32 {tag}, {variant}"));
                        emitter.guard(valid, 106);
                        let result = emitter.partial_extract(
                            data_sort(input.ty)?,
                            &format!("%v{}", input.id.0),
                            &[(*variant + 1) as u32],
                            &names,
                        );
                        emitter.partial_assign(*output, result, &names)?;
                    }
                    InstructionKind::VariantConstruct { .. }
                    | InstructionKind::VariantTest { .. }
                    | InstructionKind::VariantPayload { .. } => {
                        return Err(failure(
                            "active variants require a distinct native storage contract",
                            i.span,
                        ));
                    }
                    InstructionKind::OctetLiteral { output, data } => {
                        if !text_profile {
                            return Err(Diagnostic::new(
                                "TX900",
                                "octet literal requires native octet profile",
                                i.span,
                            ));
                        }
                        let kind = if data.is_text() { 1 } else { 2 };
                        if wasm_exports.is_some() {
                            emitter.runtime_line(format!("%octet_address_{} = ptrtoint ptr @khan_octet_{literal_function}_{} to i32",output.id.0,output.id.0));
                            emitter.runtime_line(format!("%v{} = call i64 @khan_octets_new_wasm_v1(i32 {kind}, i32 %octet_address_{}, i32 {})",output.id.0,output.id.0,data.bytes().len()));
                        } else {
                            emitter.runtime_line(format!("%v{} = call i64 @khan_octets_new_v1(i32 {kind}, ptr @khan_octet_{literal_function}_{}, i64 {})",output.id.0,output.id.0,data.bytes().len()));
                        }
                    }
                    InstructionKind::OctetOperation {
                        operation,
                        input,
                        indices,
                        output,
                    } => {
                        use crate::octets::Operation as O;
                        let kind = if operation.text_input() { 1 } else { 2 };
                        let token = input.id.0;
                        let call = match operation {
                            O::TextLen | O::BytesLen => {
                                format!("call i64 @khan_octets_len_v1(i64 %v{token}, i32 {kind})")
                            }
                            O::TextByte | O::BytesByte => format!(
                                "call i64 @khan_octets_byte_v1(i64 %v{token}, i32 {kind}, i64 %v{})",
                                indices[0].id.0
                            ),
                            O::TextScalars => {
                                format!("call i64 @khan_octets_scalars_v1(i64 %v{token})")
                            }
                            O::TextScalar => format!(
                                "call i64 @khan_octets_scalar_v1(i64 %v{token}, i64 %v{})",
                                indices[0].id.0
                            ),
                            O::Decode | O::Encode => format!(
                                "call i64 @khan_octets_convert_v1(i64 %v{token}, i32 {kind})"
                            ),
                            O::TextSlice | O::BytesSlice => format!(
                                "call i64 @khan_octets_copy_v1(i64 %v{token}, i32 {kind}, i64 %v{}, i64 %v{})",
                                indices[0].id.0, indices[1].id.0
                            ),
                            O::TextCopy | O::BytesCopy => {
                                let n = emitter.id();
                                emitter.runtime_line(format!("%v{n} = call i64 @khan_octets_len_v1(i64 %v{token}, i32 {kind})"));
                                format!(
                                    "call i64 @khan_octets_copy_v1(i64 %v{token}, i32 {kind}, i64 0, i64 %v{n})"
                                )
                            }
                            O::TextPrint => {
                                format!("call void @khan_octets_print_v1(i64 %v{token})")
                            }
                        };
                        emitter.runtime_line(if let Some(output) = output {
                            format!("%v{} = {call}", output.id.0)
                        } else {
                            call
                        });
                    }
                    InstructionKind::OwnerFieldTake {
                        parent_in,
                        parent_out,
                        output,
                        path,
                    } => emitter.partial_take(*parent_in, *parent_out, *output, path, &names)?,
                    InstructionKind::OwnerFieldInit {
                        parent_in,
                        parent_out,
                        incoming,
                        path,
                    }
                    | InstructionKind::OwnerFieldReplace {
                        parent_in,
                        parent_out,
                        incoming,
                        path,
                    } => emitter.partial_install(
                        *parent_in,
                        *parent_out,
                        *incoming,
                        path,
                        matches!(i.kind, InstructionKind::OwnerFieldReplace { .. }),
                        &names,
                    )?,
                    InstructionKind::OwnerRecordConstruct { output, fields } => {
                        if partial {
                            emitter.partial_construct(*output, fields, &names)?;
                            continue;
                        }
                        let record_type = ty(data_sort(output.ty)?);
                        let mut previous = "zeroinitializer".to_owned();
                        for (index, field) in fields.iter().enumerate() {
                            let name = format!("%v{}", emitter.id());
                            emitter.line(format!(
                                "{name} = insertvalue {record_type} {previous}, {} %v{}, {index}",
                                ty(data_sort(field.ty)?),
                                field.id.0
                            ));
                            previous = name;
                        }
                        emitter.rekey_record(*output, previous, &names)?;
                    }
                    InstructionKind::OwnerMove { output, input } => {
                        if view_contract && names.unions.contains_key(&data_sort(input.ty)?) {
                            let result = emitter.views_move_value(
                                data_sort(input.ty)?,
                                format!("%v{}", input.id.0),
                                &names,
                            )?;
                            emitter.partial_assign(*output, result, &names)?;
                            continue;
                        }
                        if let Some(kind) = octet_kind(program.type_context(), data_sort(input.ty)?)
                        {
                            emitter.runtime_line(format!(
                                "%v{} = call i64 @khan_octets_move_v1(i64 %v{}, i32 {kind})",
                                output.id.0, input.id.0
                            ));
                            continue;
                        }
                        if partial {
                            emitter.partial_move(*output, *input, &names)?;
                            continue;
                        }
                        emitter.rekey_record(*output, format!("%v{}", input.id.0), &names)?;
                    }
                    InstructionKind::OwnerDrop { owner, conditional } => {
                        if view_contract && names.unions.contains_key(&data_sort(owner.ty)?) {
                            emitter.views_drop_value(
                                data_sort(owner.ty)?,
                                format!("%v{}", owner.id.0),
                                *conditional,
                                &names,
                            )?;
                            continue;
                        }
                        if let Some(kind) = octet_kind(program.type_context(), data_sort(owner.ty)?)
                        {
                            emitter.runtime_line(format!("call void @khan_octets_drop_v1(i64 %v{}, i32 {kind}, i8 zeroext {})",owner.id.0,u8::from(*conditional)));
                            continue;
                        }
                        if partial {
                            emitter.partial_drop(*owner, *conditional, &names)?;
                            continue;
                        }
                        emitter.drop_record(*owner, *conditional, &names)?;
                    }
                    InstructionKind::OwnerRecordField {
                        output,
                        record,
                        field,
                    }
                    | InstructionKind::FieldProjectBegin {
                        output,
                        record,
                        field,
                        ..
                    } => {
                        if returned_profile
                            && !program
                                .type_context()
                                .capabilities_of(data_sort(output.ty)?)
                                .is_ok_and(|c| c.copy)
                            && let InstructionKind::FieldProjectBegin { mode, .. } = &i.kind
                        {
                            let value = emitter.returned_borrow_value(
                                *record,
                                *output,
                                &[*field],
                                *mode,
                                &names,
                            )?;
                            emitter.partial_assign(*output, value, &names)?;
                            continue;
                        }
                        if partial {
                            let record_value = emitter.returned_record_sync(
                                data_sort(record.ty)?,
                                format!("%v{}", record.id.0),
                                0,
                                &names,
                            );
                            emitter.partial_access(
                                data_sort(record.ty)?,
                                &record_value,
                                &[*field],
                                &names,
                            )?;
                            let path = crate::partial_abi::llvm_payload_path(
                                program.type_context(),
                                data_sort(record.ty)?,
                                &[*field as u32],
                            )
                            .map_err(partial_failure)?;
                            emitter.line(format!(
                                "%v{} = extractvalue {} {record_value}, {}",
                                output.id.0,
                                ty(data_sort(record.ty)?),
                                llvm_indices(&path)
                            ));
                            continue;
                        }
                        emitter.line(format!(
                            "%v{} = extractvalue {} %v{}, {field}",
                            output.id.0,
                            ty(data_sort(record.ty)?),
                            record.id.0
                        ));
                    }
                    InstructionKind::FieldProjectEnd { projection, .. } => {
                        if returned_profile
                            && !program
                                .type_context()
                                .capabilities_of(data_sort(projection.ty)?)
                                .is_ok_and(|c| c.copy)
                        {
                            emitter.returned_end_value(*projection, false, &names)?;
                        }
                    }
                    InstructionKind::RecordConstruct { output, fields } => {
                        let record_type = ty(data_sort(output.ty)?);
                        if fields.is_empty() {
                            emitter.line(format!(
                                "%v{} = freeze {record_type} zeroinitializer",
                                output.id.0
                            ));
                        } else {
                            let mut previous = "zeroinitializer".to_owned();
                            for (index, field) in fields.iter().enumerate() {
                                let name = if index + 1 == fields.len() {
                                    format!("%v{}", output.id.0)
                                } else {
                                    format!("%v{}", emitter.id())
                                };
                                emitter.line(format!("{name} = insertvalue {record_type} {previous}, {} %v{}, {index}", ty(data_sort(field.ty)?), field.id.0));
                                previous = name;
                            }
                        }
                    }
                    InstructionKind::RecordField {
                        output,
                        record,
                        field,
                    } => {
                        emitter.line(format!(
                            "%v{} = extractvalue {} %v{}, {field}",
                            output.id.0,
                            ty(data_sort(record.ty)?),
                            record.id.0
                        ));
                    }
                    InstructionKind::ForeignCall {
                        callee,
                        arguments,
                        outputs,
                    } if foreign.as_ref().is_some_and(|f| f.involves_record(callee)) => {
                        let key = format!("%ffi{}_{}_", b.id.0, instruction_index);
                        let operands = arguments
                            .iter()
                            .map(|v| format!("%v{}", v.id.0))
                            .collect::<Vec<_>>();
                        let results = outputs
                            .iter()
                            .map(|v| format!("%v{}", v.id.0))
                            .collect::<Vec<_>>();
                        let (_, lines) = foreign
                            .as_ref()
                            .expect("guarded by involves_record")
                            .call(&key, callee, &operands, &results);
                        let guarded = checked.is_none().then(|| emitter.foreign_enter());
                        let mut pending = None;
                        for line in lines.lines() {
                            let line = line.trim_start();
                            match &guarded {
                                Some(_)
                                    if pending.is_none()
                                        && line.contains(&format!(" @{callee}("))
                                        && (line.starts_with("call ")
                                            || line.contains("= call ")) =>
                                {
                                    let (invoke, resume) = emitter.foreign_invoke(line);
                                    emitter.line(invoke);
                                    emitter.at(resume.clone());
                                    pending = Some(resume);
                                    emitter.foreign_leave(guarded.as_deref().expect("guarded"));
                                }
                                _ => emitter.line(line),
                            }
                        }
                        if guarded.is_some() && pending.is_none() {
                            return Err(failure(
                                "aggregate foreign call lost its call instruction",
                                emitter.span,
                            ));
                        }
                    }
                    InstructionKind::ForeignCall {
                        callee,
                        arguments,
                        outputs,
                    } => {
                        let mut args = Vec::new();
                        for value in arguments {
                            let operand = if data_sort(value.ty)? == Type::Bool {
                                let name = format!("%v{}", emitter.id());
                                emitter.line(format!("{name} = zext i1 %v{} to i32", value.id.0));
                                name
                            } else {
                                format!("%v{}", value.id.0)
                            };
                            args.push(format!("{} {operand}", foreign_ty(data_sort(value.ty)?)));
                        }
                        if outputs.len() > 1 {
                            for value in outputs {
                                let ty = foreign_ty(data_sort(value.ty)?);
                                let zero = if matches!(data_sort(value.ty)?, Type::F32 | Type::F64)
                                {
                                    "0.0"
                                } else {
                                    "0"
                                };
                                emitter
                                    .line(format!("store {ty} {zero}, ptr %ffi_out{}", value.id.0));
                                args.push(format!("ptr %ffi_out{}", value.id.0));
                            }
                        }
                        let result = if outputs.len() == 1 {
                            foreign_ty(data_sort(outputs[0].ty)?)
                        } else {
                            "void"
                        };
                        let call = format!("call {result} @{callee}({})", args.join(", "));
                        // Every foreign call runs under the boundary guard: an unwind
                        // out of the callee reaches the function's landing pad and
                        // aborts, and entry/return are recorded for the runtime.
                        let guarded = checked.is_none().then(|| emitter.foreign_enter());
                        let (call, resume) = match &guarded {
                            Some(_) => {
                                let (invoke, resume) = emitter.foreign_invoke(&call);
                                (invoke, Some(resume))
                            }
                            None => (call, None),
                        };
                        let mut raw_name = None;
                        if outputs.len() == 1 {
                            let value = outputs[0];
                            if data_sort(value.ty)? == Type::Bool {
                                let raw = format!("%v{}", emitter.id());
                                emitter.line(format!("{raw} = {call}"));
                                raw_name = Some(raw);
                            } else {
                                emitter.line(format!("%v{} = {call}", value.id.0));
                            }
                        } else {
                            emitter.line(call);
                        }
                        if let (Some(resume), Some(frame)) = (resume, &guarded) {
                            emitter.foreign_resume(resume, frame);
                        }
                        if outputs.len() == 1 {
                            if let Some(raw) = raw_name {
                                emitter
                                    .line(format!("%v{} = icmp ne i32 {raw}, 0", outputs[0].id.0));
                            }
                        } else {
                            for value in outputs {
                                if data_sort(value.ty)? == Type::Bool {
                                    let raw = format!("%v{}", emitter.id());
                                    emitter.line(format!(
                                        "{raw} = load i32, ptr %ffi_out{}",
                                        value.id.0
                                    ));
                                    emitter
                                        .line(format!("%v{} = icmp ne i32 {raw}, 0", value.id.0));
                                } else {
                                    emitter.line(format!(
                                        "%v{} = load {}, ptr %ffi_out{}",
                                        value.id.0,
                                        foreign_ty(data_sort(value.ty)?),
                                        value.id.0
                                    ));
                                }
                            }
                        }
                    }
                    InstructionKind::BufferNew { output, length } => emitter.runtime_line(format!(
                        "%v{} = call i64 @khan_buffer_new(i64 %v{})",
                        output.id.0, length.id.0
                    )),
                    InstructionKind::BufferMove { output, input } => emitter.runtime_line(format!(
                        "%v{} = call i64 @khan_buffer_move(i64 %v{})",
                        output.id.0, input.id.0
                    )),
                    InstructionKind::BufferLen { output, buffer } => emitter.runtime_line(format!(
                        "%v{} = call i64 @khan_buffer_len(i64 %v{})",
                        output.id.0, buffer.id.0
                    )),
                    InstructionKind::BufferGet {
                        output,
                        buffer,
                        index,
                    } => emitter.runtime_line(format!(
                        "%v{} = call i64 @khan_buffer_get(i64 %v{}, i64 %v{})",
                        output.id.0, buffer.id.0, index.id.0
                    )),
                    InstructionKind::BufferSet {
                        buffer,
                        index,
                        value,
                    } => emitter.runtime_line(format!(
                        "call void @khan_buffer_set(i64 %v{}, i64 %v{}, i64 %v{})",
                        buffer.id.0, index.id.0, value.id.0
                    )),
                    InstructionKind::BufferDrop {
                        buffer,
                        conditional,
                    } => emitter.runtime_line(format!(
                        "call void @khan_buffer_drop(i64 %v{}, i8 zeroext {})",
                        buffer.id.0,
                        u8::from(*conditional)
                    )),
                    InstructionKind::Constant { output, value } => {
                        let expression = match value {
                            Literal::I64(v) => format!("add i64 0, {v}"),
                            Literal::I32(v) => format!("add i32 0, {v}"),
                            Literal::Bool(v) => {
                                format!("xor i1 false, {}", if *v { "true" } else { "false" })
                            }
                            Literal::F32(v) => format!("bitcast i32 {} to float", v.to_bits()),
                            Literal::F64(v) => format!("bitcast i64 {} to double", v.to_bits()),
                        };
                        emitter.line(format!("%v{} = {expression}", output.id.0));
                    }
                    InstructionKind::Binary {
                        output,
                        op,
                        left,
                        right,
                    } => {
                        let result =
                            emitter.binary(operand(*left)?, operand(*right)?, op.word(), i.span)?;
                        emitter.assign(*output, result)?;
                    }
                    InstructionKind::Unary { output, op, input } => {
                        let value = operand(*input)?;
                        let instruction = match op {
                            crate::kir::UnaryOp::Not => format!("xor i1 {}, true", value.value),
                            crate::kir::UnaryOp::Neg if value.ty.is_integer() => {
                                format!("sub {} 0, {}", ty(value.ty), value.value)
                            }
                            crate::kir::UnaryOp::Neg => {
                                format!("fneg {} {}", ty(value.ty), value.value)
                            }
                        };
                        emitter.line(format!("%v{} = {instruction}", output.id.0));
                    }
                    InstructionKind::Cast { output, input } => {
                        let name = format!("{}.cast", output.ty);
                        let result = emitter.cast(operand(*input)?, &name, i.span)?;
                        emitter.assign(*output, result)?;
                    }
                    InstructionKind::Call {
                        callee,
                        arguments,
                        outputs,
                    } => {
                        let types = outputs.iter().map(|v| v.ty).collect::<Vec<_>>();
                        let rt = results(&types)?;
                        let target = normalized
                            .program()
                            .functions
                            .iter()
                            .find(|f| f.name == *callee)
                            .ok_or_else(|| failure("unknown native callee", i.span))?;
                        let mut args = Vec::with_capacity(arguments.len());
                        for (index, value) in arguments.iter().enumerate() {
                            let operand = if returned_profile
                                && matches!(
                                    target.input_modes[index],
                                    crate::ast::ParameterMode::In
                                        | crate::ast::ParameterMode::InOut
                                ) {
                                emitter.returned_borrow_value(
                                    *value,
                                    *value,
                                    &[],
                                    target.input_modes[index],
                                    &names,
                                )?
                            } else {
                                emitter.returned_record_sync(
                                    data_sort(value.ty)?,
                                    format!("%v{}", value.id.0),
                                    0,
                                    &names,
                                )
                            };
                            args.push(format!("{} {operand}", ty(data_sort(value.ty)?)));
                        }
                        let args = args.join(", ");
                        emitter.enter();
                        let args = if emitter.checked {
                            if args.is_empty() {
                                "ptr %ctx".into()
                            } else {
                                format!("ptr %ctx, {args}")
                            }
                        } else {
                            args
                        };
                        let call = format!("call {rt} {}({args})", symbol(callee));
                        match outputs.as_slice() {
                            [] => {
                                emitter.line(call);
                                emitter.leave_and_check();
                            }
                            [v] => {
                                emitter.line(format!("%v{} = {call}", v.id.0));
                                emitter.leave_and_check();
                            }
                            _ => {
                                let result = format!("%v{}", emitter.id());
                                emitter.line(format!("{result} = {call}"));
                                emitter.leave_and_check();
                                for (index, v) in outputs.iter().enumerate() {
                                    emitter.line(format!(
                                        "%v{} = extractvalue {rt} {result}, {index}",
                                        v.id.0
                                    ));
                                }
                            }
                        }
                    }
                    InstructionKind::Print { value, newline } => {
                        let (lt, val) = if data_sort(value.ty)? == Type::Bool {
                            let name = format!("%v{}", emitter.id());
                            emitter.line(format!("{name} = zext i1 %v{} to i8", value.id.0));
                            ("i8 zeroext".to_owned(), name)
                        } else {
                            (ty(data_sort(value.ty)?), format!("%v{}", value.id.0))
                        };
                        emitter.runtime_line(format!(
                            "call void @khan_print_{}({lt} {val}, i8 zeroext {})",
                            data_sort(value.ty)?,
                            u8::from(*newline)
                        ));
                    }
                }
                if let Some(debug) = debug.as_deref_mut() {
                    debug.emit_locals(&mut emitter.text, literal_function, i)?;
                }
                if emitter.text.len() > debug::MAX_LOGICAL_IR_BYTES {
                    return Err(failure("LLVM output budget exhausted", i.span));
                }
            }
            // Keep terminator lowering unlocated, including trap cleanup. Do not
            // pretend synthetic control flow is an exact source stepping point.
            emitter.debug_location = None;
            emitter.span = match &b.terminator {
                Terminator::Trap { span } => *span,
                _ => b.instructions.last().map(|i| i.span).unwrap_or_else(|| {
                    checked
                        .as_ref()
                        .and_then(|checked| checked.spans.get(&f.name))
                        .copied()
                        .unwrap_or_default()
                }),
            };
            emitter.tick();
            if view_contract {
                emitter.line("call void @khan_views_tick_v1()");
            }
            if returned_profile {
                emitter.line("call void @khan_returned_tick_v1()");
            }
            let final_label = emitter.label.clone();
            match &b.terminator {
                Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. } => {
                    return Err(cpu_unsupported(emitter.span));
                }
                crate::kir::Terminator::TagSwitch { input, cases } if view_contract => {
                    let tag = emitter.partial_extract(
                        data_sort(input.ty)?,
                        &format!("%v{}", input.id.0),
                        &[0],
                        &names,
                    );
                    let fail = emitter.label_id();
                    emitter.line(format!(
                        "switch i32 {tag}, label %{fail} [ {} ]",
                        cases
                            .iter()
                            .map(|(tag, edge)| format!("i32 {tag}, label %b{}", edge.target.0))
                            .collect::<Vec<_>>()
                            .join(" ")
                    ));
                    emitter.at(fail);
                    emitter.fail_return(106);
                }
                crate::kir::Terminator::TagSwitch { .. } => {
                    return Err(failure(
                        "tag switch native contract is closed",
                        Span::default(),
                    ));
                }
                Terminator::Trap { .. } => {
                    emitter.fail_return(12);
                }
                Terminator::Jump(edge) => emitter.line(format!("br label %b{}", edge.target.0)),
                Terminator::Branch {
                    condition,
                    then_edge,
                    else_edge,
                } => emitter.line(format!(
                    "br i1 %v{}, label %b{}, label %b{}",
                    condition.id.0, then_edge.target.0, else_edge.target.0
                )),
                Terminator::Return(values) => {
                    if returned_profile
                        && f.input_modes.iter().any(|m| {
                            matches!(
                                m,
                                crate::ast::ParameterMode::In | crate::ast::ParameterMode::InOut
                            )
                        })
                    {
                        emitter.returned_handoff(f, values, &names)?;
                    }
                    if returned_profile {
                        emitter.line("call void @khan_returned_leave_v1()");
                    }
                    if view_contract {
                        emitter.line("call void @khan_views_leave_v1()");
                    }
                    match values.as_slice() {
                        [] => emitter.line("ret void"),
                        [v] => emitter.line(format!("ret {} %v{}", ty(data_sort(v.ty)?), v.id.0)),
                        _ => {
                            let rt = results(&f.outputs)?;
                            let mut result = "poison".to_string();
                            for (index, v) in values.iter().enumerate() {
                                let name = format!("%v{}", emitter.id());
                                emitter.line(format!(
                                    "{name} = insertvalue {rt} {result}, {} %v{}, {index}",
                                    ty(data_sort(v.ty)?),
                                    v.id.0
                                ));
                                result = name;
                            }
                            emitter.line(format!("ret {rt} {result}"));
                        }
                    }
                }
            }
            next = emitter.next;
            chunks.push((emitter.text, final_label));
        }
        let params = f
            .inputs
            .iter()
            .enumerate()
            .map(|(i, t)| Ok(format!("{} %arg{i}", ty(data_sort(*t)?))))
            .collect::<Result<Vec<_>, Diagnostic>>()?
            .join(", ");
        let params = if checked.is_some() {
            if params.is_empty() {
                "ptr %ctx".into()
            } else {
                format!("ptr %ctx, {params}")
            }
        } else {
            params
        };
        let debug_attachment = debug
            .as_deref()
            .map(|debug| format!(" !dbg !{}", debug.subprogram(literal_function)))
            .unwrap_or_default();
        let guard_foreign = checked.is_none()
            && f.blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .any(|i| matches!(i.kind, InstructionKind::ForeignCall { .. }));
        let personality = if guard_foreign {
            " personality ptr @__gcc_personality_v0"
        } else {
            ""
        };
        text.push_str(&format!(
            "define {}{} {}({params}){personality}{debug_attachment} {{\nprologue:\n",
            if internal || partial { "internal " } else { "" },
            results(&f.outputs)?,
            symbol(&f.name)
        ));
        if let Some(debug) = debug.as_deref_mut() {
            debug.emit_parameters(&mut text, literal_function)?;
        }
        if view_contract {
            text.push_str("  call void @khan_views_enter_v1()\n");
        }
        if returned_profile {
            text.push_str("  call void @khan_returned_enter_v1()\n");
            let cells = returned_handoff_cells(f)?;
            if f.input_modes.iter().any(|m| {
                matches!(
                    m,
                    crate::ast::ParameterMode::In | crate::ast::ParameterMode::InOut
                )
            }) {
                text.push_str(&format!(
                    "  %returned_scratch = alloca [{cells} x i64], align 8\n"
                ));
            }
            let p = names.partial.as_ref().unwrap();
            let bytes = p.returned_scratch_bytes(f)?;
            if bytes > 4096 {
                return Err(failure(
                    "returned record scratch exceeds 4096 bytes",
                    Span::default(),
                ));
            }
            if bytes != 0 {
                text.push_str(&format!(
                    "  %returned_record_scratch = alloca [{bytes} x i8], align 8\n"
                ));
            }
        }
        let scratch_count =
            f.blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .try_fold(0usize, |count, i| {
                    let needed = match &i.kind {
                        InstructionKind::OwnerRecordConstruct { output, .. }
                        | InstructionKind::OwnerMove { output, .. } => {
                            names.owner_paths[&data_sort(output.ty)?].len()
                        }
                        _ => 0,
                    };
                    Ok::<_, Diagnostic>(count.max(needed))
                })?;
        if partial {
            let p = names.partial.as_ref().unwrap();
            let maximum_scratch = f
                .blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .map(|i| partial_instruction_scratch(&i.kind, p))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .max_by_key(|s| s.bytes)
                .unwrap_or(crate::partial_abi::Scratch::checked(0, 0, 0).map_err(partial_failure)?);
            let maximum_scratch = if view_contract {
                let rows = p.members.values().map(Vec::len).max().unwrap_or(0);
                let extra =
                    crate::partial_abi::Scratch::checked(0, 0, rows).map_err(partial_failure)?;
                if extra.bytes > 8192 {
                    return Err(Diagnostic::new(
                        "NV004",
                        "native view record scratch exceeds bounded frame contract",
                        Span::default(),
                    ));
                }
                if extra.bytes > maximum_scratch.bytes {
                    extra
                } else {
                    maximum_scratch
                }
            } else {
                maximum_scratch
            };
            text.push_str("  ");
            text.push_str(&maximum_scratch.llvm_entry_alloca());
            text.push_str("  %partial_context = load i64, ptr @khan_partial_context, align 8\n");
        } else if scratch_count != 0 {
            text.push_str(&format!(
                "  %owning_scratch = alloca [{scratch_count} x i64], align 8\n"
            ));
        }
        // Allocate import output slots once per function frame, never once per
        // loop iteration. Each dynamic call initializes its slots before C runs.
        for instruction in f.blocks.iter().flat_map(|b| &b.instructions) {
            if let InstructionKind::ForeignCall {
                callee, outputs, ..
            } = &instruction.kind
                && outputs.len() > 1
                && !foreign.as_ref().is_some_and(|f| f.involves_record(callee))
            {
                for output in outputs {
                    text.push_str(&format!(
                        "  %ffi_out{} = alloca {}\n",
                        output.id.0,
                        foreign_ty(data_sort(output.ty)?)
                    ));
                }
            }
        }
        // Record-typed imports keep every slot and coercion temporary in the
        // prologue as well; their names are fixed by block and instruction.
        if let Some(aggregates) = &foreign {
            for block in &f.blocks {
                for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                    if let InstructionKind::ForeignCall {
                        callee,
                        arguments,
                        outputs,
                    } = &instruction.kind
                        && aggregates.involves_record(callee)
                    {
                        let key = format!("%ffi{}_{}_", block.id.0, instruction_index);
                        let operands = arguments
                            .iter()
                            .map(|v| format!("%v{}", v.id.0))
                            .collect::<Vec<_>>();
                        let results = outputs
                            .iter()
                            .map(|v| format!("%v{}", v.id.0))
                            .collect::<Vec<_>>();
                        text.push_str(&aggregates.call(&key, callee, &operands, &results).0);
                    }
                }
            }
        }
        text.push_str(&format!("  br label %b{}\n", f.entry.0));
        let mut incoming_edges = vec![Vec::new(); f.blocks.len()];
        for predecessor in &f.blocks {
            for edge in predecessor.terminator.edges() {
                incoming_edges[edge.target.0].push((predecessor.id.0, edge));
            }
        }
        let order =
            std::iter::once(f.entry.0).chain((0..f.blocks.len()).filter(|i| *i != f.entry.0));
        for index in order {
            let block = &f.blocks[index];
            text.push_str(&format!("b{index}:\n"));
            for (position, v) in block.parameters.iter().enumerate() {
                let mut incoming = Vec::new();
                if block.id == f.entry {
                    incoming.push(format!("[ %arg{position}, %prologue ]"));
                }
                for (predecessor, edge) in &incoming_edges[index] {
                    let entry = format!(
                        "[ %v{}, %{} ]",
                        edge.arguments[position].id.0, chunks[*predecessor].1
                    );
                    if !incoming.contains(&entry) {
                        incoming.push(entry);
                    }
                }
                text.push_str(&format!(
                    "  %v{} = phi {} {}\n",
                    v.id.0,
                    ty(data_sort(v.ty)?),
                    incoming.join(", ")
                ));
            }
            text.push_str(&chunks[index].0);
        }
        if guard_foreign {
            // A foreign callee that unwinds reaches this pad and aborts the process.
            text.push_str(
                "khan_ffi_unwind:\n  %khan_ffi_pad = landingpad { ptr, i32 }\n          cleanup\n  call void @khan_foreign_unwind()\n  unreachable\n",
            );
        }
        text.push_str("}\n\n");
    }
    if let Some(checked) = &checked {
        for wrapper in &checked.wrappers {
            emit_checked_wrapper(
                &mut text,
                &normalized,
                &wrapper.entry,
                wrapper.span,
                &wrapper.symbol,
            )?;
        }
    }
    if let Some(name) = entry {
        let f = normalized
            .program()
            .functions
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| failure("unknown entry function", Span::default()))?;
        if !f.inputs.is_empty() {
            return Err(failure(
                "native entry needs zero parameters",
                Span::default(),
            ));
        }
        let call = if f.outputs.is_empty() {
            format!("  call void {}()\n", symbol(name))
        } else {
            format!(
                "  %result = call {} {}()\n",
                results(&f.outputs)?,
                symbol(name)
            )
        };
        let mut cleanup = String::new();
        for (index, output) in f.outputs.iter().enumerate().rev() {
            let output = &data_sort(*output)?;
            if let Some(kind) = octet_kind(program.type_context(), *output) {
                let token = if f.outputs.len() == 1 {
                    "%result".to_owned()
                } else {
                    let n = format!("%entry_octet_{index}");
                    cleanup.push_str(&format!(
                        "  {n} = extractvalue {} %result, {index}\n",
                        results(&f.outputs)?
                    ));
                    n
                };
                cleanup.push_str(&format!(
                    "  call void @khan_octets_drop_v1(i64 {token}, i32 {kind}, i8 zeroext 0)\n"
                ));
                continue;
            }
            if partial && *output == Type::BufferI64 {
                let buffer = if f.outputs.len() == 1 {
                    "%result".to_owned()
                } else {
                    let name = format!("%entry_buffer_{index}");
                    cleanup.push_str(&format!(
                        "  {name} = extractvalue {} %result, {index}\n",
                        results(&f.outputs)?
                    ));
                    name
                };
                cleanup.push_str(&format!(
                    "  call void @khan_buffer_drop(i64 {buffer}, i8 zeroext 0)\n"
                ));
                continue;
            }
            if !matches!(output, Type::Defined(_)) {
                continue;
            }
            let Some(paths) = names.owner_paths.get(output) else {
                continue;
            };
            let record = if f.outputs.len() == 1 {
                "%result".to_owned()
            } else {
                let name = format!("%entry_owner_{index}");
                cleanup.push_str(&format!(
                    "  {name} = extractvalue {} %result, {index}\n",
                    results(&f.outputs)?
                ));
                name
            };
            if partial {
                let mut emitter = Emitter {
                    text: String::new(),
                    next: 1_000_000 + index * 1000,
                    label: "entry".into(),
                    checked: false,
                    checked_namespace: "khan_jit_",
                    failure_target: None,
                    result: "i32".into(),
                    span: Span::default(),
                    debug_location: None,
                };
                if view_contract && names.unions.contains_key(output) {
                    emitter.views_drop_value(*output, record, false, &names)?;
                } else {
                    emitter.partial_drop_value(*output, record, false, &names)?;
                }
                cleanup.push_str(&emitter.text);
                continue;
            }
            for (leaf, path) in paths.iter().enumerate().rev() {
                let path = path
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                cleanup.push_str(&format!("  %entry_leaf_{index}_{leaf} = extractvalue {} {record}, {path}\n  call void @khan_buffer_drop(i64 %entry_leaf_{index}_{leaf}, i8 zeroext 0)\n", ty(*output)));
            }
        }
        let mut registration = if let Some(p) = &names.partial {
            format!(
                "  %partial_scratch = alloca [128 x i8], align 8\n  %partial_context = call i64 @khan_partial_types_register_v{}(ptr @khan_partial_types, i64 {})\n  store i64 %partial_context, ptr @khan_partial_context, align 8\n",
                p.descriptor.version.number(),
                p.descriptor.bytes.len()
            )
        } else {
            String::new()
        };
        if returned_profile {
            let p = names.partial.as_ref().unwrap();
            let bytes = f.outputs.iter().try_fold(0usize, |bytes, &sort| {
                let ty = data_sort(sort)?;
                Ok::<_, Diagnostic>(bytes.max(p.record_bytes.get(&ty).copied().unwrap_or(0)))
            })?;
            if bytes > 4096 {
                return Err(failure(
                    "returned entry cleanup scratch exceeds 4096 bytes",
                    Span::default(),
                ));
            }
            if bytes != 0 {
                registration.push_str(&format!(
                    "  %returned_record_scratch = alloca [{bytes} x i8], align 8\n"
                ));
            }
        }
        text.push_str(&format!(
            "define i32 @main() {{\nentry:\n{registration}{call}{cleanup}  ret i32 0\n}}\n"
        ));
    }
    if let Some(exports) = wasm_exports {
        if view_contract {
            emit_lexical_wasm_wrappers(&mut text, &normalized, exports, &names)?;
        } else {
            emit_partial_wasm_wrappers(&mut text, &normalized, exports, &names)?;
        }
        // LLVM aggregate zeroing may lower to libc. This guest definition has
        // no imports; optnone prevents optimizing its loop back into memset.
        text.push_str("\ndeclare i32 @llvm.wasm.memory.size.i32(i32)\ndefine hidden ptr @memset(ptr %dest, i32 %value, i32 %count) noinline optnone {\nentry:\n  %pages = call i32 @llvm.wasm.memory.size.i32(i32 0)\n  %extent = shl i32 %pages, 16\n  %address = ptrtoint ptr %dest to i32\n  %address_ok = icmp ule i32 %address, %extent\n  %remaining = sub i32 %extent, %address\n  %range_ok = icmp ule i32 %count, %remaining\n  %bound_ok = icmp ule i32 %count, 1048576\n  %range = and i1 %address_ok, %range_ok\n  %safe = and i1 %range, %bound_ok\n  br i1 %safe, label %fill, label %fail\nfail:\n  call void @khan_fail(i32 103)\n  unreachable\nfill:\n  %byte = trunc i32 %value to i8\n  br label %loop\nloop:\n  %index = phi i32 [ 0, %fill ], [ %next, %body ]\n  %more = icmp ult i32 %index, %count\n  br i1 %more, label %body, label %done\nbody:\n  %at = getelementptr i8, ptr %dest, i32 %index\n  store i8 %byte, ptr %at, align 1\n  %next = add i32 %index, 1\n  br label %loop\ndone:\n  ret ptr %dest\n}\n");
    }
    if view_contract {
        text = text.replace(
            "@khan_partial_types_register_v2",
            "@khan_partial_types_register_views_v1",
        );
        for helper in ["len", "byte", "scalars", "scalar", "copy", "print"] {
            text = text.replace(
                &format!("@khan_octets_{helper}_v1"),
                &format!("@khan_octets_view_{helper}_v1"),
            );
        }
        text.push_str("declare void @khan_views_tick_v1()\ndeclare void @khan_views_enter_v1()\ndeclare void @khan_views_leave_v1()\ndeclare i64 @khan_octets_view_begin_v1(i64, i32, i64, i64)\ndeclare void @khan_octets_view_end_v1(i64)\n");
        text.push_str("; separate lexical-octets-native-v1 contract, old descriptor v2 bytes retained; no old native/Wasm/C/JIT authority widened\n");
    }
    if returned_profile && wasm_exports.is_none() {
        text = text.replace(
            "@khan_partial_types_register_v2",
            "@khan_partial_types_register_returned_v1",
        );
    }
    if let Some(debug) = debug {
        debug.finish(&mut text)?;
    }
    if partial_reservation
        .is_some_and(|reserved| text.len() > reserved || text.len() > MAX_CHECKED_IR_BYTES)
    {
        return Err(failure(
            "partial native LLVM rendered output exceeds reserved allowance",
            Span::default(),
        ));
    }
    if checked.as_ref().is_some_and(|checked| {
        text.len() > checked.reservation || text.len() > MAX_CHECKED_IR_BYTES
    }) {
        return Err(failure(
            "checked JIT LLVM rendered output allowance exhausted",
            Span::default(),
        ));
    }
    Ok(text)
}

fn emit_lexical_wasm_wrappers(
    text: &mut String,
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
    names: &NativeTypes,
) -> Result<(), Diagnostic> {
    let scalar = exports
        .iter()
        .filter(|name| {
            let f = program
                .program()
                .functions
                .iter()
                .find(|f| &f.name == *name)
                .unwrap();
            !f.outputs.iter().any(|t| !t.is_scalar())
        })
        .cloned()
        .collect::<Vec<_>>();
    emit_partial_wasm_wrappers(text, program, &scalar, names)?;
    for name in exports.iter().filter(|name| !scalar.contains(name)) {
        let f = program
            .program()
            .functions
            .iter()
            .find(|f| &f.name == name)
            .unwrap();
        text.push_str(&format!(
            "define void @{}() {{\nentry:\n  %partial_scratch = alloca [128 x i8], align 8\n  %partial_context = add i64 0, 1\n  store i64 1, ptr @khan_partial_context, align 8\n  %result = call {} {}()\n",
            partial_wasm_export_symbol(name), names.results(&f.outputs)?, symbol(name),
        ));
        let mut emitter = Emitter {
            text: String::new(),
            next: 1_000_000,
            label: "entry".into(),
            checked: false,
            checked_namespace: "khan_jit_",
            failure_target: None,
            result: "void".into(),
            span: Span::default(),
            debug_location: None,
        };
        for (index, ty) in f.outputs.iter().enumerate().rev() {
            let ty = &data_sort(*ty)?;
            if !names.owners.contains(ty) {
                continue;
            }
            let value = if f.outputs.len() == 1 {
                "%result".to_owned()
            } else {
                let value = format!("%terminal_{index}");
                emitter.line(format!(
                    "{value} = extractvalue {} %result, {index}",
                    names.results(&f.outputs)?
                ));
                value
            };
            emitter.views_drop_value(*ty, value, false, names)?;
        }
        emitter.line("ret void");
        text.push_str(&emitter.text);
        text.push_str("}\n");
    }
    Ok(())
}

fn emit_partial_wasm_wrappers(
    text: &mut String,
    program: &crate::kir::VerifiedProgram,
    exports: &[String],
    names: &NativeTypes,
) -> Result<(), Diagnostic> {
    for name in exports {
        let f = program
            .program()
            .functions
            .iter()
            .find(|f| &f.name == name)
            .unwrap();
        let params = f
            .inputs
            .iter()
            .enumerate()
            .map(|(i, t)| Ok(format!("{} %arg{i}", names.ty(data_sort(*t)?))))
            .collect::<Result<Vec<_>, Diagnostic>>()?
            .join(", ");
        let result = names.results(&f.outputs)?;
        text.push_str(&format!("define {result} @{}({params}) {{\nentry:\n  store i64 1, ptr @khan_partial_context, align 8\n", partial_wasm_export_symbol(name)));
        if f.outputs.is_empty() {
            text.push_str(&format!(
                "  call void {}({params})\n  ret void\n}}\n",
                symbol(name)
            ));
        } else {
            text.push_str(&format!(
                "  %result = call {result} {}({params})\n  ret {result} %result\n}}\n",
                symbol(name)
            ));
        }
    }
    Ok(())
}

fn emit_checked_wrapper(
    text: &mut String,
    program: &crate::kir::VerifiedProgram,
    entry: &str,
    entry_span: Span,
    wrapper: &str,
) -> Result<(), Diagnostic> {
    let f = program
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .ok_or_else(|| failure("unknown checked JIT entry", Span::default()))?;
    text.push_str(&format!(
        "define i32 @{wrapper}(ptr %ctx, ptr %inputs, ptr %outputs) {{\nentry:\n"
    ));
    text.push_str(&format!("  %initial = call i32 @khan_jit_status(ptr %ctx)\n  %initial_bad = icmp ne i32 %initial, 0\n  br i1 %initial_bad, label %failed, label %reserve\nreserve:\n  %reserved = call i32 @khan_jit_enter(ptr %ctx, i32 {}, i32 {})\n  %reserve_bad = icmp ne i32 %reserved, 0\n  br i1 %reserve_bad, label %failed, label %invoke\ninvoke:\n", entry_span.start, entry_span.end));
    let mut args = vec!["ptr %ctx".to_string()];
    for (index, t) in f.inputs.iter().enumerate() {
        let t = &data_sort(*t)?;
        text.push_str(&format!("  %inptr{index} = getelementptr i64, ptr %inputs, i64 {index}\n  %bits{index} = load i64, ptr %inptr{index}\n"));
        let value = match t {
            Type::I64 => format!("%bits{index}"),
            Type::I32 | Type::Bool => {
                text.push_str(&format!(
                    "  %in{index} = trunc i64 %bits{index} to {}\n",
                    scalar_ty(*t)
                ));
                format!("%in{index}")
            }
            Type::F32 => {
                text.push_str(&format!("  %short{index} = trunc i64 %bits{index} to i32\n  %in{index} = bitcast i32 %short{index} to float\n"));
                format!("%in{index}")
            }
            Type::F64 => {
                text.push_str(&format!(
                    "  %in{index} = bitcast i64 %bits{index} to double\n"
                ));
                format!("%in{index}")
            }
            Type::BufferI64 | Type::Defined(_) => {
                return Err(failure(
                    "checked JIT wrapper cannot expose a resource or nominal value",
                    Span::default(),
                ));
            }
        };
        args.push(format!("{} {value}", scalar_ty(*t)));
    }
    let rt = match f.outputs.as_slice() {
        [] => "void".to_owned(),
        [sort] => scalar_ty(data_sort(*sort)?).to_owned(),
        sorts => {
            let mut result = String::from("{ ");
            for (index, &sort) in sorts.iter().enumerate() {
                if index != 0 {
                    result.push_str(", ");
                }
                result.push_str(scalar_ty(data_sort(sort)?));
            }
            result.push_str(" }");
            result
        }
    };
    let assignment = if f.outputs.is_empty() {
        ""
    } else {
        "%result = "
    };
    text.push_str(&format!(
        "  {assignment}call {rt} {}({})\n",
        symbol(entry),
        args.join(", ")
    ));
    text.push_str("  call void @khan_jit_leave(ptr %ctx)\n  %status = call i32 @khan_jit_status(ptr %ctx)\n  %bad = icmp ne i32 %status, 0\n  br i1 %bad, label %failed, label %publish\npublish:\n");
    for (index, t) in f.outputs.iter().enumerate() {
        let t = &data_sort(*t)?;
        let value = if f.outputs.len() == 1 {
            "%result".to_string()
        } else {
            text.push_str(&format!(
                "  %out{index} = extractvalue {rt} %result, {index}\n"
            ));
            format!("%out{index}")
        };
        let bits = match t {
            Type::I64 => value,
            Type::I32 | Type::Bool => {
                text.push_str(&format!(
                    "  %outbits{index} = zext {} {value} to i64\n",
                    scalar_ty(*t)
                ));
                format!("%outbits{index}")
            }
            Type::F32 => {
                text.push_str(&format!("  %outshort{index} = bitcast float {value} to i32\n  %outbits{index} = zext i32 %outshort{index} to i64\n"));
                format!("%outbits{index}")
            }
            Type::F64 => {
                text.push_str(&format!(
                    "  %outbits{index} = bitcast double {value} to i64\n"
                ));
                format!("%outbits{index}")
            }
            Type::BufferI64 | Type::Defined(_) => {
                return Err(failure(
                    "checked JIT wrapper cannot expose a resource or nominal value",
                    Span::default(),
                ));
            }
        };
        text.push_str(&format!("  %outptr{index} = getelementptr i64, ptr %outputs, i64 {index}\n  store i64 {bits}, ptr %outptr{index}\n"));
    }
    text.push_str("  ret i32 0\nfailed:\n  %failure = call i32 @khan_jit_status(ptr %ctx)\n  ret i32 %failure\n}\n");
    Ok(())
}

fn foreign_ty(ty_value: Type) -> &'static str {
    if ty_value == Type::Bool {
        "i32"
    } else {
        scalar_ty(ty_value)
    }
}
fn operand(value: crate::kir::Value) -> Result<Operand, Diagnostic> {
    Ok(Operand {
        value: format!("%v{}", value.id.0),
        ty: data_sort(value.ty)?,
    })
}
struct Emitter {
    text: String,
    next: usize,
    label: String,
    checked: bool,
    checked_namespace: &'static str,
    failure_target: Option<&'static str>,
    result: String,
    span: Span,
    debug_location: Option<usize>,
}
fn llvm_indices(path: &[u32]) -> String {
    path.iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
fn partial_instruction_scratch(
    kind: &crate::kir::InstructionKind,
    p: &PartialTypes,
) -> Result<Option<crate::partial_abi::Scratch>, Diagnostic> {
    use crate::kir::InstructionKind as I;
    let count = |ty: Type| p.members.get(&ty).map_or(0, Vec::len);
    let (path, operands, rows) = match kind {
        I::OwnerRecordConstruct { output, fields } => (
            0,
            fields.len(),
            count(data_sort(output.ty)?).saturating_sub(1),
        ),
        I::OwnerMove { input, .. } => (0, 0, count(data_sort(input.ty)?)),
        I::OwnerDrop { .. } => (0, 0, 0),
        I::OwnerFieldTake { output, path, .. } => (
            path.len(),
            0,
            count(data_sort(output.ty)?) + path.len().saturating_sub(1),
        ),
        I::OwnerFieldInit { incoming, path, .. } | I::OwnerFieldReplace { incoming, path, .. } => (
            path.len(),
            1,
            count(data_sort(incoming.ty)?) + path.len().saturating_sub(1),
        ),
        I::OwnerRecordField { .. } | I::FieldProjectBegin { .. } => (1, 0, 0),
        _ => return Ok(None),
    };
    crate::partial_abi::Scratch::checked(path, operands, rows)
        .map(Some)
        .map_err(partial_failure)
}
impl Emitter {
    fn partial_pointer(&mut self, offset: usize) -> String {
        let id = self.id();
        self.line(format!(
            "%v{id} = getelementptr i8, ptr %partial_scratch, i64 {offset}"
        ));
        format!("%v{id}")
    }
    fn partial_store(&mut self, offset: usize, ty: &str, value: impl AsRef<str>) {
        let ptr = self.partial_pointer(offset);
        self.line(format!(
            "store {ty} {}, ptr {ptr}, align {}",
            value.as_ref(),
            if ty == "i32" { 4 } else { 8 }
        ));
    }
    fn partial_load(&mut self, offset: usize, ty: &str) -> String {
        let ptr = self.partial_pointer(offset);
        let id = self.id();
        self.line(format!(
            "%v{id} = load {ty}, ptr {ptr}, align {}",
            if ty == "i32" { 4 } else { 8 }
        ));
        format!("%v{id}")
    }
    fn returned_record_sync(
        &mut self,
        ty: Type,
        value: String,
        mode: u8,
        names: &NativeTypes,
    ) -> String {
        let Some(p) = &names.partial else {
            return value;
        };
        let Some(bytes) = p.record_bytes.get(&ty).filter(|_| p.returned) else {
            return value;
        };
        self.line(format!(
            "store {} {value}, ptr %returned_record_scratch, align 8",
            names.ty(ty)
        ));
        self.line(format!("call void @khan_returned_record_sync_v1(ptr %returned_record_scratch, i64 {bytes}, i32 {}, i8 zeroext {mode})", p.descriptor.row(ty).unwrap()));
        let id = self.id();
        self.line(format!(
            "%v{id} = load {}, ptr %returned_record_scratch, align 8",
            names.ty(ty)
        ));
        format!("%v{id}")
    }
    fn returned_fresh_value(
        &mut self,
        input: crate::kir::Value,
        names: &NativeTypes,
    ) -> Result<crate::kir::Value, Diagnostic> {
        let original = format!("%v{}", input.id.0);
        let value = self.returned_record_sync(data_sort(input.ty)?, original.clone(), 0, names);
        if value == original {
            return Ok(input);
        }
        let output = crate::kir::Value {
            id: crate::kir::ValueId(self.id()),
            ty: input.ty,
        };
        self.partial_assign(output, value, names)?;
        Ok(output)
    }
    fn returned_token(&mut self, ty: Type, value: &str, names: &NativeTypes) -> String {
        if matches!(
            names.partial.as_ref().unwrap().context.definition_of(ty),
            Ok(crate::type_context::TypeDefinition::Record { .. })
        ) {
            self.partial_extract(ty, value, &[0], names)
        } else {
            value.to_owned()
        }
    }
    fn returned_replace(
        &mut self,
        ty: Type,
        value: &str,
        token: &str,
        names: &NativeTypes,
    ) -> String {
        if matches!(
            names.partial.as_ref().unwrap().context.definition_of(ty),
            Ok(crate::type_context::TypeDefinition::Record { .. })
        ) {
            self.partial_insert(ty, value, "i64", token, &[0], names)
        } else {
            token.to_owned()
        }
    }
    fn returned_borrow_value(
        &mut self,
        input: crate::kir::Value,
        output: crate::kir::Value,
        path: &[usize],
        mode: crate::ast::ParameterMode,
        names: &NativeTypes,
    ) -> Result<String, Diagnostic> {
        let value =
            self.returned_record_sync(data_sort(input.ty)?, format!("%v{}", input.id.0), 0, names);
        let source = self.returned_token(data_sort(input.ty)?, &value, names);
        let projected = if path.is_empty() {
            value
        } else {
            self.partial_access(data_sort(input.ty)?, &value, path, names)?;
            let indices = crate::partial_abi::llvm_payload_path(
                &names.partial.as_ref().unwrap().context,
                data_sort(input.ty)?,
                &path.iter().map(|p| *p as u32).collect::<Vec<_>>(),
            )
            .map_err(partial_failure)?;
            self.partial_extract(data_sort(input.ty)?, &value, &indices, names)
        };
        let target = self.returned_token(data_sort(output.ty)?, &projected, names);
        let token = format!("%v{}", self.id());
        self.line(format!(
            "{token} = call i64 @khan_returned_borrow_v1(i64 {source}, i64 {target}, i32 {})",
            u8::from(mode == crate::ast::ParameterMode::InOut)
        ));
        Ok(self.returned_replace(data_sort(output.ty)?, &projected, &token, names))
    }
    fn returned_move_value(
        &mut self,
        input: crate::kir::Value,
        mode: crate::ast::ParameterMode,
        names: &NativeTypes,
    ) -> Result<String, Diagnostic> {
        let value =
            self.returned_record_sync(data_sort(input.ty)?, format!("%v{}", input.id.0), 0, names);
        let old = self.returned_token(data_sort(input.ty)?, &value, names);
        let token = format!("%v{}", self.id());
        self.line(format!(
            "{token} = call i64 @khan_returned_move_v1(i64 {old}, i32 {})",
            u8::from(mode == crate::ast::ParameterMode::InOut)
        ));
        Ok(self.returned_replace(data_sort(input.ty)?, &value, &token, names))
    }
    fn returned_end_value(
        &mut self,
        input: crate::kir::Value,
        conditional: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let token = self.returned_token(data_sort(input.ty)?, &format!("%v{}", input.id.0), names);
        self.line(format!(
            "call void @khan_returned_end_v1(i64 {token}, i8 zeroext {})",
            u8::from(conditional)
        ));
        Ok(())
    }
    fn returned_handoff(
        &mut self,
        function: &crate::kir::Function,
        values: &[crate::kir::Value],
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let count = returned_handoff_cells(function)?;
        let mut cells = Vec::new();
        cells.try_reserve_exact(count).map_err(|_| {
            failure(
                "returned-loan handoff scratch allocation failed",
                Span::default(),
            )
        })?;
        cells.push(function.inputs.len().to_string());
        cells.push(function.result_loans.iter().flatten().count().to_string());
        for (index, ty) in function.inputs.iter().enumerate() {
            cells.push(
                if matches!(
                    function.input_modes[index],
                    crate::ast::ParameterMode::In | crate::ast::ParameterMode::InOut
                ) {
                    self.returned_token(data_sort(*ty)?, &format!("%arg{index}"), names)
                } else {
                    "0".to_owned()
                },
            );
        }
        for (value, relationship) in values.iter().zip(&function.result_loans) {
            if let Some(relationship) = relationship {
                cells.push(self.returned_token(
                    data_sort(value.ty)?,
                    &format!("%v{}", value.id.0),
                    names,
                ));
                cells.push(relationship.input.to_string());
                cells.push(
                    u8::from(relationship.mode == crate::ast::ParameterMode::InOut).to_string(),
                );
                cells.push(relationship.path.len().to_string());
                for step in &relationship.path {
                    let LoanPathStep::RecordField(index) = step else {
                        return Err(failure(
                            "unsupported returned-loan path step",
                            Span::default(),
                        ));
                    };
                    cells.push("0".to_owned());
                    cells.push(index.to_string());
                }
            }
        }
        if cells.len() > 262144 {
            return Err(failure(
                "returned-loan handoff scratch exhausted",
                Span::default(),
            ));
        }
        for (index, value) in cells.iter().enumerate() {
            let ptr = self.id();
            self.line(format!(
                "%v{ptr} = getelementptr i64, ptr %returned_scratch, i64 {index}"
            ));
            self.line(format!("store i64 {value}, ptr %v{ptr}, align 8"));
        }
        self.line(format!(
            "call void @khan_returned_handoff_v2(ptr %returned_scratch, i64 {})",
            cells.len()
        ));
        Ok(())
    }
    fn partial_extract(
        &mut self,
        ty: Type,
        value: &str,
        path: &[u32],
        names: &NativeTypes,
    ) -> String {
        if path.is_empty() {
            return value.into();
        }
        let id = self.id();
        self.line(format!(
            "%v{id} = extractvalue {} {value}, {}",
            names.ty(ty),
            llvm_indices(path)
        ));
        format!("%v{id}")
    }
    fn partial_insert(
        &mut self,
        ty: Type,
        value: &str,
        field_ty: &str,
        field: &str,
        path: &[u32],
        names: &NativeTypes,
    ) -> String {
        let id = self.id();
        self.line(format!(
            "%v{id} = insertvalue {} {value}, {field_ty} {field}, {}",
            names.ty(ty),
            llvm_indices(path)
        ));
        format!("%v{id}")
    }
    fn partial_txn(
        &mut self,
        operation: (crate::partial_abi::Opcode, Type),
        root: Option<&str>,
        path: &[usize],
        operands: &[crate::kir::Value],
        capacity: usize,
        names: &NativeTypes,
    ) -> Result<crate::partial_abi::Scratch, Diagnostic> {
        let (opcode, ty) = operation;
        let p = names.partial.as_ref().unwrap();
        let path = path
            .iter()
            .map(|n| {
                u32::try_from(*n).map_err(|_| failure("partial path index overflow", self.span))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let scratch = crate::partial_abi::Scratch::checked(path.len(), operands.len(), capacity)
            .map_err(partial_failure)?;
        let mut template = if p.descriptor.version == crate::partial_abi::Version::RecordsV1 {
            scratch.template(
                opcode,
                p.descriptor.row(ty).map_err(partial_failure)?,
                &path,
            )
        } else {
            scratch.template_for(
                opcode,
                p.descriptor.row(ty).map_err(partial_failure)?,
                &path,
                p.descriptor.version,
            )
        }
        .map_err(partial_failure)?;
        for (index, operand) in operands.iter().enumerate() {
            scratch
                .operand(
                    &mut template,
                    index,
                    &p.context,
                    &p.descriptor,
                    data_sort(operand.ty)?,
                    0,
                    0,
                )
                .map_err(partial_failure)?;
        }
        self.line(format!(
            "call void @llvm.memset.p0.i64(ptr %partial_scratch, i8 0, i64 {}, i1 false)",
            scratch.bytes
        ));
        for (index, bytes) in template.as_chunks::<8>().0.iter().enumerate() {
            let value = u64::from_le_bytes(*bytes);
            if value != 0 {
                self.partial_store(index * 8, "i64", value.to_string());
            }
        }
        self.partial_store(16, "i64", "%partial_context");
        if let Some(root) = root {
            let token = self.partial_extract(ty, root, &[0], names);
            let revision = self.partial_extract(ty, root, &[1], names);
            self.partial_store(32, "i64", token);
            self.partial_store(40, "i64", revision);
        }
        for (index, operand) in operands.iter().enumerate() {
            let copy = p
                .context
                .capabilities_of(data_sort(operand.ty)?)
                .map_err(|e| failure(e.to_string(), self.span))?
                .copy;
            let kind = if copy {
                0
            } else if data_sort(operand.ty)? == Type::BufferI64
                || octet_kind(&p.context, data_sort(operand.ty)?).is_some()
            {
                1
            } else {
                2
            };
            let row = p
                .descriptor
                .row(data_sort(operand.ty)?)
                .map_err(partial_failure)?;
            self.partial_store(
                scratch.operands + index * 24,
                "i64",
                ((u64::from(row) << 32) | kind).to_string(),
            );
            if !copy {
                let value = format!("%v{}", operand.id.0);
                let token = if kind == 1 {
                    value.clone()
                } else {
                    self.partial_extract(data_sort(operand.ty)?, &value, &[0], names)
                };
                self.partial_store(scratch.operands + index * 24 + 8, "i64", token);
                if kind == 2 {
                    let revision =
                        self.partial_extract(data_sort(operand.ty)?, &value, &[1], names);
                    self.partial_store(scratch.operands + index * 24 + 16, "i64", revision);
                }
            }
        }
        self.line(format!(
            "call void @khan_partial_owner_txn_v{}(ptr %partial_scratch, i64 {})",
            p.descriptor.version.number(),
            scratch.bytes
        ));
        Ok(scratch)
    }
    /// Match runtime-authorized rows against each typed occurrence. Zeroed holes
    /// cannot match an issued token. Equal-token rows still update root revisions.
    fn partial_apply_rows(
        &mut self,
        ty: Type,
        base: String,
        scratch: crate::partial_abi::Scratch,
        names: &NativeTypes,
    ) -> String {
        let p = names.partial.as_ref().unwrap();
        let Some(members) = p.members.get(&ty) else {
            return base;
        };
        if members.is_empty() || scratch.result_capacity == 0 {
            return base;
        }
        let count = self.partial_load(104, "i32");
        let start = self.label.clone();
        let loop_label = self.label_id();
        let body = self.label_id();
        let done = self.label_id();
        let index = self.id();
        let aggregate = self.id();
        let next_index = self.id();
        let final_value = self.id();
        self.line(format!("br label %{loop_label}"));
        self.at(loop_label.clone());
        self.line(format!(
            "%v{index} = phi i32 [ 0, %{start} ], [ %v{next_index}, %{body} ]"
        ));
        self.line(format!(
            "%v{aggregate} = phi {} [ {base}, %{start} ], [ %v{final_value}, %{body} ]",
            names.ty(ty)
        ));
        let more = self.id();
        self.line(format!("%v{more} = icmp ult i32 %v{index}, {count}"));
        self.line(format!("br i1 %v{more}, label %{body}, label %{done}"));
        self.at(body.clone());
        let wide = self.id();
        let relative = self.id();
        let offset = self.id();
        let row_ptr = self.id();
        self.line(format!("%v{wide} = zext i32 %v{index} to i64"));
        self.line(format!("%v{relative} = mul i64 %v{wide}, 32"));
        self.line(format!(
            "%v{offset} = add i64 %v{relative}, {}",
            scratch.results
        ));
        self.line(format!(
            "%v{row_ptr} = getelementptr i8, ptr %partial_scratch, i64 %v{offset}"
        ));
        let descriptor_ptr = self.id();
        let descriptor = self.id();
        self.line(format!(
            "%v{descriptor_ptr} = getelementptr i8, ptr %v{row_ptr}, i64 4"
        ));
        self.line(format!(
            "%v{descriptor} = load i32, ptr %v{descriptor_ptr}, align 4"
        ));
        let mut loads = Vec::new();
        for offset in [8, 16, 24] {
            let ptr = self.id();
            let value = self.id();
            self.line(format!(
                "%v{ptr} = getelementptr i8, ptr %v{row_ptr}, i64 {offset}"
            ));
            self.line(format!("%v{value} = load i64, ptr %v{ptr}, align 8"));
            loads.push(format!("%v{value}"));
        }
        let mut current = format!("%v{aggregate}");
        for member in members {
            let token = self.partial_extract(ty, &current, &member.token, names);
            let matches = self.id();
            let token_matches = self.id();
            let descriptor_matches = self.id();
            let selected = self.id();
            self.line(format!(
                "%v{token_matches} = icmp eq i64 {token}, {}",
                loads[0]
            ));
            self.line(format!(
                "%v{descriptor_matches} = icmp eq i32 %v{descriptor}, {}",
                p.descriptor
                    .row(member.ty)
                    .expect("validated occurrence descriptor")
            ));
            self.line(format!(
                "%v{matches} = and i1 %v{token_matches}, %v{descriptor_matches}"
            ));
            self.line(format!(
                "%v{selected} = select i1 %v{matches}, i64 {}, i64 {token}",
                loads[1]
            ));
            current = if member.token.is_empty() {
                format!("%v{selected}")
            } else {
                self.partial_insert(
                    ty,
                    &current,
                    "i64",
                    &format!("%v{selected}"),
                    &member.token,
                    names,
                )
            };
            if let Some(path) = &member.revision {
                let old = self.partial_extract(ty, &current, path, names);
                let selected = self.id();
                self.line(format!(
                    "%v{selected} = select i1 %v{matches}, i64 {}, i64 {old}",
                    loads[2]
                ));
                current =
                    self.partial_insert(ty, &current, "i64", &format!("%v{selected}"), path, names);
            }
        }
        self.line(format!(
            "%v{final_value} = freeze {} {current}",
            names.ty(ty)
        ));
        self.line(format!("%v{next_index} = add i32 %v{index}, 1"));
        self.line(format!("br label %{loop_label}"));
        self.at(done);
        format!("%v{aggregate}")
    }
    fn partial_header(&mut self, ty: Type, base: String, names: &NativeTypes) -> String {
        let token = self.partial_load(72, "i64");
        let revision = self.partial_load(80, "i64");
        let result = self.partial_insert(ty, &base, "i64", &token, &[0], names);
        self.partial_insert(ty, &result, "i64", &revision, &[1], names)
    }
    fn partial_assign(
        &mut self,
        output: crate::kir::Value,
        value: String,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        self.line(format!(
            "%v{} = freeze {} {value}",
            output.id.0,
            names.ty(data_sort(output.ty)?)
        ));
        Ok(())
    }
    fn partial_construct(
        &mut self,
        output: crate::kir::Value,
        fields: &[crate::kir::Value],
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let mut base = String::from("zeroinitializer");
        let mut actual_fields = Vec::with_capacity(fields.len());
        for (index, field) in fields.iter().enumerate() {
            let field = self.returned_fresh_value(*field, names)?;
            actual_fields.push(field);
            base = self.partial_insert(
                data_sort(output.ty)?,
                &base,
                &names.ty(data_sort(field.ty)?),
                &format!("%v{}", field.id.0),
                &[2, index as u32],
                names,
            );
        }
        let capacity = names.partial.as_ref().unwrap().members[&data_sort(output.ty)?].len() - 1;
        if names.partial.as_ref().unwrap().returned {
            self.line(format!(
                "call void @khan_returned_record_reserve_v1(i32 {})",
                names
                    .partial
                    .as_ref()
                    .unwrap()
                    .descriptor
                    .row(data_sort(output.ty)?)
                    .unwrap()
            ));
        }
        let s = self.partial_txn(
            (crate::partial_abi::Opcode::Create, data_sort(output.ty)?),
            None,
            &[],
            &actual_fields,
            capacity,
            names,
        )?;
        let base = self.partial_apply_rows(data_sort(output.ty)?, base, s, names);
        let base = self.partial_header(data_sort(output.ty)?, base, names);
        let base = self.returned_record_sync(data_sort(output.ty)?, base, 2, names);
        self.partial_assign(output, base, names)?;
        Ok(())
    }
    fn partial_move(
        &mut self,
        output: crate::kir::Value,
        input: crate::kir::Value,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let base =
            self.returned_record_sync(data_sort(input.ty)?, format!("%v{}", input.id.0), 0, names);
        let capacity = names.partial.as_ref().unwrap().members[&data_sort(input.ty)?].len();
        let s = self.partial_txn(
            (crate::partial_abi::Opcode::Move, data_sort(input.ty)?),
            Some(&base),
            &[],
            &[],
            capacity,
            names,
        )?;
        let value = self.partial_apply_rows(data_sort(input.ty)?, base, s, names);
        let value = self.partial_header(data_sort(input.ty)?, value, names);
        let value = self.returned_record_sync(data_sort(output.ty)?, value, 2, names);
        self.partial_assign(output, value, names)?;
        Ok(())
    }
    fn views_move_value(
        &mut self,
        ty: Type,
        value: String,
        names: &NativeTypes,
    ) -> Result<String, Diagnostic> {
        if let Some(payloads) = names.unions.get(&ty) {
            let tag = self.partial_extract(ty, &value, &[0], names);
            let done = self.label_id();
            let fail = self.label_id();
            let labels = payloads.iter().map(|_| self.label_id()).collect::<Vec<_>>();
            self.line(format!(
                "switch i32 {tag}, label %{fail} [ {} ]",
                labels
                    .iter()
                    .enumerate()
                    .map(|(i, l)| format!("i32 {i}, label %{l}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            self.at(fail);
            self.fail_return(106);
            let mut incoming = Vec::new();
            for (index, payload_ty) in payloads.iter().enumerate() {
                self.at(labels[index].clone());
                let payload = self.partial_extract(ty, &value, &[(index + 1) as u32], names);
                let payload = if names.owners.contains(payload_ty) {
                    self.views_move_value(*payload_ty, payload, names)?
                } else {
                    payload
                };
                let updated = self.partial_insert(
                    ty,
                    &value,
                    &names.ty(*payload_ty),
                    &payload,
                    &[(index + 1) as u32],
                    names,
                );
                incoming.push(format!("[ {updated}, %{} ]", self.label));
                self.line(format!("br label %{done}"));
            }
            self.at(done);
            let id = self.id();
            self.line(format!(
                "%v{id} = phi {} {}",
                names.ty(ty),
                incoming.join(", ")
            ));
            Ok(format!("%v{id}"))
        } else if ty == Type::BufferI64
            || crate::octets::matches_type(&names.partial.as_ref().unwrap().context, ty, true)
            || crate::octets::matches_type(&names.partial.as_ref().unwrap().context, ty, false)
        {
            let id = self.id();
            let helper = if ty == Type::BufferI64 {
                format!("call i64 @khan_buffer_move(i64 {value})")
            } else {
                let kind = if crate::octets::matches_type(
                    &names.partial.as_ref().unwrap().context,
                    ty,
                    true,
                ) {
                    1
                } else {
                    2
                };
                format!("call i64 @khan_octets_move_v1(i64 {value}, i32 {kind})")
            };
            self.line(format!("%v{id} = {helper}"));
            Ok(format!("%v{id}"))
        } else {
            let input = crate::kir::Value {
                id: crate::kir::ValueId(self.id()),
                ty: InterfaceSort::Data(ty),
            };
            self.partial_assign(input, value, names)?;
            let output = crate::kir::Value {
                id: crate::kir::ValueId(self.id()),
                ty: InterfaceSort::Data(ty),
            };
            self.partial_move(output, input, names)?;
            Ok(format!("%v{}", output.id.0))
        }
    }
    fn views_drop_value(
        &mut self,
        ty: Type,
        value: String,
        conditional: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        if let Some(payloads) = names.unions.get(&ty) {
            let tag = self.partial_extract(ty, &value, &[0], names);
            let done = self.label_id();
            let fail = self.label_id();
            let labels = payloads.iter().map(|_| self.label_id()).collect::<Vec<_>>();
            self.line(format!(
                "switch i32 {tag}, label %{fail} [ {} ]",
                labels
                    .iter()
                    .enumerate()
                    .map(|(i, l)| format!("i32 {i}, label %{l}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            self.at(fail);
            self.fail_return(106);
            for (index, payload_ty) in payloads.iter().enumerate() {
                self.at(labels[index].clone());
                if names.owners.contains(payload_ty) {
                    let payload = self.partial_extract(ty, &value, &[(index + 1) as u32], names);
                    self.views_drop_value(*payload_ty, payload, conditional, names)?;
                }
                self.line(format!("br label %{done}"));
            }
            self.at(done);
            Ok(())
        } else if ty == Type::BufferI64 {
            self.line(format!(
                "call void @khan_buffer_drop(i64 {value}, i8 zeroext {})",
                u8::from(conditional)
            ));
            Ok(())
        } else if let Some(kind) = octet_kind(&names.partial.as_ref().unwrap().context, ty) {
            self.line(format!(
                "call void @khan_octets_drop_v1(i64 {value}, i32 {kind}, i8 zeroext {})",
                u8::from(conditional)
            ));
            Ok(())
        } else {
            self.partial_drop_value(ty, value, conditional, names)
        }
    }
    fn partial_drop(
        &mut self,
        owner: crate::kir::Value,
        conditional: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        self.partial_drop_value(
            data_sort(owner.ty)?,
            format!("%v{}", owner.id.0),
            conditional,
            names,
        )
    }
    fn partial_drop_value(
        &mut self,
        ty: Type,
        value: String,
        conditional: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let value = self.returned_record_sync(ty, value, u8::from(conditional), names);
        let op = if conditional {
            crate::partial_abi::Opcode::DropIfLive
        } else {
            crate::partial_abi::Opcode::Drop
        };
        self.partial_txn((op, ty), Some(&value), &[], &[], 0, names)?;
        Ok(())
    }
    fn partial_access(
        &mut self,
        ty: Type,
        value: &str,
        path: &[usize],
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        if names
            .partial
            .as_ref()
            .unwrap()
            .context
            .capabilities_of(ty)
            .is_ok_and(|c| c.copy)
        {
            return Ok(());
        }
        self.partial_txn(
            (crate::partial_abi::Opcode::Access, ty),
            Some(value),
            path,
            &[],
            0,
            names,
        )?;
        Ok(())
    }
    fn partial_take(
        &mut self,
        parent_in: crate::kir::Value,
        parent_out: crate::kir::Value,
        output: crate::kir::Value,
        path: &[usize],
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let p = names.partial.as_ref().unwrap();
        let physical = crate::partial_abi::llvm_payload_path(
            &p.context,
            data_sort(parent_in.ty)?,
            &path.iter().map(|x| *x as u32).collect::<Vec<_>>(),
        )
        .map_err(partial_failure)?;
        let input = self.returned_record_sync(
            data_sort(parent_in.ty)?,
            format!("%v{}", parent_in.id.0),
            0,
            names,
        );
        let extracted = self.partial_extract(data_sort(parent_in.ty)?, &input, &physical, names);
        let capacity = p.members.get(&data_sort(output.ty)?).map_or(0, Vec::len)
            + path.len().saturating_sub(1);
        let s = self.partial_txn(
            (crate::partial_abi::Opcode::Take, data_sort(parent_in.ty)?),
            Some(&input),
            path,
            &[],
            capacity,
            names,
        )?;
        let cleared = self.partial_insert(
            data_sort(parent_in.ty)?,
            &input,
            &names.ty(data_sort(output.ty)?),
            "zeroinitializer",
            &physical,
            names,
        );
        let parent = self.partial_apply_rows(data_sort(parent_in.ty)?, cleared, s, names);
        let parent = self.partial_header(data_sort(parent_in.ty)?, parent, names);
        let parent = self.returned_record_sync(data_sort(parent_out.ty)?, parent, 2, names);
        self.partial_assign(parent_out, parent, names)?;
        let extracted = self.partial_apply_rows(data_sort(output.ty)?, extracted, s, names);
        self.partial_assign(output, extracted, names)?;
        Ok(())
    }
    fn partial_install(
        &mut self,
        parent_in: crate::kir::Value,
        parent_out: crate::kir::Value,
        incoming: crate::kir::Value,
        path: &[usize],
        replace: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let incoming = self.returned_fresh_value(incoming, names)?;
        let p = names.partial.as_ref().unwrap();
        let physical = crate::partial_abi::llvm_payload_path(
            &p.context,
            data_sort(parent_in.ty)?,
            &path.iter().map(|x| *x as u32).collect::<Vec<_>>(),
        )
        .map_err(partial_failure)?;
        let capacity = p.members.get(&data_sort(incoming.ty)?).map_or(0, Vec::len)
            + path.len().saturating_sub(1);
        let input = self.returned_record_sync(
            data_sort(parent_in.ty)?,
            format!("%v{}", parent_in.id.0),
            0,
            names,
        );
        let s = self.partial_txn(
            (
                if replace {
                    crate::partial_abi::Opcode::Replace
                } else {
                    crate::partial_abi::Opcode::Init
                },
                data_sort(parent_in.ty)?,
            ),
            Some(&input),
            path,
            &[incoming],
            capacity,
            names,
        )?;
        let installed = self.partial_insert(
            data_sort(parent_in.ty)?,
            &input,
            &names.ty(data_sort(incoming.ty)?),
            &format!("%v{}", incoming.id.0),
            &physical,
            names,
        );
        let parent = self.partial_apply_rows(data_sort(parent_in.ty)?, installed, s, names);
        let parent = self.partial_header(data_sort(parent_in.ty)?, parent, names);
        let parent = self.returned_record_sync(data_sort(parent_out.ty)?, parent, 2, names);
        self.partial_assign(parent_out, parent, names)?;
        Ok(())
    }
    fn rekey_record(
        &mut self,
        output: crate::kir::Value,
        input: String,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        let paths = &names.owner_paths[&data_sort(output.ty)?];
        let record_type = names.ty(data_sort(output.ty)?);
        for (index, path) in paths.iter().enumerate() {
            let leaf = self.id();
            let pointer = self.id();
            let path = path
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            self.line(format!(
                "%v{leaf} = extractvalue {record_type} {input}, {path}"
            ));
            self.line(format!(
                "%v{pointer} = getelementptr i64, ptr %owning_scratch, i64 {index}"
            ));
            self.line(format!("store i64 %v{leaf}, ptr %v{pointer}, align 8"));
        }
        self.line(format!(
            "call void @khan_owning_record_rekey_v1(ptr %owning_scratch, i64 {})",
            paths.len()
        ));
        let mut previous = input;
        for (index, path) in paths.iter().enumerate() {
            let pointer = self.id();
            let leaf = self.id();
            let name = if index + 1 == paths.len() {
                format!("%v{}", output.id.0)
            } else {
                format!("%v{}", self.id())
            };
            let path = path
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            self.line(format!(
                "%v{pointer} = getelementptr i64, ptr %owning_scratch, i64 {index}"
            ));
            self.line(format!("%v{leaf} = load i64, ptr %v{pointer}, align 8"));
            self.line(format!(
                "{name} = insertvalue {record_type} {previous}, i64 %v{leaf}, {path}"
            ));
            previous = name;
        }
        Ok(())
    }
    fn drop_record(
        &mut self,
        owner: crate::kir::Value,
        conditional: bool,
        names: &NativeTypes,
    ) -> Result<(), Diagnostic> {
        for path in names.owner_paths[&data_sort(owner.ty)?].iter().rev() {
            let leaf = self.id();
            let path = path
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            self.line(format!(
                "%v{leaf} = extractvalue {} %v{}, {path}",
                names.ty(data_sort(owner.ty)?),
                owner.id.0
            ));
            self.line(format!(
                "call void @khan_buffer_drop(i64 %v{leaf}, i8 zeroext {})",
                u8::from(conditional)
            ));
        }
        Ok(())
    }
    fn id(&mut self) -> usize {
        let id = self.next;
        self.next += 1;
        id
    }
    fn label_id(&mut self) -> String {
        format!("cg{}", self.id())
    }
    /// Records the calling Khan frame before a foreign call; returns its SSA name.
    fn foreign_enter(&mut self) -> String {
        let pointer = format!("%ffi_fp{}", self.id());
        let frame = format!("%ffi_fa{}", self.id());
        self.line(format!("{pointer} = call ptr @llvm.frameaddress.p0(i32 0)"));
        self.line(format!("{frame} = ptrtoint ptr {pointer} to i64"));
        self.line(format!("call void @khan_foreign_enter(i64 {frame})"));
        frame
    }
    /// Rewrites a `call` into an `invoke` whose unwind edge is the function's
    /// foreign-unwind block; returns the invoke text and the continuation label.
    fn foreign_invoke(&mut self, call: &str) -> (String, String) {
        let resume = self.label_id();
        let (prefix, rest) = match call.find("call ") {
            Some(at) => (&call[..at], &call[at + "call ".len()..]),
            None => ("", call),
        };
        (
            format!("{prefix}invoke {rest} to label %{resume} unwind label %khan_ffi_unwind"),
            resume,
        )
    }
    fn foreign_leave(&mut self, frame: &str) {
        self.line(format!("call void @khan_foreign_leave(i64 {frame})"));
    }
    fn foreign_resume(&mut self, resume: String, frame: &str) {
        self.at(resume);
        self.foreign_leave(frame);
    }
    fn line(&mut self, text: impl AsRef<str>) {
        self.text.push_str("  ");
        self.text.push_str(text.as_ref());
        if let Some(location) = self.debug_location {
            self.text.push_str(&format!(", !dbg !{location}"));
        }
        self.text.push('\n');
    }
    fn at(&mut self, label: String) {
        self.text.push_str(&label);
        self.text.push_str(":\n");
        self.label = label;
    }
    fn reg(&mut self, t: Type, instruction: String) -> Operand {
        let value = format!("%v{}", self.id());
        self.line(format!("{value} = {instruction}"));
        Operand { value, ty: t }
    }
    fn assign(&mut self, output: crate::kir::Value, result: Operand) -> Result<(), Diagnostic> {
        if result.value != format!("%v{}", output.id.0) {
            self.line(format!(
                "%v{} = bitcast {} {} to {}",
                output.id.0,
                scalar_ty(result.ty),
                result.value,
                scalar_ty(data_sort(output.ty)?)
            ));
        }
        Ok(())
    }
    fn guard(&mut self, condition: Operand, code: i32) {
        let failed = self.label_id();
        let passed = self.label_id();
        self.line(format!(
            "br i1 {}, label %{failed}, label %{passed}",
            condition.value
        ));
        self.at(failed);
        self.fail_return(code);
        self.at(passed);
    }
    fn fail_return(&mut self, code: i32) {
        if self.checked {
            self.line(format!(
                "call void @{}fail(ptr %ctx, i32 {code}, i32 {}, i32 {})",
                self.checked_namespace, self.span.start, self.span.end
            ));
            self.zero_return();
        } else {
            self.line(format!("call void @khan_fail(i32 {code})"));
            self.line("unreachable");
        }
    }
    fn zero_return(&mut self) {
        if let Some(target) = self.failure_target {
            self.line(format!("br label %{target}"));
            return;
        }
        if self.result == "void" {
            self.line("ret void");
        } else {
            self.line(format!("ret {} zeroinitializer", self.result));
        }
    }
    fn return_if_status(&mut self, status: String) {
        let failed = self.label_id();
        let passed = self.label_id();
        let bad = self.reg(Type::Bool, format!("icmp ne i32 {status}, 0"));
        self.line(format!(
            "br i1 {}, label %{failed}, label %{passed}",
            bad.value
        ));
        self.at(failed);
        self.zero_return();
        self.at(passed);
    }
    fn check_status(&mut self) {
        if self.checked {
            let name = format!("%v{}", self.id());
            self.line(format!(
                "{name} = call i32 @{}status(ptr %ctx)",
                self.checked_namespace
            ));
            self.return_if_status(name);
        }
    }
    fn tick(&mut self) {
        if self.checked {
            let name = format!("%v{}", self.id());
            self.line(format!(
                "{name} = call i32 @{}tick(ptr %ctx, i32 {}, i32 {})",
                self.checked_namespace, self.span.start, self.span.end
            ));
            self.return_if_status(name);
        }
    }
    fn enter(&mut self) {
        if self.checked {
            let name = format!("%v{}", self.id());
            self.line(format!(
                "{name} = call i32 @{}enter(ptr %ctx, i32 {}, i32 {})",
                self.checked_namespace, self.span.start, self.span.end
            ));
            self.return_if_status(name);
        }
    }
    fn leave_and_check(&mut self) {
        if self.checked {
            self.line(format!(
                "call void @{}leave(ptr %ctx)",
                self.checked_namespace
            ));
            self.check_status();
        }
    }
    fn runtime_line(&mut self, text: impl AsRef<str>) {
        if self.checked {
            let rewritten = text
                .as_ref()
                .replace(
                    "@khan_buffer_",
                    &format!("@{}buffer_", self.checked_namespace),
                )
                .replace(
                    "@khan_print_",
                    &format!("@{}print_", self.checked_namespace),
                );
            let insertion = rewritten.find('(').expect("typed callback has arguments");
            let mut rewritten = rewritten;
            rewritten.insert_str(insertion + 1, "ptr %ctx, ");
            self.line(rewritten);
            self.check_status();
        } else {
            self.line(text);
        }
    }
    fn binary(
        &mut self,
        a: Operand,
        b: Operand,
        op: &str,
        span: Span,
    ) -> Result<Operand, Diagnostic> {
        if a.ty != b.ty {
            return Err(failure("operand types differ", span));
        }
        let t = scalar_ty(a.ty);
        let integer = a.ty.is_integer();
        if integer && (op == "/" || op == "%") {
            let zero = self.reg(Type::Bool, format!("icmp eq {t} {}, 0", b.value));
            self.guard(zero, 1);
            let min = if a.ty == Type::I64 {
                i64::MIN.to_string()
            } else {
                i32::MIN.to_string()
            };
            let left = self.reg(Type::Bool, format!("icmp eq {t} {}, {min}", a.value));
            let right = self.reg(Type::Bool, format!("icmp eq {t} {}, -1", b.value));
            let overflow = self.reg(
                Type::Bool,
                format!("and i1 {}, {}", left.value, right.value),
            );
            self.guard(overflow, 2);
        }
        if op == "<<" || op == ">>" {
            let width = if a.ty == Type::I64 { 64 } else { 32 };
            let bad = self.reg(Type::Bool, format!("icmp uge {t} {}, {width}", b.value));
            self.guard(bad, 3);
        }
        let compare = matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=");
        let opcode = if compare {
            let predicate = if integer || a.ty == Type::Bool {
                match op {
                    "==" => "eq",
                    "!=" => "ne",
                    "<" => "slt",
                    "<=" => "sle",
                    ">" => "sgt",
                    _ => "sge",
                }
            } else {
                match op {
                    "==" => "oeq",
                    "!=" => "une",
                    "<" => "olt",
                    "<=" => "ole",
                    ">" => "ogt",
                    _ => "oge",
                }
            };
            format!(
                "{} {predicate}",
                if integer || a.ty == Type::Bool {
                    "icmp"
                } else {
                    "fcmp"
                }
            )
        } else {
            match (op, integer) {
                ("+", true) => "add",
                ("-", true) => "sub",
                ("*", true) => "mul",
                ("/", true) => "sdiv",
                ("%", true) => "srem",
                ("<<", true) => "shl",
                (">>", true) => "ashr",
                ("&", true) => "and",
                ("|", true) => "or",
                ("^", true) => "xor",
                ("and", _) if a.ty == Type::Bool => "and",
                ("or", _) if a.ty == Type::Bool => "or",
                ("+", false) => "fadd",
                ("-", false) => "fsub",
                ("*", false) => "fmul",
                ("/", false) => "fdiv",
                _ => return Err(failure("unsupported numeric lowering", span)),
            }
            .into()
        };
        Ok(self.reg(
            if compare { Type::Bool } else { a.ty },
            format!("{opcode} {t} {}, {}", a.value, b.value),
        ))
    }
    fn cast(&mut self, a: Operand, name: &str, span: Span) -> Result<Operand, Diagnostic> {
        let target = match name {
            "i32.cast" => Type::I32,
            "i64.cast" => Type::I64,
            "f32.cast" => Type::F32,
            "f64.cast" => Type::F64,
            _ => return Err(failure("unknown cast", span)),
        };
        if a.ty == target {
            return Ok(a);
        }
        if a.ty == Type::Bool {
            return Err(failure("boolean numeric conversion", span));
        }
        let source = scalar_ty(a.ty);
        let destination = scalar_ty(target);
        let opcode = if a.ty.is_integer() && target.is_integer() {
            if target == Type::I32 {
                let low = self.reg(Type::Bool, format!("icmp slt i64 {}, -2147483648", a.value));
                let high = self.reg(Type::Bool, format!("icmp sgt i64 {}, 2147483647", a.value));
                let bad = self.reg(Type::Bool, format!("or i1 {}, {}", low.value, high.value));
                self.guard(bad, 4);
                "trunc"
            } else {
                "sext"
            }
        } else if a.ty.is_integer() {
            "sitofp"
        } else if target.is_integer() {
            if self.checked {
                let result = self.reg(
                    target,
                    format!(
                        "call {destination} @{}cast_{}_{target}(ptr %ctx, {source} {})",
                        self.checked_namespace, a.ty, a.value
                    ),
                );
                self.check_status();
                return Ok(result);
            }
            let intrinsic = if a.ty == Type::F32 { "f32" } else { "f64" };
            let rounded = self.reg(
                a.ty,
                format!(
                    "call {source} @llvm.trunc.{intrinsic}({source} {})",
                    a.value
                ),
            );
            let bound = if target == Type::I32 {
                2147483648.0f64
            } else {
                9223372036854775808.0f64
            };
            let low = self.reg(
                Type::Bool,
                format!(
                    "fcmp oge {source} {}, 0x{:016X}",
                    rounded.value,
                    (-bound).to_bits()
                ),
            );
            let high = self.reg(
                Type::Bool,
                format!(
                    "fcmp olt {source} {}, 0x{:016X}",
                    rounded.value,
                    bound.to_bits()
                ),
            );
            let valid = self.reg(Type::Bool, format!("and i1 {}, {}", low.value, high.value));
            let bad = self.reg(Type::Bool, format!("xor i1 {}, true", valid.value));
            self.guard(bad, 4);
            return Ok(self.reg(
                target,
                format!("fptosi {source} {} to {destination}", rounded.value),
            ));
        } else if target == Type::F32 {
            let absolute = if self.checked {
                let bits = self.reg(Type::I64, format!("bitcast double {} to i64", a.value));
                let positive = self.reg(
                    Type::I64,
                    format!("and i64 {}, 9223372036854775807", bits.value),
                );
                self.reg(
                    Type::F64,
                    format!("bitcast i64 {} to double", positive.value),
                )
            } else {
                self.reg(
                    Type::F64,
                    format!("call double @llvm.fabs.f64(double {})", a.value),
                )
            };
            let too_large = self.reg(
                Type::Bool,
                format!(
                    "fcmp ogt double {}, 0x{:016X}",
                    absolute.value,
                    (f32::MAX as f64).to_bits()
                ),
            );
            let finite = self.reg(
                Type::Bool,
                format!("fcmp olt double {}, 0x7FF0000000000000", absolute.value),
            );
            let bad = self.reg(
                Type::Bool,
                format!("and i1 {}, {}", too_large.value, finite.value),
            );
            self.guard(bad, 4);
            "fptrunc"
        } else {
            "fpext"
        };
        Ok(self.reg(
            target,
            format!("{opcode} {source} {} to {destination}", a.value),
        ))
    }
}

#[cfg(test)]
mod checked_generation_tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn one_checked_module_materializes_multiple_private_entry_wrappers() {
        let checked = crate::compile("fn base()->i64{40} fn answer()->i64{base 2 +} fn flag()->bool{false} fn next(x i32)->i32{x 1i32 +}").unwrap();
        let entries = checked
            .program()
            .functions
            .iter()
            .filter(|f| f.name != "base")
            .map(|f| (f.name.clone(), f.span))
            .collect::<Vec<_>>();
        let ir = emit_checked_generation_llvm(&checked, &entries).unwrap();
        assert_eq!(ir.matches("define internal").count(), 4);
        assert_eq!(ir.matches("define i32 @khan_jit_entry_").count(), 3);
        assert_eq!(
            ir.matches(&format!("define internal i64 {}(", symbol("base")))
                .count(),
            1
        );
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/native-checked/generation-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let ll = dir.join("module.ll");
        fs::write(&ll, &ir).unwrap();
        let verified = Command::new("llvm-as")
            .arg(&ll)
            .args(["-o", "/dev/null"])
            .output()
            .unwrap();
        assert!(
            verified.status.success(),
            "{}",
            String::from_utf8_lossy(&verified.stderr)
        );
        let c = format!(
            r#"
#include <stdint.h>
#include <stdio.h>
typedef struct {{int32_t status;unsigned depth;}} Context;
int32_t khan_jit_status(Context*c){{return c->status;}}
int32_t khan_jit_tick(Context*c,int32_t s,int32_t e){{return c->status;}}
int32_t khan_jit_enter(Context*c,int32_t s,int32_t e){{c->depth++;return c->status;}}
void khan_jit_leave(Context*c){{c->depth--;}}
int32_t {answer}(Context*,uint64_t*,uint64_t*);
int32_t {flag}(Context*,uint64_t*,uint64_t*);
int32_t {next}(Context*,uint64_t*,uint64_t*);
int main(void){{Context c={{0,0}};uint64_t in=(uint32_t)-7,out=999; if({answer}(&c,&in,&out)||out!=42||c.depth)return 1;if({flag}(&c,&in,&out)||out!=0||c.depth)return 2;if({next}(&c,&in,&out)||out!=(uint32_t)-6||c.depth)return 3;puts("42 false -6");return 0;}}
"#,
            answer = checked_wrapper_symbol("answer"),
            flag = checked_wrapper_symbol("flag"),
            next = checked_wrapper_symbol("next")
        );
        fs::write(dir.join("driver.c"), c).unwrap();
        let executable = dir.join("run");
        let built = Command::new("clang")
            .args(["-O2", "-Wno-override-module"])
            .arg(ll)
            .arg(dir.join("driver.c"))
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let result = Command::new(executable).output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(result.stdout, b"42 false -6\n");
    }

    #[test]
    fn checked_generation_admission_is_atomic_and_empty_templates_have_no_llvm() {
        let checked =
            crate::compile("fn answer()->i64{42} fn make()->Buffer<i64>{1 buffer.new}").unwrap();
        let answer = checked.program().functions[0].span;
        let make = checked.program().functions[1].span;
        assert!(
            emit_checked_generation_llvm(
                &checked,
                &[("answer".into(), answer), ("make".into(), make)]
            )
            .unwrap_err()
            .message
            .contains("scalar parameters")
        );
        assert!(
            emit_checked_generation_llvm(
                &checked,
                &[("answer".into(), answer), ("answer".into(), answer)]
            )
            .unwrap_err()
            .message
            .contains("duplicate")
        );
        assert!(
            emit_checked_generation_llvm(&checked, &vec![("answer".into(), answer); 129])
                .unwrap_err()
                .message
                .contains("wrapper allowance")
        );
        assert!(
            emit_checked_generation_llvm(&checked, &[])
                .unwrap()
                .is_empty()
        );
        let templates = crate::compile_with_profile(
            "word id generic [T] where [T Copy] [T -- T] effects []{}",
            &crate::Limits::default(),
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        assert!(
            emit_checked_generation_llvm(&templates, &[])
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod checked_batch_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn verify_llvm(ir: &str) {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let mut process = Command::new("llvm-as")
            .args(["-", "-o", "/dev/null"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        process
            .stdin
            .take()
            .unwrap()
            .write_all(ir.as_bytes())
            .unwrap();
        let result = process.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn selection(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).into()).collect()
    }
    fn entries(program: &CheckedProgram, names: &[&str]) -> Vec<(String, Span)> {
        names
            .iter()
            .map(|name| {
                let source = program
                    .program()
                    .functions
                    .iter()
                    .find(|f| f.name == *name)
                    .unwrap();
                ((*name).into(), source.span)
            })
            .collect()
    }

    #[test]
    fn selected_caller_has_exact_stable_declaration_and_only_its_definition() {
        let checked = crate::compile(
            "fn base(x i32)->i32{x 1i32 +} fn answer()->i32{41i32 base} fn unused()->bool{true}",
        )
        .unwrap();
        let batch = emit_checked_batch_llvm(
            &checked,
            &selection(&["answer"]),
            &entries(&checked, &["answer"]),
        )
        .unwrap();
        assert_eq!(batch.ir.matches("define ").count(), 2);
        assert!(
            batch
                .ir
                .contains(&format!("define i32 {}(ptr %ctx)", symbol("answer")))
        );
        assert!(
            batch
                .ir
                .contains(&format!("declare i32 {}(ptr, i32)", symbol("base")))
        );
        assert!(!batch.ir.contains(&symbol("unused")));
        assert_eq!(
            batch
                .external_dependencies
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["base"]
        );
        assert_eq!(
            batch.external_dependencies["base"],
            checked.signatures()["base"]
        );
    }

    #[test]
    fn recursive_components_are_selected_together() {
        let checked = crate::compile("fn a(){b} fn b(){a} fn unrelated(){}").unwrap();
        assert!(
            emit_checked_batch_llvm(&checked, &selection(&["a"]), &entries(&checked, &["a"]))
                .unwrap_err()
                .message
                .contains("recursive component")
        );
        let batch = emit_checked_batch_llvm(
            &checked,
            &selection(&["a", "b"]),
            &entries(&checked, &["a"]),
        )
        .unwrap();
        assert!(batch.external_dependencies.is_empty());
        assert_eq!(batch.ir.matches("define void ").count(), 2);
        verify_llvm(&batch.ir);
    }

    #[test]
    fn selection_and_entry_authority_fail_closed() {
        let checked =
            crate::compile("fn answer()->i64{42} fn make()->Buffer<i64>{1 buffer.new}").unwrap();
        assert!(
            emit_checked_batch_llvm(&checked, &selection(&["absent"]), &[])
                .unwrap_err()
                .message
                .contains("selection")
        );
        assert!(
            emit_checked_batch_llvm(
                &checked,
                &selection(&["make"]),
                &entries(&checked, &["answer"])
            )
            .unwrap_err()
            .message
            .contains("selected")
        );
        assert!(
            emit_checked_batch_llvm(
                &checked,
                &selection(&["make"]),
                &entries(&checked, &["make"])
            )
            .unwrap_err()
            .message
            .contains("scalar")
        );
        let mut package = checked.clone();
        package.jit_leaf_module_origin = true;
        assert!(
            emit_checked_batch_llvm(
                &package,
                &selection(&["answer"]),
                &entries(&package, &["answer"])
            )
            .unwrap_err()
            .message
            .contains("standalone")
        );
    }

    #[test]
    fn full_candidate_admission_precedes_empty_or_wrong_selection() {
        let checked =
            crate::compile("extern c fn foreign(x i64)->i64; fn answer()->i64{42}").unwrap();
        for definitions in [selection(&[]), selection(&["absent"])] {
            assert!(
                emit_checked_batch_llvm(&checked, &definitions, &[])
                    .unwrap_err()
                    .message
                    .contains("foreign")
            );
        }
        let name = "x".repeat(129);
        let checked = crate::compile(&format!("fn answer()->i64{{42}} fn {name}(){{}}")).unwrap();
        assert!(
            emit_checked_batch_llvm(&checked, &selection(&[]), &[])
                .unwrap_err()
                .message
                .contains("allowance")
        );
    }

    #[test]
    fn unused_templates_and_whole_candidate_expansion_are_checked_on_empty_hits() {
        let source = format!(
            "word {} generic[T] where[T Copy][T -- T] effects []{{}} fn answer()->i64 effects []{{42}}",
            "x".repeat(129)
        );
        let checked = crate::compile_with_profile(
            &source,
            &crate::Limits::default(),
            crate::check::LanguageProfile::AnnotatedGenericsExperiment0,
        )
        .unwrap();
        assert!(
            emit_checked_batch_llvm(&checked, &selection(&[]), &[])
                .unwrap_err()
                .message
                .contains("allowance")
        );
        let source = (0..96)
            .map(|index| format!("fn leaf{index}()->i64{{0 {}}}", "1 + ".repeat(10)))
            .collect::<String>();
        let checked = crate::compile(&source).unwrap();
        assert!(
            emit_checked_batch_llvm(&checked, &selection(&[]), &[])
                .unwrap_err()
                .message
                .contains("expansion reservation")
        );
    }

    #[test]
    fn generated_bodies_are_private_compiler_dependencies_and_cannot_be_entries() {
        let checked = crate::compile_with_profile("word double generic[T] where[T Numeric][T -- T] effects []{dup +} fn answer(x i32)->i32 effects []{x generic.call double[i32]}", &crate::Limits::default(), crate::check::LanguageProfile::AnnotatedGenericsExperiment0).unwrap();
        let generated = checked.generics().unwrap().instances()[0].symbol();
        let batch = emit_checked_batch_llvm(&checked, &selection(&[generated]), &[]).unwrap();
        assert!(batch.ir.contains(&format!(
            "define i32 {}(ptr %ctx, i32 %arg0)",
            symbol(generated)
        )));
        assert!(!batch.ir.contains("define i32 @khan_jit_entry"));
        assert!(
            emit_checked_batch_llvm(
                &checked,
                &selection(&[generated]),
                &[(generated.into(), Span::default())]
            )
            .unwrap_err()
            .message
            .contains("standalone")
        );
    }

    #[test]
    fn selected_caller_links_to_a_separate_checked_batch_and_executes() {
        use std::{fs, process::Command};
        let checked = crate::compile(
            "fn pair(x i32)->(i32,bool){x 0i32 < if{x 1i32 + true}else{x 1i32 + false}} fn answer(x i32)->(i32,bool){x pair}",
        )
        .unwrap();
        let caller = emit_checked_batch_llvm(
            &checked,
            &selection(&["answer"]),
            &entries(&checked, &["answer"]),
        )
        .unwrap();
        let retained = emit_checked_batch_llvm(&checked, &selection(&["pair"]), &[]).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/native-checked/incremental-link-{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        for (name, ir) in [("caller", caller.ir), ("retained", retained.ir)] {
            let ll = dir.join(format!("{name}.ll"));
            fs::write(&ll, ir).unwrap();
            let verified = Command::new("llvm-as")
                .arg(&ll)
                .args(["-o", "/dev/null"])
                .output()
                .unwrap();
            assert!(
                verified.status.success(),
                "{}",
                String::from_utf8_lossy(&verified.stderr)
            );
        }
        let driver = format!(
            r#"
#include <stdint.h>
typedef struct {{int32_t status;uint32_t depth;}} Context;
int32_t khan_jit_status(Context*c){{return c->status;}}
int32_t khan_jit_tick(Context*c,int32_t s,int32_t e){{return c->status;}}
int32_t khan_jit_enter(Context*c,int32_t s,int32_t e){{c->depth++;return c->status;}}
void khan_jit_leave(Context*c){{c->depth--;}}
int32_t {entry}(Context*,uint64_t*,uint64_t*);
int main(void){{Context c={{0,0}};uint64_t input=(uint32_t)-7,outputs[2]={{999,999}};return {entry}(&c,&input,outputs)||outputs[0]!=(uint32_t)-6||outputs[1]!=1||c.depth;}}
"#,
            entry = checked_wrapper_symbol("answer")
        );
        fs::write(dir.join("driver.c"), driver).unwrap();
        let built = Command::new("clang")
            .args(["-O2", "-Wno-override-module"])
            .arg(dir.join("caller.ll"))
            .arg(dir.join("retained.ll"))
            .arg(dir.join("driver.c"))
            .arg("-o")
            .arg(dir.join("run"))
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let executed = Command::new(dir.join("run")).output().unwrap();
        assert!(executed.status.success(), "{executed:?}");
    }
}

#[cfg(test)]
mod owning_native_shape_tests {
    use super::*;
    use crate::type_context::{
        Field, NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition,
    };
    #[test]
    fn native_owner_paths_derive_order_and_reject_exponential_leaf_expansion() {
        let mut raw = RawTypeTable::legacy();
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: "Pair".into(),
                arguments: vec![],
            },
            fields: vec![
                Field {
                    name: "left".into(),
                    ty: 5,
                },
                Field {
                    name: "right".into(),
                    ty: 5,
                },
            ],
        });
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: "Outer".into(),
                arguments: vec![],
            },
            fields: vec![
                Field {
                    name: "pair".into(),
                    ty: 6,
                },
                Field {
                    name: "marker".into(),
                    ty: 0,
                },
            ],
        });
        let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
        let types = NativeTypes::new(&context).unwrap();
        assert_eq!(
            types.owner_paths[&Type::Defined(7)],
            vec![vec![0, 0], vec![0, 1]]
        );
        for index in 8..20 {
            raw.types.push(TypeDefinition::Record {
                identity: NominalIdentity {
                    source_digest: [1; 32],
                    declaration: format!("Level{index}"),
                    arguments: vec![],
                },
                fields: vec![
                    Field {
                        name: "a".into(),
                        ty: index - 1,
                    },
                    Field {
                        name: "b".into(),
                        ty: index - 1,
                    },
                ],
            });
        }
        let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
        assert!(NativeTypes::new(&context).is_err());
    }
}

fn octet_kind(context: &crate::type_context::TypeContext, ty: Type) -> Option<u32> {
    match context.definition_of(ty) {
        Ok(crate::type_context::TypeDefinition::OwnedText) => Some(1),
        Ok(crate::type_context::TypeDefinition::OwnedBytes) => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod returned_handoff_tests {
    use super::*;
    use crate::type_context::SharedHandleFamily;

    #[test]
    fn tagged_handoff_sizing_counts_two_cells_per_field_and_rejects_shared_steps() {
        let checked = crate::compile_with_profile(
            "fn loan(in source Buffer<i64>)->in source Buffer<i64> effects []{source}",
            &crate::Limits::default(),
            crate::check::LanguageProfile::ReturnedLoansExperiment0,
        )
        .unwrap();
        let program = crate::kir::lower(&checked).unwrap();
        let mut function = program.program().functions[0].clone();
        assert_eq!(returned_handoff_cells(&function).unwrap(), 2 + 1 + 4);
        function.result_loans[0].as_mut().unwrap().path =
            vec![LoanPathStep::RecordField(0), LoanPathStep::RecordField(1)];
        assert_eq!(
            returned_handoff_cells(&function).unwrap(),
            2 + 1 + 4 + 2 * 2
        );
        for family in [
            SharedHandleFamily::LocalStrong,
            SharedHandleFamily::LocalWeak,
            SharedHandleFamily::AtomicStrong,
            SharedHandleFamily::AtomicWeak,
        ] {
            function.result_loans[0].as_mut().unwrap().path =
                vec![LoanPathStep::SharedPayload { family }];
            assert!(returned_handoff_cells(&function).is_err());
        }
        function.result_loans[0].as_mut().unwrap().path = vec![LoanPathStep::RecordField(0); 257];
        assert!(returned_handoff_cells(&function).is_err());
    }
}
