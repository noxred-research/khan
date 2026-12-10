//! P005-T05: multi-target AOT packaging, compatible selection, rejection and cache behavior
//! against simulated device descriptors. A descriptor is only a parsed `gcnArchName`: nothing
//! here queries, loads onto or runs on an AMD device (this host has none).
#[path = "amd_common/mod.rs"]
mod amd_common;
use amd_common::{corpus, llc, lld};
use khan::amdgpu::{
    self, AmdArchitecture, AmdOptions,
    corpus::CompiledAmdProgram,
    package::{CacheKey, CacheOutcome, DeviceDescriptor, FeatureMode, ImageCache, ProgramPackage},
};

const SAXPY: &str = include_str!("../examples/saxpy.kh");

fn program(name: &str, architecture: AmdArchitecture) -> CompiledAmdProgram {
    let (_, nvptx) = corpus().into_iter().find(|(n, _)| *n == name).unwrap();
    amdgpu::corpus::port(&nvptx, architecture)
        .unwrap()
        .compile(llc(), lld())
        .unwrap()
}
fn package(name: &str, targets: &[AmdArchitecture]) -> ProgramPackage {
    let variants = targets.iter().map(|&t| program(name, t)).collect();
    ProgramPackage::new(variants).unwrap()
}
fn device(name: &str) -> DeviceDescriptor {
    DeviceDescriptor::parse(name).unwrap()
}
fn saxpy(architecture: AmdArchitecture) -> amdgpu::AmdArtifact {
    let kernel = khan::gpu::compile(SAXPY, &Default::default(), &Default::default()).unwrap();
    amdgpu::emit(&kernel, &AmdOptions { architecture }).unwrap()
}

#[test]
fn descriptor_parsing_accepts_reported_names_and_rejects_everything_else() {
    let d = device("gfx90a:sramecc+:xnack-");
    assert_eq!(d.architecture, "gfx90a");
    assert_eq!((d.sramecc, d.xnack), (FeatureMode::On, FeatureMode::Off));
    let d = device("gfx1100");
    assert_eq!(
        (d.sramecc, d.xnack),
        (FeatureMode::Unreported, FeatureMode::Unreported)
    );
    for bad in [
        "",
        "sm_80",
        "gfx",
        "GFX90A",
        "gfx90a:xnack",
        "gfx90a:xnack+:xnack-",
        "gfx90a:foo+",
        "gfx90a:sramecc+:sramecc-",
        "gfx90a ",
        "gfx90a:",
        "gfx 90a",
        "gfx90a:xnack+:sramecc+:x",
        "gfx_90a",
    ] {
        let error = DeviceDescriptor::parse(bad).unwrap_err();
        assert_eq!(error.code, "A010", "{bad:?}");
    }
}

#[test]
fn every_reviewed_target_has_a_distinct_image_and_selection_is_exact() {
    let all = package("scan-5000", &AmdArchitecture::ALL);
    assert_eq!(
        all.targets(),
        [
            "gfx900", "gfx90a", "gfx942", "gfx1030", "gfx1100", "gfx1201"
        ]
    );
    let cases = [
        ("gfx900:xnack-", AmdArchitecture::Gfx900),
        ("gfx900:sramecc-:xnack-", AmdArchitecture::Gfx900),
        ("gfx90a:sramecc+:xnack-", AmdArchitecture::Gfx90a),
        ("gfx90a:sramecc-:xnack+", AmdArchitecture::Gfx90a),
        ("gfx90a", AmdArchitecture::Gfx90a),
        ("gfx942:sramecc+:xnack+", AmdArchitecture::Gfx942),
        ("gfx942:xnack-", AmdArchitecture::Gfx942),
        ("gfx1030", AmdArchitecture::Gfx1030),
        ("gfx1100", AmdArchitecture::Gfx1100),
        ("gfx1100:xnack-", AmdArchitecture::Gfx1100),
        ("gfx1201", AmdArchitecture::Gfx1201),
    ];
    for (name, expected) in cases {
        let chosen = all.select(&device(name)).unwrap();
        assert_eq!(chosen.program().architecture(), expected, "{name}");
        for image in chosen.images() {
            assert_eq!(image.artifact().architecture(), expected, "{name}");
        }
    }
    let digests: std::collections::BTreeSet<_> = all
        .variants()
        .iter()
        .map(|v| v.images()[0].code_object_sha256().to_owned())
        .collect();
    assert_eq!(digests.len(), 6, "each target has its own code object");
}

#[test]
fn incompatible_devices_are_rejected_naming_the_request_and_the_packaged_targets() {
    let all = package("transpose-13x29", &AmdArchitecture::ALL);
    let available = "available images gfx900, gfx90a, gfx942, gfx1030, gfx1100, gfx1201";
    for name in [
        "gfx908", "gfx90c", "gfx1101", "gfx1102", "gfx1200", "gfx803", "gfx940", "gfx950", "gfx10",
        "gfx9000",
    ] {
        let error = all.select(&device(name)).unwrap_err();
        assert_eq!(error.code, "A010", "{name}");
        assert!(
            error.message.contains(&format!("requested device {name};")),
            "{name}: {}",
            error.message
        );
        assert!(
            error.message.contains(available),
            "{name}: {}",
            error.message
        );
        assert!(
            error
                .message
                .contains("run-time compilation and cross-target fallback are forbidden")
        );
    }
    // Same base target, wrong feature setting.
    for (name, reason) in [
        ("gfx900", "need a device reporting xnack-"),
        ("gfx900:xnack+", "need a device reporting xnack-"),
        ("gfx900:sramecc+", "need a device reporting xnack-"),
        (
            "gfx1100:xnack+",
            "gfx1100 has no xnack or sramecc feature to enable",
        ),
        (
            "gfx1201:sramecc+",
            "gfx1201 has no xnack or sramecc feature to enable",
        ),
        (
            "gfx1030:xnack+",
            "gfx1030 has no xnack or sramecc feature to enable",
        ),
    ] {
        let error = all.select(&device(name)).unwrap_err();
        assert!(error.message.contains(reason), "{name}: {}", error.message);
        assert!(error.message.contains(&format!("requested device {name};")));
    }
}

#[test]
fn sparse_packages_reject_every_target_they_do_not_contain() {
    let sparse = package(
        "transpose-13x29",
        &[AmdArchitecture::Gfx90a, AmdArchitecture::Gfx1100],
    );
    assert_eq!(
        sparse
            .select(&device("gfx90a:sramecc+:xnack-"))
            .unwrap()
            .program()
            .architecture(),
        AmdArchitecture::Gfx90a
    );
    assert_eq!(
        sparse
            .select(&device("gfx1100"))
            .unwrap()
            .program()
            .architecture(),
        AmdArchitecture::Gfx1100
    );
    for name in ["gfx942", "gfx1201", "gfx1030", "gfx900:xnack-"] {
        let error = sparse.select(&device(name)).unwrap_err();
        assert!(
            error.message.contains("available images gfx90a, gfx1100"),
            "{name}: {}",
            error.message
        );
    }
}

#[test]
fn package_construction_rejects_empty_duplicate_and_mismatched_variants() {
    assert!(ProgramPackage::new(vec![]).is_err());
    let a = program("transpose-13x29", AmdArchitecture::Gfx942);
    let duplicate = ProgramPackage::new(vec![a.clone(), a.clone()]).unwrap_err();
    assert!(
        duplicate
            .message
            .contains("duplicate AMDGPU package target")
    );
    let other_source = program("reduce-5000", AmdArchitecture::Gfx1100);
    let mismatch = ProgramPackage::new(vec![a.clone(), other_source]).unwrap_err();
    assert!(
        mismatch
            .message
            .contains("differ in checked source, plan or contract"),
        "{}",
        mismatch.message
    );
    // Same family and source but a different plan (another length) is also a mismatch.
    let (_, shorter) = corpus()
        .into_iter()
        .find(|(n, _)| *n == "reduce-1")
        .unwrap();
    let shorter = amdgpu::corpus::port(&shorter, AmdArchitecture::Gfx1100)
        .unwrap()
        .compile(llc(), lld())
        .unwrap();
    let reduce = program("reduce-5000", AmdArchitecture::Gfx942);
    assert!(ProgramPackage::new(vec![reduce, shorter]).is_err());
}

#[test]
fn manifest_records_exact_selection_and_that_runtime_compilation_is_a_separate_unimplemented_artifact()
 {
    let all = package(
        "scan-5000",
        &[AmdArchitecture::Gfx1030, AmdArchitecture::Gfx1201],
    );
    let manifest = all.manifest();
    assert_eq!(manifest["kind"], "khan-native-amdgpu-program-package");
    assert_eq!(manifest["family"], "scan");
    assert_eq!(manifest["selection"], "exact-device-name-no-fallback");
    assert_eq!(manifest["runtimeCompilation"]["enabled"], false);
    assert_eq!(
        manifest["runtimeCompilation"]["deployment"],
        "separate-artifact-not-implemented"
    );
    assert_eq!(
        manifest["runtimeCompilation"]["fallbackFromAot"],
        "forbidden"
    );
    assert_eq!(manifest["qualification"], "not-qualified");
    let images = manifest["images"].as_array().unwrap();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0]["architecture"], "gfx1030");
    assert_eq!(images[1]["architecture"], "gfx1201");
    assert_eq!(images[1]["targetId"], "amdgcn-amd-amdhsa--gfx1201");
    assert_eq!(images[1]["kernels"].as_array().unwrap().len(), 3);
    for image in images {
        for kernel in image["kernels"].as_array().unwrap() {
            assert_eq!(kernel["qualification"], "not-qualified");
        }
    }
}

#[test]
fn cache_hits_only_for_identical_inputs_and_compiles_once() {
    let mut cache = ImageCache::new(8);
    let first = saxpy(AmdArchitecture::Gfx90a);
    let (image, outcome) = cache.get_or_compile(&first, llc(), lld()).unwrap();
    assert_eq!(outcome, CacheOutcome::Miss);
    let digest = image.code_object_sha256().to_owned();
    assert_eq!(cache.compilations(), 1);
    // The identical artifact (re-emitted from the same checked source) hits.
    let again = saxpy(AmdArchitecture::Gfx90a);
    let (image, outcome) = cache.get_or_compile(&again, llc(), lld()).unwrap();
    assert_eq!(outcome, CacheOutcome::Hit);
    assert_eq!(image.code_object_sha256(), digest);
    assert_eq!(cache.compilations(), 1, "a hit never invokes the compiler");
    // Another target, another workgroup size and another source each miss.
    let other_target = saxpy(AmdArchitecture::Gfx942);
    assert_eq!(
        cache.get_or_compile(&other_target, llc(), lld()).unwrap().1,
        CacheOutcome::Miss
    );
    let kernel = khan::gpu::compile(
        SAXPY,
        &Default::default(),
        &khan::gpu::Schedule {
            workgroup_size: 128,
        },
    )
    .unwrap();
    let wide = amdgpu::emit(
        &kernel,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx90a,
        },
    )
    .unwrap();
    assert_eq!(
        cache.get_or_compile(&wide, llc(), lld()).unwrap().1,
        CacheOutcome::Miss
    );
    let changed = SAXPY.replace("saxpy", "saxpy_two");
    let kernel = khan::gpu::compile(&changed, &Default::default(), &Default::default()).unwrap();
    let renamed = amdgpu::emit(
        &kernel,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx90a,
        },
    )
    .unwrap();
    assert_eq!(
        cache.get_or_compile(&renamed, llc(), lld()).unwrap().1,
        CacheOutcome::Miss
    );
    assert_eq!((cache.len(), cache.compilations()), (4, 4));
    assert_eq!(
        cache.get_or_compile(&first, llc(), lld()).unwrap().1,
        CacheOutcome::Hit
    );
    assert_eq!(cache.compilations(), 4);
}

#[test]
fn cache_key_covers_both_tool_digests_and_every_artifact_input() {
    let a = saxpy(AmdArchitecture::Gfx90a);
    let base = CacheKey::new(&a, "llc-digest", "lld-digest");
    assert_eq!(
        base,
        CacheKey::new(&saxpy(AmdArchitecture::Gfx90a), "llc-digest", "lld-digest")
    );
    assert_eq!(base.as_str().len(), 64);
    assert_ne!(
        base,
        CacheKey::new(&a, "other-llc", "lld-digest"),
        "compiler binary change"
    );
    assert_ne!(
        base,
        CacheKey::new(&a, "llc-digest", "other-lld"),
        "linker binary change"
    );
    assert_ne!(
        base,
        CacheKey::new(&saxpy(AmdArchitecture::Gfx942), "llc-digest", "lld-digest"),
        "target"
    );
    assert_ne!(
        base,
        CacheKey::new(&saxpy(AmdArchitecture::Gfx1100), "llc-digest", "lld-digest"),
        "target"
    );
}

#[test]
fn a_full_cache_refuses_new_entries_instead_of_evicting() {
    let mut cache = ImageCache::new(1);
    let a = saxpy(AmdArchitecture::Gfx90a);
    cache.get_or_compile(&a, llc(), lld()).unwrap();
    let error = cache
        .get_or_compile(&saxpy(AmdArchitecture::Gfx942), llc(), lld())
        .unwrap_err();
    assert_eq!(error.code, "A011");
    assert_eq!((cache.len(), cache.compilations()), (1, 1));
    assert_eq!(
        cache.get_or_compile(&a, llc(), lld()).unwrap().1,
        CacheOutcome::Hit,
        "the held entry survives"
    );
}
