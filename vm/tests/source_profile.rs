#![cfg(feature = "source")]
use khan::check::LanguageProfile as P;
use khan_common_vm::*;

#[test]
fn actual_reference_profile_empty_unused_and_scalar_sources_are_refused() {
    for (profile, text) in [
        (P::TextViewsVariantsExperiment0, "fn main() effects[]{}"),
        (
            P::TextViewsVariantsExperiment0,
            "enum U{T Text,B Bytes} fn main() effects[]{}",
        ),
        (P::TextViewsExperiment0, "fn main() effects[]{}"),
        (P::TextViewsExperiment0, "fn main()->i32 effects[]{17i32}"),
        (P::TextVariantsExperiment0, "fn main() effects[]{}"),
        (P::TextBytesExperiment0, "fn main() effects[]{}"),
    ] {
        let checked = khan::compile_with_profile(text, &Default::default(), profile).unwrap();
        let ir = khan::kir::lower(&checked).unwrap();
        assert_eq!(ir.program().profile, profile);
        assert_eq!(
            source::from_kir(&ir, "main").err().unwrap().class,
            "unsupported_source",
            "{profile:?}: {text}"
        );
        assert_eq!(
            ir.program().profile,
            profile,
            "profile must never be retagged"
        );
    }
}

#[test]
fn unqualified_profiles_and_actual_owners_views_cannot_acquire_scalar_admission() {
    for profile in [
        P::RowEffectsExperiment0,
        P::AnnotatedGenericsExperiment0,
        P::DataTypesExperiment0,
        P::ActiveVariantsExperiment0,
    ] {
        let checked =
            khan::compile_with_profile("fn main() effects[]{}", &Default::default(), profile)
                .unwrap();
        let ir = khan::kir::lower(&checked).unwrap();
        assert_eq!(
            source::from_kir(&ir, "main").err().unwrap().class,
            "unsupported_source"
        );
    }
    for text in [
        "fn main()->Text effects[allocation trap]{\"\"}",
        "fn main()->i64 effects[allocation trap]{\"\" 0 0 text.slice.with {text.len}}",
        "enum U{T Text,B Bytes} fn main()->U effects[allocation trap]{\"\" enum.new U T}",
    ] {
        let checked =
            khan::compile_with_profile(text, &Default::default(), P::TextViewsVariantsExperiment0)
                .unwrap();
        let ir = khan::kir::lower(&checked).unwrap();
        assert_eq!(
            source::from_kir(&ir, "main").err().unwrap().class,
            "unsupported_source"
        );
    }
}

#[test]
fn approved_legacy_empty_and_scalar_sources_keep_their_profile_and_execute() {
    for (text, expected) in [
        ("fn main() {}", None),
        ("fn main()->i32 {17i32}", Some(17)),
        ("fn main()->i32 {false if {2i32}else {3i32}}", Some(3)),
    ] {
        let checked = khan::compile(text).unwrap();
        let ir = khan::kir::lower(&checked).unwrap();
        assert_eq!(ir.program().profile, P::Legacy);
        let image = source::from_kir(&ir, "main").unwrap();
        assert_eq!(ir.program().profile, P::Legacy);
        let mut session = CpuSession::new(
            verify(image.bytes(), image.trusted_digest()).unwrap(),
            LaunchDescriptor {
                lanes: 1,
                workgroup_size: 1,
                workgroups: [1, 1, 1],
                fuel: 32,
                quantum: 32,
                generation: 1,
            },
            GuestMemory::empty(),
            None,
        )
        .unwrap();
        assert_eq!(session.run().unwrap().status, RunStatus::Complete);
        assert_eq!(session.outputs().unwrap().first().map(|v| v.bits), expected);
    }
}
