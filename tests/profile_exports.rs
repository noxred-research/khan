use khan::{check::LanguageProfile, compile_with_profile, source::Limits};

fn row(source: &str) -> khan::CheckedProgram {
    compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap()
}

#[test]
fn row_profile_exports_require_declared_stack_and_effect_interfaces() {
    let checked = row(
        "word hidden infer {1 +} word unannotated [i64 -- i64]{1 +} fn answer()->i64 effects []{41 hidden}",
    );
    let ir = khan::kir::lower(&checked).unwrap();
    assert!(!ir.export_eligible("hidden"));
    assert!(!ir.export_eligible("unannotated"));
    assert!(ir.export_eligible("answer"));
    for name in ["hidden", "unannotated"] {
        let exports = [khan::c_abi::Export {
            function: name.into(),
            symbol: "external_value".into(),
        }];
        assert_eq!(
            khan::c_abi::generate(&checked, &exports).unwrap_err().code,
            "F006"
        );
        assert_eq!(
            khan::c_abi::generate_verified(&ir, &exports)
                .unwrap_err()
                .code,
            "F006"
        );
    }
    let exports = [khan::c_abi::Export {
        function: "answer".into(),
        symbol: "external_answer".into(),
    }];
    assert!(khan::c_abi::generate_verified(&ir, &exports).is_ok());
    let reverified = khan::kir::verify(ir.into_program(), &Default::default()).unwrap();
    assert!(!reverified.export_eligible("hidden"));
    assert!(reverified.export_eligible("answer"));
}

#[test]
fn kir_rechecks_declared_effects_and_requires_complete_profile_metadata() {
    let checked = row("fn noisy() effects [host-io trap]{1 println}");
    let ir = khan::kir::lower(&checked).unwrap();
    let mut malformed = ir.clone().into_program();
    malformed.source_interfaces.clear();
    assert_eq!(
        khan::kir::verify(malformed, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
    let mut understated = ir.into_program();
    understated
        .source_interfaces
        .get_mut("noisy")
        .unwrap()
        .declared_effects = Some(khan::effects::EffectSet::empty());
    assert_eq!(
        khan::kir::verify(understated, &Default::default())
            .unwrap_err()
            .code,
        "EF002"
    );
}

#[test]
fn experimental_interface_metadata_is_charged_before_copying_declared_maps() {
    let checked = row("fn pure() effects []{}");
    let limits = khan::kir::VerificationLimits {
        max_metadata_bytes: 8,
        ..Default::default()
    };
    let error =
        khan::kir::verify(khan::kir::lower(&checked).unwrap().into_program(), &limits).unwrap_err();
    assert_eq!(error.code, "K900");
}

#[test]
fn module_profile_requires_declared_public_interfaces_and_keeps_private_exports_closed() {
    use khan::modules::{ModuleLimits, ModuleSource, compile_package};
    let limits = ModuleLimits {
        language_profile: LanguageProfile::RowEffectsExperiment0,
        ..Default::default()
    };
    let make = |text: &str| ModuleSource {
        id: "root".into(),
        name: "app".into(),
        text: text.into(),
        imports: Default::default(),
    };
    let source = make(
        "module app; word hidden infer{1 +} fn private()->i64 effects []{9} pub fn answer()->i64 effects []{41 hidden} fn main() effects []{answer drop}",
    );
    assert!(compile_package("root", std::slice::from_ref(&source), &Default::default()).is_err());
    let package = compile_package("root", &[source], &limits).unwrap();
    let ir = khan::kir::lower(package.program()).unwrap();
    let private = package
        .symbols()
        .iter()
        .find(|s| s.name == "private")
        .unwrap();
    let answer = package
        .symbols()
        .iter()
        .find(|s| s.name == "answer")
        .unwrap();
    assert!(!ir.export_eligible(&private.internal_name));
    assert!(ir.export_eligible(&answer.internal_name));
    for text in [
        "module app; pub word hidden infer{1 +} fn main() effects []{}",
        "module app; pub fn answer()->i64{42} fn main() effects []{}",
    ] {
        let error = compile_package("root", &[make(text)], &limits).unwrap_err();
        assert_eq!(error.source_id.as_deref(), Some("root"));
        assert_eq!(error.diagnostic.code, "I903");
    }
}

#[test]
fn constant_evaluation_respects_declared_interface_effects_even_if_body_is_pure() {
    let checked = row(
        "word conservative [-- i64] effects [host-io]{42} fn answer()->i64 effects [host-io]{conservative}",
    );
    let error =
        khan::const_eval::evaluate(&checked, "answer", vec![], &Default::default()).unwrap_err();
    assert_eq!(error.code, "CE003");
    let pure = row("word plus_one infer{1 +} fn answer()->i64 effects []{41 plus_one}");
    let result = khan::const_eval::evaluate(&pure, "answer", vec![], &Default::default()).unwrap();
    assert!(matches!(
        result.values.as_slice(),
        [khan::eval::Value::I64(42)]
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn package_lock_cannot_acquire_an_unbound_language_profile() {
    use khan::package::{BuildIdentity, PackageLimits, TargetProfile, resolve};
    struct Workspace(std::path::PathBuf);
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let owned_workspace = Workspace(
        (0..64)
            .find_map(|attempt| {
                let path = std::env::temp_dir().join(format!(
                    "khan-profile-package-{}-{nonce}-{attempt}",
                    std::process::id()
                ));
                match std::fs::create_dir(&path) {
                    Ok(()) => Some(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                    Err(error) => panic!("temporary package workspace: {error}"),
                }
            })
            .expect("temporary package workspace collision budget exhausted"),
    );
    let workspace = &owned_workspace.0;
    let package = workspace.join("app");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(package.join("Khan.toml"), "schema_version = 1\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main.kh\"\npublish = false\n").unwrap();
    std::fs::write(package.join("main.kh"), "fn main(){}").unwrap();
    let snapshot = resolve(
        workspace,
        &package,
        &BuildIdentity::new(&"a".repeat(64), TargetProfile::Reference).unwrap(),
        &PackageLimits::default(),
    )
    .unwrap();
    assert!(snapshot.compile(&Default::default()).is_ok());
    let limits = khan::modules::ModuleLimits {
        language_profile: LanguageProfile::RowEffectsExperiment0,
        ..Default::default()
    };
    assert_eq!(
        snapshot.compile(&limits).unwrap_err().diagnostic.code,
        "P104"
    );
}
