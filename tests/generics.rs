use khan::{check::LanguageProfile, compile_with_profile, source::Limits};

#[test]
fn explicit_copy_template_specializes_distinct_types_through_reference_execution() {
    let source = "word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup} fn main() effects [host-io trap]{17i32 generic.call duplicate [i32] println println true generic.call duplicate [bool] println println 1.5f32 generic.call duplicate [f32] println println}";
    let checked = compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let result = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    assert_eq!(result.output, "17\n17\ntrue\ntrue\n1.5\n1.5\n");
    assert!(
        checked
            .program()
            .functions
            .iter()
            .all(|f| f.name != "duplicate")
    );
    let ir = khan::kir::lower(&checked).unwrap();
    assert!(
        ir.program()
            .functions
            .iter()
            .all(|f| f.inputs.iter().all(|t| matches!(
                t.data(),
                Some(khan::ast::Type::I32 | khan::ast::Type::Bool | khan::ast::Type::F32)
            )))
    );
}

#[test]
fn a_template_is_checked_rigidly_even_when_unused_or_called_only_at_i64() {
    for source in [
        "word bad generic [T U] where [T Numeric U Numeric] [T U -- T] effects []{+}",
        "word bad generic [T] where [T Integer] [T -- T] effects []{1 +}",
        "word bad generic [T] where [T Copy] [T -- T] effects []{neg}",
        "word bad generic [T] where [T Integer] [T -- T] effects []{1 +} fn main() effects []{42 generic.call bad [i64] drop}",
    ] {
        assert!(
            compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::AnnotatedGenericsExperiment0
            )
            .is_err(),
            "{source}"
        );
    }
}

#[test]
fn generated_symbols_cannot_be_guessed_or_captured_by_source_bindings() {
    let guessed = "word id generic [T] where [T Copy] [T -- T] effects []{} fn main()->(i64,i64) effects []{1 generic.call id [i64] 2 __kg_instance_0_0_0}";
    assert!(
        compile_with_profile(
            guessed,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0
        )
        .is_err()
    );
    let shadow = "word id generic [T] where [T Copy] [T -- T] effects []{} fn main(__kg_instance_0_0_0 i64)->i64 effects []{1 generic.call id [i64]}";
    let checked = compile_with_profile(
        shadow,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let result = khan::eval::execute(
        &checked,
        "main",
        vec![khan::eval::Value::I64(99)],
        &Default::default(),
    )
    .unwrap();
    assert_eq!(result.values, vec![khan::eval::Value::I64(1)]);
}

#[test]
fn repeated_specialization_reuses_one_instance_without_quadratic_site_lookup() {
    let source = format!(
        "word id generic [T] where [T Copy] [T -- T] effects []{{}} fn main() effects []{{{}}}",
        "1 generic.call id [i64] drop ".repeat(2000)
    );
    let checked = compile_with_profile(
        &source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    let provenance = checked.generics().unwrap();
    assert_eq!(provenance.instances().len(), 1);
    assert_eq!(provenance.instances()[0].call_sites().len(), 2000);
    assert_eq!(
        provenance.source_sha256(),
        khan::digest::sha256_hex(source.as_bytes())
    );
    assert!(
        khan::eval::execute(&checked, "main", vec![], &Default::default())
            .unwrap()
            .values
            .is_empty()
    );
}

#[test]
fn recursive_specializations_compose_argument_permutations_and_cache_before_visiting() {
    let source = "word a generic [T U] where [T Copy U Copy] [T U -- T U] effects [nontermination-possible]{swap generic.call b [U T] swap} word b generic [X Y] where [X Copy Y Copy] [X Y -- X Y] effects [nontermination-possible]{swap generic.call a [Y X] swap} fn enter(x i64,y bool)->(i64,bool) effects [nontermination-possible]{x y generic.call a [i64 bool]}";
    let checked = compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap();
    assert_eq!(checked.generics().unwrap().instances().len(), 2);
    let limits = khan::eval::RunLimits {
        max_steps: 40,
        ..Default::default()
    };
    assert_eq!(
        khan::eval::execute(
            &checked,
            "enter",
            vec![khan::eval::Value::I64(1), khan::eval::Value::Bool(true)],
            &limits
        )
        .unwrap_err()
        .code,
        "R100"
    );
    let changing = "word a generic [T U] where [T Copy U Copy] [T U -- T U] effects [nontermination-possible]{swap generic.call a [U T] swap}";
    assert_eq!(
        compile_with_profile(
            changing,
            &Limits::default(),
            LanguageProfile::AnnotatedGenericsExperiment0
        )
        .unwrap_err()
        .code,
        "G005"
    );
}

#[test]
fn instance_and_node_quotas_preserve_finished_judgments_when_raised() {
    use khan::generics::{self, GenericLimits};
    let source = "word duplicate generic [T] where [T Copy] [T -- T T] effects []{dup} fn main() effects []{1 generic.call duplicate [i64] drop drop true generic.call duplicate [bool] drop drop}";
    let one = GenericLimits {
        max_instances: 1,
        ..Default::default()
    };
    assert_eq!(
        generics::compile(source, &Limits::default(), &one)
            .unwrap_err()
            .code,
        "G900"
    );
    let base = generics::compile(source, &Limits::default(), &Default::default()).unwrap();
    let raised = GenericLimits {
        max_instances: 10240,
        max_instances_per_declaration: 1280,
        max_work: 10_000_000,
        max_specialized_nodes: 1_000_000,
        max_metadata_bytes: 10_485_760,
        max_depth: 320,
        max_parameters: 80,
    };
    let expanded = generics::compile(source, &Limits::default(), &raised).unwrap();
    assert_eq!(base.program(), expanded.program());
    assert_eq!(base.signatures(), expanded.signatures());
    assert_eq!(base.generics(), expanded.generics());
    let one_node = GenericLimits {
        max_specialized_nodes: 1,
        ..Default::default()
    };
    assert_eq!(
        generics::compile(source, &Limits::default(), &one_node)
            .unwrap_err()
            .code,
        "G900"
    );
}

#[test]
fn cached_leaf_does_not_hide_an_instantiation_depth_violation() {
    use khan::generics::{self, GenericLimits};
    let source = "word leaf generic [T] where [T Copy] [--] effects []{} word inner generic [T] where [T Copy] [--] effects []{generic.call leaf [T]} word outer generic [T] where [T Copy] [--] effects []{generic.call inner [T]} fn main() effects []{generic.call leaf [i64] generic.call outer [i64]}";
    let limits = GenericLimits {
        max_depth: 2,
        ..Default::default()
    };
    assert_eq!(
        generics::compile(source, &Limits::default(), &limits)
            .unwrap_err()
            .code,
        "G900"
    );
    assert_eq!(
        generics::compile(
            source,
            &Limits::default(),
            &GenericLimits {
                max_depth: 3,
                ..Default::default()
            }
        )
        .unwrap()
        .generics()
        .unwrap()
        .instances()
        .len(),
        3
    );
}

#[test]
fn generic_interface_copies_and_fixed_provenance_obey_preallocation_limits() {
    use khan::generics::{self, GenericLimits};
    let params = "T ".repeat(2000);
    let concrete = "i64 ".repeat(2000);
    let source = format!(
        "word id generic [T] where [T Copy] [{params}--{params}] effects []{{}} word caller [{concrete}--{concrete}] effects []{{generic.call id [i64]}}"
    );
    let tiny = GenericLimits {
        max_work: 1000,
        max_specialized_nodes: 1,
        max_metadata_bytes: 4096,
        ..Default::default()
    };
    assert_eq!(
        generics::compile(&source, &Limits::default(), &tiny)
            .unwrap_err()
            .code,
        "G900"
    );
    let none = GenericLimits {
        max_metadata_bytes: 1,
        ..Default::default()
    };
    assert_eq!(
        generics::compile("", &Limits::default(), &none)
            .unwrap_err()
            .code,
        "G900"
    );
}

#[test]
fn source_bindings_cannot_shadow_original_template_declarations() {
    for source in [
        "word id generic [T] where [T Copy] [T -- T] effects []{} fn main()->i64 effects []{42 let id id}",
        "word id generic [T] where [T Copy] [T -- T] effects []{} fn main(id i64)->i64 effects []{id}",
    ] {
        assert_eq!(
            compile_with_profile(
                source,
                &Limits::default(),
                LanguageProfile::AnnotatedGenericsExperiment0
            )
            .unwrap_err()
            .code,
            "E0202"
        );
    }
}

#[test]
fn failed_ground_calls_retain_original_template_arguments_and_source_context() {
    let source = "word identity generic [T] where [T Copy] [T -- T] effects []{} fn main()->i64 effects []{1 generic.call identity [bool]}";
    let error = compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap_err();
    assert_eq!(error.code, "E0205");
    assert_eq!(
        &source[error.span.start..error.span.end],
        "generic.call identity [bool]"
    );
    assert!(
        error.message.contains("identity [bool]"),
        "{}",
        error.message
    );
    assert!(
        error
            .message
            .contains(&format!("template 0..{}", source.find(" fn").unwrap())),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("before") && error.message.contains("after"),
        "{}",
        error.message
    );
}

#[test]
fn ground_diagnostics_use_actual_template_identity_without_redacting_original_lookalikes() {
    let limits = khan::Limits::default();
    let profile = khan::check::LanguageProfile::AnnotatedGenericsExperiment0;
    let source = "word id generic [T] where [T Copy] [T -- T] effects []{}\nfn main() effects []{1 generic.call id [bool] drop}";
    let error = khan::compile_with_profile(source, &limits, profile).unwrap_err();
    assert_eq!(error.code, "E0205");
    assert!(
        error.message.contains("operation: generic.call id [bool]"),
        "{error}"
    );
    assert!(!error.message.contains("__kg_instance_"), "{error}");
    assert!(
        error.message.contains("before:") && error.message.contains("after:"),
        "{error}"
    );
    assert_eq!(error.span.start, source.find("generic.call").unwrap());
    let original = "word id generic [T] where [T Copy] [T -- T] effects []{} fn __kg_instance_0_0_0(x bool) effects []{} fn main() effects []{true generic.call id [bool] drop 1 __kg_instance_0_0_0}";
    let error = khan::compile_with_profile(original, &limits, profile).unwrap_err();
    assert_eq!(error.code, "E0205");
    assert!(
        error.message.contains("operation: __kg_instance_0_0_0"),
        "{error}"
    );
}
