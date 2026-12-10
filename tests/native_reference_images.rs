#![cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]

use khan::{
    check::LanguageProfile,
    eval::{self, RunLimits},
    modules::{ModuleLimits, ModuleSource},
    reference_image::ReferenceImage,
    reference_native,
};
use std::collections::BTreeMap;

fn checked(source: &str, profile: LanguageProfile) -> khan::CheckedProgram {
    khan::generics::compile_with_profile(source, &Default::default(), &Default::default(), profile)
        .unwrap()
}

#[test]
fn complete_shared_payload_and_count_semantics_survive_image_transport() {
    for family in ["local", "atomic"] {
        let source = format!(
            r#"
            record Bundle {{ text Text, bytes Bytes, marker i64 }}
            fn main() effects [allocation trap nontermination-possible host-io] {{
                "héλ" b"\x00\x7f\xff" 29 record.new Bundle
                {family}.shared.new[Bundle] let bundle
                bundle {family}.shared.downgrade[Bundle] let weak
                bundle {family}.shared.payload[Bundle] let view
                view field.get Bundle marker println
                view field.with Bundle text in {{ text.scalars }} println
                view field.with Bundle bytes in {{ 2 bytes.get }} println
                view drop
                bundle {family}.shared.try_unwrap.match[Bundle]
                    {{ let extracted extracted field.with Bundle text in {{ text.len }} println extracted drop }}
                    {{ {family}.shared.drop[Bundle] -1000 println }}
                weak {family}.weak.upgrade.match[Bundle]
                    {{ {family}.shared.drop[Bundle] -2000 println }}
                    {{ 5 println }}
                weak {family}.weak.drop[Bundle]
            }}
            "#
        );
        let limits = RunLimits::default();
        let program = checked(&source, LanguageProfile::SharedOwnershipExperiment0);
        let direct = eval::execute(&program, "main", vec![], &limits).unwrap();
        assert_eq!(direct.output, "29\n3\n255\n5\n5\n");
        let image = ReferenceImage::from_checked(program, "main", &limits).unwrap();
        let mut actual = Vec::new();
        let report = reference_native::execute(image, &limits, &mut actual).unwrap();
        assert!(report.failure.is_none(), "{family}: {:?}", report.failure);
        assert_eq!(actual, direct.output.as_bytes(), "{family}");
        assert_eq!(report.acknowledged.as_slice(), actual, "{family}");
    }
}

#[test]
fn returned_loan_source_executes_fresh_in_each_concurrent_image_root() {
    let source = include_str!("../examples/returned-loans.kh");
    let limits = RunLimits::default();
    let image = ReferenceImage::from_checked(
        checked(source, LanguageProfile::ReturnedLoansExperiment0),
        "main",
        &limits,
    )
    .unwrap();
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let image = image.clone();
            let limits = limits.clone();
            std::thread::spawn(move || {
                let mut sink = Vec::new();
                let report = reference_native::execute(image, &limits, &mut sink).unwrap();
                assert!(report.failure.is_none(), "{:?}", report.failure);
                assert_eq!(report.acknowledged.as_slice(), b"7\n9\n");
                sink
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), b"7\n9\n");
    }
    let mut last = Vec::new();
    let report = reference_native::execute(image, &limits, &mut last).unwrap();
    assert!(report.failure.is_none());
    assert_eq!(last, b"7\n9\n");
}

#[test]
fn imported_source_failure_preserves_actual_unit_digest_span_and_ack_prefix() {
    let dependency = "module dep; pub fn crash() effects [trap host-io] {23 println 1 0 / drop}";
    let sources = [
        ModuleSource {
            id: "root".into(),
            name: "main".into(),
            text: "module main; use dep as d; fn main() effects [trap host-io] {d.crash}".into(),
            imports: BTreeMap::from([("dep".into(), "dependency".into())]),
        },
        ModuleSource {
            id: "dependency".into(),
            name: "dep".into(),
            text: dependency.into(),
            imports: BTreeMap::new(),
        },
        ModuleSource {
            id: "unused".into(),
            name: "unused".into(),
            text: "module unused; pub fn harmless()->i64 effects [] {99}".into(),
            imports: BTreeMap::new(),
        },
    ];
    let package = khan::modules::compile_package(
        "root",
        &sources,
        &ModuleLimits {
            language_profile: LanguageProfile::SharedOwnershipExperiment0,
            ..ModuleLimits::default()
        },
    )
    .unwrap();
    let limits = RunLimits::default();
    let mut direct = Vec::new();
    let diagnostic = eval::execute_with_writer(
        package.program(),
        package.entry(),
        vec![],
        &limits,
        &mut direct,
    )
    .unwrap_err();
    assert_eq!(direct, b"23\n");
    let image =
        ReferenceImage::from_checked(package.program().clone(), package.entry(), &limits).unwrap();
    let mut actual = Vec::new();
    let report = reference_native::execute(image, &limits, &mut actual).unwrap();
    let failure = report.failure.expect("executed source division must fail");
    assert_eq!(actual, b"23\n");
    assert_eq!(report.acknowledged.as_slice(), actual);
    assert_eq!(failure.diagnostic(), &diagnostic);
    assert_eq!(failure.site().unit.as_ref(), "dependency");
    assert_eq!(
        failure.site().digest,
        khan::digest::sha256_bytes(dependency.as_bytes())
    );
    assert_eq!(failure.site().span, diagnostic.span);
}
