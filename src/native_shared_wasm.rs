//! Private checked-source Wasm32 producer. Entry visibility belongs to its caller.
use super::*;
use crate::check::CheckedProgram;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharedWasmTarget {
    Local,
    Atomic,
}
impl SharedWasmTarget {
    pub(crate) fn abi_id(self) -> &'static str {
        match self {
            Self::Local => "khan-shared-wasm32-checked-local-v1",
            Self::Atomic => "khan-shared-wasm32-checked-atomic-v1",
        }
    }
    pub(crate) fn target_name(self) -> &'static str {
        match self {
            Self::Local => "wasm32-local-shared-v1",
            Self::Atomic => "wasm32-atomic-shared-v1",
        }
    }
}

pub(crate) struct SharedWasmPhysicalIdentity {
    pub physical_layout_sha256: String,
    pub target_triple: String,
    pub data_layout: String,
}

pub(crate) fn checked_shared_wasm_identity(
    checked: &CheckedProgram,
    target: SharedWasmTarget,
) -> Result<SharedWasmPhysicalIdentity, Diagnostic> {
    checked::admit_source(checked)?;
    super::super::admit_checked(&checked.typed_ir)?;
    crate::kir::reject_foreign_calls(&checked.typed_ir, None, "checked source Wasm")?;
    let plan = Plan::build_target(&checked.typed_ir, Some(target))?;
    checked::admit_plan(&checked.typed_ir, &plan)?;
    Ok(SharedWasmPhysicalIdentity {
        physical_layout_sha256: physical_fingerprint(&plan)?,
        target_triple: plan.triple,
        data_layout: plan.data_layout,
    })
}

fn physical_fingerprint(plan: &Plan) -> Result<String, Diagnostic> {
    let physical = checked::wasm_physical_identity(plan)?;
    let mut glue_contract = String::new();
    glue::emit(plan, &mut glue_contract, true)?;
    values::emit_ordinary_drop(plan, &mut glue_contract, true)?;
    let mut digest = Sha256::new();
    digest.update((physical.len() as u64).to_le_bytes());
    digest.update(&physical);
    digest.update((glue_contract.len() as u64).to_le_bytes());
    digest.update(glue_contract.as_bytes());
    Ok(crate::digest::hex(digest.finalize().as_ref()))
}

pub(crate) struct SharedWasmEmission {
    pub llvm_ir: String,
    pub physical_layout_sha256: String,
    pub target_triple: String,
    pub data_layout: String,
    pub entry_exports: BTreeMap<String, String>,
}

/// The caller authenticates original standalone/package public entry selection.
/// This seam still requires the original source witness and complete checked IR.
pub(crate) fn emit_checked_shared_wasm(
    checked: &CheckedProgram,
    entries: &BTreeMap<String, String>,
    target: SharedWasmTarget,
) -> Result<SharedWasmEmission, Diagnostic> {
    checked::admit_source(checked)?;
    super::super::admit_checked(&checked.typed_ir)?;
    crate::kir::reject_foreign_calls(&checked.typed_ir, None, "checked source Wasm")?;
    if entries.len() > 128 {
        return Err(error("checked shared Wasm entry allowance exhausted"));
    }
    let mut selected = Vec::with_capacity(entries.len());
    let mut entry_exports = BTreeMap::new();
    for (public, name) in entries {
        if public.is_empty() || public.len() > 128 || name.len() > 128 {
            return Err(error("checked shared Wasm entry name allowance exhausted"));
        }
        let original = checked
            .program()
            .functions
            .iter()
            .find(|f| f.name == *name)
            .ok_or_else(|| {
                error("checked shared Wasm entry is not an original source declaration")
            })?;
        let signature = checked
            .signatures()
            .get(name)
            .ok_or_else(|| error("missing checked shared Wasm source signature"))?;
        let function = checked
            .typed_ir
            .program()
            .functions
            .iter()
            .find(|f| f.name == *name)
            .ok_or_else(|| error("missing checked shared Wasm concrete entry"))?;
        if signature.inputs != function.inputs
            || signature.outputs != function.outputs
            || signature.modes != function.input_modes
            || function.outputs.len() > 1
            || function
                .inputs
                .iter()
                .chain(&function.outputs)
                .any(|ty| !ty.is_scalar())
            || function.result_loans.iter().any(Option::is_some)
        {
            return Err(Diagnostic::new(
                "B008",
                "checked shared Wasm entry requires scalar inputs and zero or one scalar result",
                original.span,
            ));
        }
        let mut export = String::from("khan_wasm_entry_");
        for byte in public.bytes() {
            write!(export, "{byte:02x}").unwrap();
        }
        entry_exports.insert(public.clone(), export);
        selected.push((name.clone(), original.span));
    }
    let plan = Plan::build_target(&checked.typed_ir, Some(target))?;
    checked::admit_plan(&checked.typed_ir, &plan)?;
    let mut llvm_ir = checked::emit_bodies(checked, &plan, &selected)?;
    let source_count = checked
        .source_witness()
        .expect("admitted source witness")
        .raw_sources()
        .count();
    for ((public, name), (_, span)) in entries.iter().zip(&selected) {
        checked::emit_wrapper(
            &mut llvm_ir,
            &checked.typed_ir,
            &plan,
            name,
            *span,
            &entry_exports[public],
            Some(source_count),
        )?;
        if llvm_ir.len() > 64 * 1024 * 1024 {
            return Err(error("checked shared Wasm LLVM output budget exhausted"));
        }
    }
    let physical_layout_sha256 = physical_fingerprint(&plan)?;
    Ok(SharedWasmEmission {
        llvm_ir,
        physical_layout_sha256,
        target_triple: plan.triple,
        data_layout: plan.data_layout,
        entry_exports,
    })
}

pub(super) fn source_ranges(checked: &CheckedProgram) -> Result<Vec<(u32, u32)>, Diagnostic> {
    let witness = checked
        .source_witness()
        .ok_or_else(|| error("checked sharing requires original source ranges"))?;
    let mut ranges = Vec::new();
    let mut previous_end = None;
    for (id, unit) in witness.raw_sources().enumerate() {
        let span = unit.virtual_span();
        if id >= 4096
            || span.start > span.end
            || span.end > u32::MAX as usize
            || previous_end.is_some_and(|end| span.start < end)
            || span.end - span.start != unit.text().len()
        {
            return Err(error(
                "checked shared Wasm original source range allowance exhausted",
            ));
        }
        ranges.push((span.start as u32, span.end as u32));
        previous_end = Some(span.end);
    }
    if ranges.is_empty() {
        return Err(error(
            "checked shared Wasm source witness has no original units",
        ));
    }
    Ok(ranges)
}

pub(super) fn emit_sources(checked: &CheckedProgram, text: &mut String) -> Result<(), Diagnostic> {
    let ranges = source_ranges(checked)?;
    // Retain the required typed import even when all selected source entries are pure.
    text.push_str(concat!(
        "declare i32 @khan_wasm_checked_sources_v1(ptr, ptr, i32)\n",
        "declare i32 @khan_wasm_output_v1(ptr, i32)\n",
        "@llvm.used = appending global [1 x ptr] [ptr @khan_wasm_output_v1], section \"llvm.metadata\"\n",
    ));
    writeln!(
        text,
        "@ks.sources = private constant [{} x {{ i32, i32 }}] [",
        ranges.len()
    )
    .unwrap();
    for (index, (start, end)) in ranges.iter().enumerate() {
        writeln!(
            text,
            "  {{ i32, i32 }} {{ i32 {start}, i32 {end} }}{}",
            if index + 1 == ranges.len() { "" } else { "," }
        )
        .unwrap();
    }
    text.push_str("], align 4\n");
    Ok(())
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    fn source(text: &str) -> CheckedProgram {
        crate::generics::compile_with_profile(
            text,
            &Default::default(),
            &Default::default(),
            crate::check::LanguageProfile::SharedOwnershipExperiment0,
        )
        .unwrap()
    }

    fn entries() -> BTreeMap<String, String> {
        BTreeMap::from([("answer".into(), "answer".into())])
    }

    #[test]
    fn wasm_target_probe_derives_rows_callbacks_and_pointer_frames() {
        let checked = source("fn answer()->i64 effects [] {42}");
        for target in [SharedWasmTarget::Local, SharedWasmTarget::Atomic] {
            let plan = Plan::build_target(&checked.typed_ir, Some(target)).unwrap();
            assert_eq!(plan.pointer_bits, 32);
            assert!(plan.little);
            assert_eq!(plan.abi("abi_pointer_size"), 4);
            assert_eq!(plan.abi("abi_pointer_align"), 4);
            assert_eq!(plan.abi("abi_callback_size"), 4);
            assert_eq!(plan.abi("abi_span_size"), 16);
            assert_eq!(plan.abi("abi_row_size"), 80);
            assert_eq!(plan.abi("abi_offset_row_identity_bytes"), 72);
            assert_eq!(plan.abi("abi_artifact_size"), 120);
            assert_eq!(plan.abi("abi_view_size"), 16);
        }
    }

    #[test]
    fn local_rejects_unused_atomic_descriptors_but_atomic_admits_confined_local() {
        let atomic =
            source("record Unused {owner AtomicShared[i64]} fn answer()->i64 effects [] {42}");
        assert!(emit_checked_shared_wasm(&atomic, &entries(), SharedWasmTarget::Local).is_err());
        emit_checked_shared_wasm(&atomic, &entries(), SharedWasmTarget::Atomic).unwrap();
        let local = source(
            "fn answer()->i64 effects [allocation trap] {7 local.shared.new[i64] let h h local.shared.payload[i64] h local.shared.drop[i64]}",
        );
        emit_checked_shared_wasm(&local, &entries(), SharedWasmTarget::Atomic).unwrap();
    }

    #[test]
    fn selected_non_scalar_multiple_results_and_unknown_entries_fail() {
        for text in [
            "fn answer()->Text effects [allocation trap] {\"private\"}",
            "fn answer()->(i64,i64) effects [] {1 2}",
            "fn other()->i64 effects [] {3}",
        ] {
            assert!(
                emit_checked_shared_wasm(&source(text), &entries(), SharedWasmTarget::Local)
                    .is_err()
            );
        }
        let scalar = crate::compile("fn answer()->i64 {42}").unwrap();
        assert!(emit_checked_shared_wasm(&scalar, &entries(), SharedWasmTarget::Local).is_err());
        let mut forged = source("fn answer()->i64 effects [] {42}");
        forged.source_witness = None;
        assert!(emit_checked_shared_wasm(&forged, &entries(), SharedWasmTarget::Local).is_err());
    }
}
