//! P005-T03/T04: ISA inspection of every AMDGPU corpus code object. The facts asserted here
//! are static properties of the instructions the pinned LLVM 23.1.7 backend produced; no AMD
//! device is present, so nothing here is hardware, performance or support evidence.
#[path = "amd_common/mod.rs"]
mod amd_common;
use amd_common::{Image, images};
use khan::amdgpu::{AmdArchitecture, isa};
use std::path::Path;

fn reports() -> Vec<(&'static Image, isa::IsaReport)> {
    images()
        .iter()
        .map(|image| {
            let report = isa::inspect(&image.compiled, Path::new("llvm-objdump")).unwrap();
            (image, report)
        })
        .collect()
}
fn mnemonic_count(report: &isa::IsaReport, prefix: &str) -> usize {
    report
        .mnemonics
        .iter()
        .filter(|(m, _)| m.starts_with(prefix))
        .map(|(_, n)| n)
        .sum()
}

#[test]
fn resources_match_the_sealed_contract_and_nothing_spills() {
    for (image, report) in reports() {
        let label = format!(
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
        assert_eq!(
            report.resources.lds_bytes,
            u64::from(image.lds_bytes),
            "{label}"
        );
        assert_eq!(
            report.resources.wavefront_size,
            image.architecture.wavefront_size(),
            "{label}"
        );
        assert_eq!(report.resources.max_flat_workgroup_size, 64, "{label}");
        assert_eq!(report.resources.private_bytes, 0, "{label}: no scratch");
        assert_eq!(report.resources.vgpr_spills, 0, "{label}");
        assert_eq!(report.resources.sgpr_spills, 0, "{label}");
        assert_eq!(
            report.resources.kernarg_bytes,
            image.compiled.artifact().parameter_bytes() as u64,
            "{label}"
        );
        assert!(
            report.resources.vgprs > 0 && report.resources.sgprs > 0,
            "{label}"
        );
        assert!(report.instruction_count > 8, "{label}");
    }
}

#[test]
fn wave64_targets_elide_barriers_for_one_wave_workgroups_and_wave32_targets_keep_each_one() {
    for (image, report) in reports() {
        let label = format!(
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
        match image.architecture {
            // 64 work-items are exactly one wave64: the backend removes the barrier and
            // relies on in-order LDS execution within the wave.
            AmdArchitecture::Gfx900 | AmdArchitecture::Gfx90a | AmdArchitecture::Gfx942 => {
                assert!(report.barrier_instructions.is_empty(), "{label}");
                assert_eq!(report.barrier_waits, 0, "{label}");
            }
            // Two wave32s per workgroup: every IR barrier survives as one `s_barrier`.
            AmdArchitecture::Gfx1030 | AmdArchitecture::Gfx1100 => {
                assert_eq!(
                    report.barrier_instructions.len(),
                    image.ir_barriers,
                    "{label}"
                );
                assert_eq!(report.barrier_waits, 0, "{label}");
            }
            // GFX12 splits each barrier into `s_barrier_signal -1` and `s_barrier_wait`.
            AmdArchitecture::Gfx1201 => {
                assert_eq!(
                    report.barrier_instructions.len(),
                    image.ir_barriers,
                    "{label}"
                );
                assert_eq!(report.barrier_waits, image.ir_barriers, "{label}");
            }
        }
        // Every barrier that follows an LDS write is preceded by an LDS completion wait.
        assert!(
            report
                .lds_drained_before_barrier
                .iter()
                .all(|&drained| drained),
            "{label}"
        );
    }
}

#[test]
fn workgroup_memory_is_used_exactly_by_the_barrier_families() {
    for (image, report) in reports() {
        let label = format!(
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
        if image.lds_bytes == 0 {
            assert_eq!((report.lds_reads, report.lds_writes), (0, 0), "{label}");
        } else {
            assert!(report.lds_writes > 0 && report.lds_reads > 0, "{label}");
        }
    }
}

#[test]
fn no_corpus_kernel_uses_matrix_units_or_fused_float_arithmetic() {
    for (image, report) in reports() {
        let label = format!(
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
        // The portable corpus is plain separate fmul/fadd: no MFMA, WMMA or fused op.
        assert_eq!(report.matrix_instructions, 0, "{label}");
        assert_eq!(report.float_fused_ops, 0, "{label}");
    }
}

#[test]
fn atomic_histogram_kernels_emit_a_real_global_atomic_add_on_every_target() {
    for (image, report) in reports() {
        let label = format!(
            "{} k{} {}",
            image.program,
            image.kernel,
            image.architecture.name()
        );
        let adds = mnemonic_count(&report, "global_atomic_add");
        let expects_add = matches!(
            (image.program, image.kernel),
            ("histogram-1000x17", 1)
                | ("atomic-histogram-u32", 0)
                | ("atomic-scatter-add-i32", 0)
                | ("atomic-scatter-add-u32", 0)
        );
        assert_eq!(
            adds,
            usize::from(expects_add),
            "{label}: {:?}",
            report.mnemonics
        );
        // The private fault word is a minimum: every corpus kernel has an atomic read-modify-write
        // on it, which the backend lowers to a native unsigned min or a compare-and-swap loop.
        let fault_rmw = mnemonic_count(&report, "global_atomic_umin")
            + mnemonic_count(&report, "global_atomic_cmpswap");
        assert!(fault_rmw > 0, "{label}: {:?}", report.mnemonics);
    }
}

/// Machine-readable inspection evidence for every corpus kernel on every reviewed target.
fn evidence() -> serde_json::Value {
    let tools = images()[0].compiled.certificate()["tools"].clone();
    let tools: Vec<_> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| serde_json::json!({"role": t["role"], "version": t["version"].as_str().unwrap().lines().find(|l| l.contains("23.1.7")).unwrap_or("").trim(), "sha256": t["sha256"]}))
        .collect();
    let entries: Vec<_> = reports()
        .into_iter()
        .map(|(image, report)| {
            serde_json::json!({
                "program": image.program,
                "kernel": image.kernel,
                "architecture": image.architecture.name(),
                "irBarriers": image.ir_barriers,
                "codeObjectSha256": image.compiled.code_object_sha256(),
                "isa": report.to_json(),
            })
        })
        .collect();
    serde_json::json!({
        "schemaVersion": 1,
        "kind": "khan-amdgpu-isa-evidence",
        "date": "2026-12-10",
        "hardware": "none: this host has no /dev/kfd and the HIP runtime reports zero devices; nothing here executed on an AMD device",
        "claim": "static properties of code objects the pinned LLVM backend produced; not support, correctness-on-hardware or performance evidence",
        "tools": tools,
        "entries": entries,
    })
}
const EVIDENCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/evidence/amd-ports/isa-2026-12-10.json"
);

/// Regenerate the committed evidence: `cargo test --test amdgpu_isa -- --ignored write_isa_evidence`.
#[test]
#[ignore = "writes khan/evidence/amd-ports/isa-2026-12-10.json"]
fn write_isa_evidence() {
    std::fs::create_dir_all(Path::new(EVIDENCE).parent().unwrap()).unwrap();
    let text = serde_json::to_string_pretty(&evidence()).unwrap() + "\n";
    std::fs::write(EVIDENCE, text).unwrap();
}

#[test]
fn committed_isa_evidence_matches_the_instructions_the_pinned_backend_produces_now() {
    let committed: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(EVIDENCE)
            .expect("run the ignored write_isa_evidence test to create the evidence"),
    )
    .unwrap();
    let current = evidence();
    assert_eq!(committed["kind"], current["kind"]);
    assert_eq!(committed["hardware"], current["hardware"]);
    let (old, new) = (
        committed["entries"].as_array().unwrap(),
        current["entries"].as_array().unwrap(),
    );
    assert_eq!(old.len(), new.len());
    for (old, new) in old.iter().zip(new) {
        // Compare the structural facts; digests depend on the exact tool binaries.
        let strip = |v: &serde_json::Value| {
            let mut v = v.clone();
            v.as_object_mut().unwrap().remove("codeObjectSha256");
            v["isa"]
                .as_object_mut()
                .unwrap()
                .remove("disassemblySha256");
            v
        };
        assert_eq!(
            strip(old),
            strip(new),
            "{} {}",
            new["program"],
            new["architecture"]
        );
    }
}
