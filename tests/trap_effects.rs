use khan::{
    Limits,
    check::LanguageProfile,
    effects::{self, Effect, EffectSet},
    modules::{self, ModuleLimits, ModuleSource},
};
use std::collections::BTreeMap;

fn unit(id: &str, name: &str, text: &str, routes: &[(&str, &str)]) -> ModuleSource {
    ModuleSource {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}
fn package(
    sources: &[ModuleSource],
    profile: LanguageProfile,
) -> Result<modules::CheckedPackage, modules::ModuleDiagnostic> {
    modules::compile_package(
        "app",
        sources,
        &ModuleLimits {
            language_profile: profile,
            ..ModuleLimits::default()
        },
    )
}
fn set(effects: &[Effect]) -> EffectSet {
    effects.iter().fold(EffectSet::empty(), |set, e| {
        set.union(EffectSet::singleton(*e))
    })
}
fn assert_body(source: &str, name: &str, expected: EffectSet) -> khan::CheckedProgram {
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    let source_report = effects::analyze_source(checked.program(), &Default::default()).unwrap();
    let declared = checked
        .program()
        .functions
        .iter()
        .filter_map(|f| f.declared_effects.map(|e| (f.name.clone(), e)))
        .collect::<BTreeMap<_, _>>();
    let ir = khan::kir::lower(&checked).unwrap();
    let ir_report = effects::analyze_kir(ir.program(), &declared, &Default::default()).unwrap();
    effects::validate_consistency(&source_report, &ir_report).unwrap();
    assert_eq!(checked.effects(), Some(&source_report));
    assert_eq!(source_report.functions[name].body, expected);
    checked
}

#[test]
fn module_original_trap_names_are_reserved_before_mangling_only_in_row_profile() {
    for text in [
        "module app; fn trap() effects [] {} fn main() effects [] {}",
        "module app; pub fn trap() effects [] {} fn main() effects [] {}",
        "module app; fn f(trap i64) effects [] {} fn main() effects [] {}",
        "module app; fn main() effects [] {1 let trap}",
    ] {
        let error = package(
            &[unit("app", "app", text, &[])],
            LanguageProfile::RowEffectsExperiment0,
        )
        .unwrap_err();
        assert_eq!(error.diagnostic.code, "M006", "{error}");
        assert_eq!(error.source_id.as_deref(), Some("app"));
        assert!(
            text[error.diagnostic.span.start..error.diagnostic.span.end].contains("trap"),
            "{error}"
        );
    }
    let legacy = package(
        &[unit(
            "app",
            "app",
            "module app; fn trap()->i64{42} fn main(){trap println}",
            &[],
        )],
        LanguageProfile::Legacy,
    )
    .unwrap();
    assert_eq!(
        khan::eval::execute(
            legacy.program(),
            legacy.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
}

#[test]
fn module_names_import_paths_and_aliases_follow_the_same_profile() {
    let roots = [unit(
        "app",
        "trap",
        "module trap; fn main() effects [] {}",
        &[],
    )];
    assert!(package(&roots, LanguageProfile::RowEffectsExperiment0).is_err());
    let roots = [
        unit(
            "app",
            "app",
            "module app; use lib as trap; fn main() effects [] {}",
            &[("lib", "lib")],
        ),
        unit("lib", "lib", "module lib;", &[]),
    ];
    assert!(package(&roots, LanguageProfile::RowEffectsExperiment0).is_err());
    let roots = [
        unit(
            "app",
            "app",
            "module app; use trap.lib as lib; fn main() effects [] {}",
            &[("trap.lib", "lib")],
        ),
        unit("lib", "lib", "module lib;", &[]),
    ];
    assert!(package(&roots, LanguageProfile::RowEffectsExperiment0).is_err());
    let roots = [
        unit(
            "app",
            "trap",
            "module trap; use library as trap; fn main(){trap.trap println}",
            &[("library", "lib")],
        ),
        unit(
            "lib",
            "library",
            "module library; pub fn trap()->i64{42}",
            &[],
        ),
    ];
    let legacy = package(&roots, LanguageProfile::Legacy).unwrap();
    assert_eq!(
        khan::eval::execute(
            legacy.program(),
            legacy.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
}

#[test]
fn module_visibility_is_checked_even_in_unreachable_suffixes() {
    let roots = [
        unit(
            "app",
            "app",
            "module app; use library as l; fn main() effects [trap] {trap l.hidden}",
            &[("library", "lib")],
        ),
        unit(
            "lib",
            "library",
            "module library; fn hidden() effects [] {}",
            &[],
        ),
    ];
    let error = package(&roots, LanguageProfile::RowEffectsExperiment0).unwrap_err();
    assert_eq!(error.diagnostic.code, "M004");
}

#[test]
fn dead_output_calls_do_not_widen_the_executed_effect_summary() {
    assert_body(
        "fn f() effects [trap] {trap 1 println}",
        "f",
        set(&[Effect::Trap]),
    );
    assert_body(
        "fn io() effects [host-io trap] {1 println} fn f() effects [trap] {trap io}",
        "f",
        set(&[Effect::Trap]),
    );
    assert_body("fn f() effects [trap] {trap f}", "f", set(&[Effect::Trap]));
    let checked = assert_body(
        "fn f() effects [host-io trap] {1 println trap 2 println}",
        "f",
        set(&[Effect::HostIo, Effect::Trap]),
    );
    let ir = khan::kir::lower(&checked).unwrap();
    let print_count = ir.program().functions[0]
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|i| matches!(i.kind, khan::kir::InstructionKind::Print { .. }))
        .count();
    assert_eq!(print_count, 1);
}

#[test]
fn trapped_conditions_and_unconditionally_trapped_bodies_have_no_loop_cycle_effect() {
    for source in [
        "fn f() effects [trap] {while {trap} {1 println} 2 println}",
        "fn f(x bool) effects [trap] {while {x} {trap 2 println}}",
        "fn f(x bool,y bool) effects [trap] {while {x} {y if {trap} else {trap}}}",
    ] {
        assert_body(source, "f", set(&[Effect::Trap]));
    }
    assert_body(
        "fn f() effects [host-io trap] {while {1 println trap} {}}",
        "f",
        set(&[Effect::HostIo, Effect::Trap]),
    );
}

#[test]
fn any_live_backedge_keeps_nontermination_possible_independent_of_stack_bottom() {
    for source in [
        "fn f(x bool,y bool) effects [trap nontermination-possible] {while {x} {y if {trap} else {}}}",
        "fn f(x bool) effects [trap nontermination-possible] {while {x if {trap} else {true}} {}}",
    ] {
        assert_body(
            source,
            "f",
            set(&[Effect::Trap, Effect::NonterminationPossible]),
        );
    }
    assert_body(
        "fn f() effects [nontermination-possible] {while {false} {}}",
        "f",
        set(&[Effect::NonterminationPossible]),
    );
}
