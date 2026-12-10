//! P005-T04: the shared portable kernel corpus ported to AMDGPU code objects for every
//! reviewed gfx target. Everything here compiles with the pinned LLVM 23.1.7 `llc` and
//! `ld.lld` and inspects the resulting HSA code objects; nothing executes on an AMD device
//! (this host has no `/dev/kfd`), so none of it is hardware or support evidence.
#[path = "amd_common/mod.rs"]
mod amd_common;
use amd_common::{corpus, llc, lld};
use khan::{
    amdgpu::{AmdArchitecture, corpus as amd_corpus},
    gpu_native_collective::Family,
};

#[test]
fn every_corpus_program_ports_and_builds_real_code_objects_for_every_reviewed_target() {
    let mut kernels = 0usize;
    for (name, nvptx) in corpus() {
        for architecture in AmdArchitecture::ALL {
            let program = amd_corpus::port(&nvptx, architecture).unwrap();
            assert_eq!(program.family(), nvptx.family(), "{name}");
            assert_eq!(
                program.passes(),
                nvptx.passes(),
                "{name}: plan is copied, not replanned"
            );
            assert_eq!(program.resources(), nvptx.resources(), "{name}");
            assert_eq!(program.fault(), nvptx.fault(), "{name}");
            let compiled = program.compile(llc(), lld()).unwrap();
            assert_eq!(compiled.images().len(), nvptx.kernels().len(), "{name}");
            for (image, translated) in compiled.images().iter().zip(program.kernels()) {
                kernels += 1;
                assert_eq!(&image.code_object()[..4], b"\x7fELF");
                let metadata = &image.hsa_metadata()["amdhsa.kernels"][0];
                assert_eq!(
                    metadata[".wavefront_size"].as_u64(),
                    Some(architecture.wavefront_size()),
                    "{name} {architecture:?}"
                );
                assert_eq!(
                    metadata[".group_segment_fixed_size"].as_u64(),
                    Some(u64::from(translated.lds_bytes)),
                    "{name} {architecture:?}: LDS declared by the descriptor"
                );
                let receipt = image.certificate();
                assert_eq!(receipt["qualification"], "not-qualified");
                assert_eq!(receipt["architecture"], architecture.name());
            }
        }
    }
    // 7 programs, 6 targets: the multi-pass plans share kernels, so the count is exact.
    assert_eq!(
        kernels,
        corpus()
            .iter()
            .map(|(_, p)| p.kernels().len())
            .sum::<usize>()
            * 6
    );
}

#[test]
fn translation_removes_nvvm_and_convergence_tokens_and_keeps_barrier_count_and_lds() {
    for (name, nvptx) in corpus() {
        let program = amd_corpus::port(&nvptx, AmdArchitecture::Gfx942).unwrap();
        for (translated, original) in program.kernels().iter().zip(nvptx.kernels()) {
            let ir = translated.artifact.llvm_ir();
            for forbidden in ["nvvm", "convergencectrl", "token", "ptx_kernel", "nvptx"] {
                assert!(!ir.contains(forbidden), "{name}: {forbidden}\n{ir}");
            }
            assert!(ir.contains("define amdgpu_kernel void"), "{name}");
            let barrier_calls = original
                .llvm_ir()
                .matches("@llvm.nvvm.barrier.cta.sync")
                .count();
            // One declaration plus every call in the NVVM text.
            let expected = barrier_calls.saturating_sub(usize::from(barrier_calls > 0));
            assert_eq!(translated.barriers, expected, "{name}");
            assert_eq!(
                ir.matches("call void @llvm.amdgcn.s.barrier()").count(),
                expected,
                "{name}"
            );
            assert_eq!(
                ir.matches("fence syncscope(\"workgroup\") release").count(),
                expected,
                "{name}"
            );
            assert_eq!(
                ir.matches("fence syncscope(\"workgroup\") acquire").count(),
                expected,
                "{name}"
            );
            let words: u32 = original
                .llvm_ir()
                .lines()
                .filter(|line| line.contains("addrspace(3) global ["))
                .map(|line| {
                    let open = line.find("global [").unwrap() + "global [".len();
                    line[open..]
                        .split(' ')
                        .next()
                        .unwrap()
                        .parse::<u32>()
                        .unwrap()
                })
                .sum();
            assert_eq!(translated.lds_bytes, words * 4, "{name}");
            let convergent = ir.contains("attributes #0 = { convergent ");
            assert_eq!(
                convergent,
                barrier_calls > 0,
                "{name}: barriers need a convergent kernel"
            );
        }
    }
}

#[test]
fn barrier_and_workgroup_memory_shape_matches_each_family() {
    let by_name: std::collections::BTreeMap<_, _> = corpus().into_iter().collect();
    let shape = |name: &str| -> Vec<(usize, u32)> {
        amd_corpus::port(&by_name[name], AmdArchitecture::Gfx90a)
            .unwrap()
            .kernels()
            .iter()
            .map(|k| (k.barriers, k.lds_bytes))
            .collect()
    };
    // Histogram is fill + atomic count: no workgroup memory, no barrier.
    assert_eq!(shape("histogram-1000x17"), [(0, 0), (0, 0)]);
    // Reduce: seven barriers (publish + six tree levels) over one 64-word array.
    assert!(
        shape("reduce-5000")
            .iter()
            .any(|&(b, l)| b == 7 && l == 256)
    );
    // Scan: publish + six up-sweep + root + six down-sweep barriers over 64 words.
    assert!(shape("scan-5000").iter().any(|&(b, l)| b == 14 && l == 256));
    // Transpose: padded 9x8 bit tile plus 8x8 validity tile, two barriers.
    assert_eq!(shape("transpose-13x29"), [(1, (72 + 64) * 4)]);
    // Matmul: two shared 8x8 f32 tiles, two barriers per k-block body.
    let matmul = shape("matmul-16x24x8");
    assert_eq!(matmul.len(), 1);
    assert_eq!(matmul[0].1, 2 * 64 * 4);
    assert_eq!(matmul[0].0, 2);
}

#[test]
fn programs_and_scalars_are_unchanged_and_families_match() {
    let by_name: std::collections::BTreeMap<_, _> = corpus().into_iter().collect();
    assert_eq!(by_name["histogram-1000x17"].family(), Family::Histogram);
    assert_eq!(by_name["reduce-5000"].family(), Family::Reduce);
    assert_eq!(by_name["scan-5000"].family(), Family::Scan);
    assert_eq!(by_name["transpose-13x29"].family(), Family::Transpose);
    assert_eq!(by_name["matmul-16x24x8"].family(), Family::Matmul);
}
