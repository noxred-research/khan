#![cfg(feature = "source")]
use khan::check::LanguageProfile as P;
use khan_common_vm::*;
#[test]
fn all_experimental_profiles_refuse_existing_and_missing_entries_before_translation() {
    for profile in [
        P::RowEffectsExperiment0,
        P::AnnotatedGenericsExperiment0,
        P::DataTypesExperiment0,
        P::TextBytesExperiment0,
        P::ActiveVariantsExperiment0,
        P::TextVariantsExperiment0,
        P::TextViewsExperiment0,
        P::TextViewsVariantsExperiment0,
    ] {
        for s in [
            "fn main() effects[]{}",
            "fn main()->i32 effects[]{-2147483648i32}",
        ] {
            let checked = khan::compile_with_profile(s, &Default::default(), profile).unwrap();
            let proof = khan::kir::lower(&checked).unwrap();
            for name in ["main", "missing"] {
                assert_eq!(
                    source::from_kir(&proof, name).err().unwrap().class,
                    "unsupported_source"
                );
            }
            assert_eq!(proof.program().profile, profile);
            let cloned = proof.clone();
            assert_eq!(
                source::from_kir(&cloned, "main").err().unwrap().class,
                "unsupported_source"
            );
        }
    }
}
#[test]
fn legacy_integer_edge_source_retains_actual_cpu_execution_and_missing_entry_refusal() {
    let checked = khan::compile("fn main()->i32{-2147483648i32}").unwrap();
    let proof = khan::kir::lower(&checked).unwrap();
    assert_eq!(
        source::from_kir(&proof, "missing").err().unwrap().class,
        "unsupported_source"
    );
    let image = source::from_kir(&proof, "main").unwrap();
    let program = verify(image.bytes(), image.trusted_digest()).unwrap();
    let mut cpu = CpuSession::new(
        program,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            fuel: 16,
            quantum: 16,
            generation: 1,
        },
        GuestMemory::empty(),
        None,
    )
    .unwrap();
    let result = cpu.run().unwrap();
    assert_eq!(result.status, RunStatus::Complete);
    assert_eq!(cpu.outputs().unwrap()[0].bits, 0x80000000);
}
