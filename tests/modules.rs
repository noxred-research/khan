use khan::{
    eval::{RunLimits, execute},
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
            .map(|(path, id)| ((*path).into(), (*id).into()))
            .collect::<BTreeMap<_, _>>(),
    }
}

#[test]
fn cpu_control_interfaces_keep_authorized_worker_identity_through_module_resolution() {
    let sources = [
        unit(
            "app",
            "app",
            "module app; use workers as w; pub fn retire(take task Task[w.work []]) effects [] { task drop } fn main() effects [] {}",
            &[("workers", "workers")],
        ),
        unit(
            "workers",
            "workers",
            "module workers; pub fn work() -> i64 effects [] { 42 }",
            &[],
        ),
    ];
    let limits = ModuleLimits {
        language_profile: khan::check::LanguageProfile::CpuConcurrencyExperiment0,
        ..Default::default()
    };
    let package = modules::compile_package("app", &sources, &limits).unwrap();
    let worker = package.exported_symbol("workers", "work").unwrap();
    let retire = package.exported_symbol("app", "retire").unwrap();
    let signature = &package.program().signatures()[retire];
    let [khan::ast::InterfaceSort::Control(reference)] = signature.inputs.as_slice() else {
        panic!("module resolution erased the control interface");
    };
    let khan::ast::ControlType::Task(reference) =
        &package.program().program().controls[reference.0]
    else {
        panic!("module resolution changed the control kind");
    };
    assert_eq!(reference.callee, worker);
    assert!(reference.type_arguments.is_empty());
    assert_eq!(
        execute(package.program(), "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R010",
    );
}

#[test]
fn cpu_worker_control_interfaces_do_not_bypass_private_import_visibility() {
    let sources = [
        unit(
            "app",
            "app",
            "module app; use workers as w; fn retire(take task Task[w.work []]) effects [] { task drop } fn main() effects [] {}",
            &[("workers", "workers")],
        ),
        unit(
            "workers",
            "workers",
            "module workers; fn work() -> i64 effects [] { 42 }",
            &[],
        ),
    ];
    let limits = ModuleLimits {
        language_profile: khan::check::LanguageProfile::CpuConcurrencyExperiment0,
        ..Default::default()
    };
    let error = modules::compile_package("app", &sources, &limits).unwrap_err();
    assert_eq!(error.diagnostic.code, "M004");
    assert_eq!(error.source_id.as_deref(), Some("app"));
}
#[test]
fn public_imports_resolve_through_explicit_routes_and_actual_checker() {
    let sources = [
        unit(
            "pkg/app",
            "app",
            "module app; use math as m; fn main(){9 m.square println}",
            &[("math", "pkg/math")],
        ),
        unit(
            "pkg/math",
            "math",
            "module math; pub fn square(x i64)->i64{x x *}",
            &[],
        ),
    ];
    let package = modules::compile_package("pkg/app", &sources, &ModuleLimits::default()).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &RunLimits::default()
        )
        .unwrap()
        .output,
        "81\n"
    );
    assert!(package.exported_symbol("pkg/math", "square").is_some());
}

#[test]
fn private_members_transitive_aliases_and_missing_routes_are_rejected() {
    for (root, code) in [
        ("module app; use math as m; fn main(){m.hidden}", "M004"),
        (
            "module app; use math as m; fn main(){m.other.square}",
            "M003",
        ),
        ("module app; fn main(){square}", "M003"),
        ("module app; use absent as m; fn main(){}", "M002"),
    ] {
        let sources = [
            unit("a", "app", root, &[("math", "b")]),
            unit(
                "b",
                "math",
                "module math; fn hidden(){} pub fn square(){}",
                &[],
            ),
        ];
        let error = modules::compile_package("a", &sources, &Default::default()).unwrap_err();
        assert_eq!(error.diagnostic.code, code, "{error}");
        assert_eq!(error.source_id.as_deref(), Some("a"));
    }
}

#[test]
fn all_declared_modules_cycles_and_import_permissions_are_checked() {
    let sources = [
        unit(
            "a",
            "app",
            "module app; use b as b; fn main(){}",
            &[("b", "b")],
        ),
        unit("b", "b", "module b; use app as a;", &[("app", "a")]),
    ];
    assert_eq!(
        modules::compile_package("a", &sources, &Default::default())
            .unwrap_err()
            .diagnostic
            .code,
        "M005"
    );
    let invalid_unused = [
        unit("a", "app", "module app; fn main(){}", &[]),
        unit("b", "unused", "module unused; fn bad(){1 true + drop}", &[]),
    ];
    let error = modules::compile_package("a", &invalid_unused, &Default::default()).unwrap_err();
    assert_eq!(error.source_id.as_deref(), Some("b"));
    assert_eq!(error.diagnostic.code, "E0205");
    let missing = [unit(
        "a",
        "app",
        "module app; fn main(){}",
        &[("missing", "not-supplied")],
    )];
    assert_eq!(
        modules::compile_package("a", &missing, &Default::default())
            .unwrap_err()
            .diagnostic
            .code,
        "M002"
    );
}

#[test]
fn original_names_and_lexical_shadowing_survive_mangling() {
    for source in [
        "module app; fn println(){} fn main(){}",
        "module app; fn __km_f_0_hidden(){} fn main(){}",
        "module app; fn helper(){} fn main(){1 let helper}",
        "module app; fn main(){1 let x 2 let x}",
        "module app; fn f(x i64){1 let x} fn main(){}",
        "module app; fn f(i64 i64){} fn main(){}",
        "module app; fn main(){__km_f_1_secret}",
        "module app; fn main(){1 let dotted.name}",
    ] {
        assert!(
            modules::compile_package("a", &[unit("a", "app", source, &[])], &Default::default())
                .is_err(),
            "{source}"
        );
    }
    let source =
        "module app; fn main(){true if {1 let local local println}else{2 let local local println}}";
    let checked =
        modules::compile_package("a", &[unit("a", "app", source, &[])], &Default::default())
            .unwrap();
    assert_eq!(
        execute(
            checked.program(),
            checked.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "1\n"
    );
    let out_of_scope = "module app; fn main(){true if {1 let value}else{} value drop}";
    let error = modules::compile_package(
        "a",
        &[unit("a", "app", out_of_scope, &[])],
        &Default::default(),
    )
    .unwrap_err();
    assert!(!error.diagnostic.message.contains("__km_"));
}

#[test]
fn alias_collisions_and_builtin_namespace_aliases_are_rejected() {
    for source in [
        "module app; use util as m; use util as m; fn main(){}",
        "module app; use util as m; fn m(){} fn main(){}",
        "module app; use util as m; fn main(){1 let m}",
        "module app; use util as buffer; fn main(){}",
        "module app; use util as unsafe; fn main(){}",
    ] {
        let units = [
            unit("a", "app", source, &[("util", "b")]),
            unit("b", "util", "module util; pub fn new(){}", &[]),
        ];
        assert!(
            modules::compile_package("a", &units, &Default::default()).is_err(),
            "{source}"
        );
    }
}

#[test]
fn resource_modes_and_ownership_are_checked_across_module_calls() {
    let library = "module data; pub fn make()->Buffer<i64>{1 buffer.new} pub fn identity(take value Buffer<i64>)->Buffer<i64>{value} pub fn read(in value Buffer<i64>)->i64{value 0 buffer.get}";
    let root = "module app; use data as d; fn main(){d.make let b b 0 42 buffer.set b d.identity let owned owned d.read println}";
    let sources = [
        unit("a", "app", root, &[("data", "b")]),
        unit("b", "data", library, &[]),
    ];
    let package = modules::compile_package("a", &sources, &Default::default()).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .output,
        "42\n"
    );
    assert!(
        package
            .program()
            .resource_ir()
            .functions()
            .values()
            .any(|f| f
                .certificate()
                .exit_summaries()
                .iter()
                .any(|e| e.returned_allocations == 1))
    );
    let moved = root.replace("owned d.read println", "b d.read println owned drop");
    let bad = [
        unit("a", "app", &moved, &[("data", "b")]),
        sources[1].clone(),
    ];
    assert_eq!(
        modules::compile_package("a", &bad, &Default::default())
            .unwrap_err()
            .diagnostic
            .code,
        "E0300"
    );
}

#[test]
fn foreign_symbols_coalesce_only_exact_prototypes_without_leaking_visibility() {
    let sources = [
        unit(
            "a",
            "app",
            "module app; extern c fn foreign_value()->i64; fn main(){unsafe.call foreign_value drop}",
            &[],
        ),
        unit(
            "b",
            "util",
            "module util; extern c fn foreign_value()->i64; fn unused(){}",
            &[],
        ),
    ];
    let package = modules::compile_package("a", &sources, &Default::default()).unwrap();
    assert_eq!(
        package
            .program()
            .program()
            .functions
            .iter()
            .filter(|f| f.kind == khan::ast::FunctionKind::ExternC)
            .count(),
        1
    );
    let mut conflicting = sources.clone();
    conflicting[1].text = conflicting[1].text.replace("->i64", "->f32");
    assert_eq!(
        modules::compile_package("a", &conflicting, &Default::default())
            .unwrap_err()
            .diagnostic
            .code,
        "M007"
    );
    let mut hidden = sources.clone();
    hidden[0].text = "module app; fn main(){unsafe.call foreign_value drop}".into();
    assert_eq!(
        modules::compile_package("a", &hidden, &Default::default())
            .unwrap_err()
            .diagnostic
            .code,
        "M004"
    );
    hidden[0].text = "module app; fn main(){1 let foreign_value foreign_value println}".into();
    let local = modules::compile_package("a", &hidden, &Default::default()).unwrap();
    assert_eq!(
        execute(local.program(), local.entry(), vec![], &Default::default())
            .unwrap()
            .output,
        "1\n"
    );
}

#[test]
fn diagnostics_return_original_utf8_source_spans_and_runtime_origins() {
    let text = "module util; # λ\n pub fn bad()->i64{1 0 /}";
    let sources = [
        unit(
            "a",
            "app",
            "module app; use util as u; fn main(){u.bad drop}",
            &[("util", "b")],
        ),
        unit("b", "util", text, &[]),
    ];
    let package = modules::compile_package("a", &sources, &Default::default()).unwrap();
    let runtime = execute(
        package.program(),
        package.entry(),
        vec![],
        &Default::default(),
    )
    .unwrap_err();
    let located = package.locate(&runtime);
    assert_eq!(located.source_id.as_deref(), Some("b"));
    assert_eq!(located.diagnostic.code, "R001");
    assert_eq!(
        &text[located.diagnostic.span.start..located.diagnostic.span.end],
        "/"
    );
    let source = &package.sources()[1];
    let unicode = text.find('λ').unwrap();
    let malformed = khan::Diagnostic::new(
        "TEST",
        "invalid caller-supplied span",
        khan::Span::new(
            source.virtual_span.start + unicode + 1,
            source.virtual_span.start + unicode + 2,
        ),
    );
    assert!(package.locate(&malformed).source_id.is_none());
    let bad = text.replace("1 0 /", "1 true +");
    let invalid = [sources[0].clone(), unit("b", "util", &bad, &[])];
    let error = modules::compile_package("a", &invalid, &Default::default()).unwrap_err();
    assert_eq!(error.source_id.as_deref(), Some("b"));
    assert_eq!(
        &bad[error.diagnostic.span.start..error.diagnostic.span.end],
        "+"
    );
}

#[test]
fn input_order_does_not_change_symbols_ir_or_diagnostics() {
    let a = unit(
        "a",
        "app",
        "module app; use util as u; fn main(){u.value println}",
        &[("util", "b")],
    );
    let b = unit("b", "util", "module util; pub fn value()->i64{7}", &[]);
    let one = modules::compile_package("a", &[a.clone(), b.clone()], &Default::default()).unwrap();
    let two = modules::compile_package("a", &[b, a], &Default::default()).unwrap();
    assert_eq!(one.symbols(), two.symbols());
    assert_eq!(
        khan::kir::lower(one.program()).unwrap().structural_text(),
        khan::kir::lower(two.program()).unwrap().structural_text()
    );
}

#[test]
fn invalid_units_have_order_independent_bounded_diagnostics() {
    let first = unit("a", "bad.name", "module app; fn main(){}", &[]);
    let second = unit("z", "also.bad", "module app; fn main(){}", &[]);
    let one = modules::compile_package("a", &[first.clone(), second.clone()], &Default::default())
        .unwrap_err();
    let two = modules::compile_package("a", &[second, first], &Default::default()).unwrap_err();
    assert_eq!(one, two);
    let oversized = unit(&"x".repeat(100_000), "app", "module app; fn main(){}", &[]);
    let error = modules::compile_package("a", &[oversized], &Default::default()).unwrap_err();
    assert!(
        error.source_id.is_none(),
        "oversized identity must not be cloned into diagnostic"
    );
    let limits = ModuleLimits {
        max_total_source_bytes: 1,
        ..Default::default()
    };
    let first = unit("a", "app", "module app; fn main(){}", &[]);
    let second = unit("z", "util", "module util;", &[]);
    assert_eq!(
        modules::compile_package("a", &[first.clone(), second.clone()], &limits).unwrap_err(),
        modules::compile_package("a", &[second, first], &limits).unwrap_err()
    );
}

#[test]
fn entry_legacy_and_resource_budgets_are_explicit() {
    for source in [
        "module app;",
        "module app; word main [--]{}",
        "module app; fn main(x i64){}",
        "module app; fn main()->i64{1}",
    ] {
        assert_eq!(
            modules::compile_package("a", &[unit("a", "app", source, &[])], &Default::default())
                .unwrap_err()
                .diagnostic
                .code,
            "M008"
        );
    }
    let legacy = unit("a", "app", "fn main()->i64{7}", &[]);
    assert!(
        modules::compile_package("a", std::slice::from_ref(&legacy), &Default::default()).is_err()
    );
    let limits = ModuleLimits {
        allow_legacy_root: true,
        ..Default::default()
    };
    let package = modules::compile_package("a", &[legacy], &limits).unwrap();
    assert_eq!(
        execute(
            package.program(),
            package.entry(),
            vec![],
            &Default::default()
        )
        .unwrap()
        .values,
        vec![khan::eval::Value::I64(7)]
    );
    for limits in [
        ModuleLimits {
            max_modules: 0,
            ..Default::default()
        },
        ModuleLimits {
            max_total_source_bytes: 1,
            ..Default::default()
        },
        ModuleLimits {
            max_total_tokens: 1,
            ..Default::default()
        },
    ] {
        assert_eq!(
            modules::compile_package(
                "a",
                &[unit("a", "app", "module app; fn main(){}", &[])],
                &limits
            )
            .unwrap_err()
            .diagnostic
            .code,
            "M900"
        );
    }
}

#[test]
fn native_backend_executes_public_words_and_owned_buffers_from_modules() {
    use std::{fs, path::PathBuf, process::Command};
    let root = unit(
        "root/app",
        "app",
        "module app; use lib as l; fn main(){7 l.twice println l.make let b b l.read println}",
        &[("lib", "dependency/lib")],
    );
    let lib = unit(
        "dependency/lib",
        "lib",
        "module lib; pub word twice [i64 -- i64]{dup +} fn private_value()->i64{42} pub fn make()->Buffer<i64>{1 buffer.new let b b 0 private_value buffer.set b} pub fn read(in b Buffer<i64>)->i64{b 0 buffer.get}",
        &[],
    );
    let package = modules::compile_package("root/app", &[root, lib], &Default::default()).unwrap();
    assert!(
        package
            .exported_symbol("dependency/lib", "private_value")
            .is_none()
    );
    assert!(package.exported_symbol("dependency/lib", "twice").is_some());
    let expected = execute(
        package.program(),
        package.entry(),
        vec![],
        &Default::default(),
    )
    .unwrap()
    .output;
    assert_eq!(expected, "14\n42\n");
    let ir = khan::native::emit_llvm(package.program(), Some(package.entry())).unwrap();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/module-native-tests/{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("program.ll"), ir).unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (tool, args) in [
        (
            "llvm-as",
            vec![
                dir.join("program.ll").into_os_string(),
                "-o".into(),
                dir.join("program.bc").into_os_string(),
            ],
        ),
        (
            "rustc",
            vec![
                root.join("runtime/native.rs").into_os_string(),
                "--crate-type=staticlib".into(),
                "--edition=2024".into(),
                "-C".into(),
                "panic=abort".into(),
                "-O".into(),
                "-o".into(),
                dir.join("runtime.a").into_os_string(),
            ],
        ),
        (
            "clang",
            vec![
                "-O2".into(),
                "-Wno-override-module".into(),
                dir.join("program.ll").into_os_string(),
                dir.join("runtime.a").into_os_string(),
                "-ldl".into(),
                "-lpthread".into(),
                "-lm".into(),
                "-o".into(),
                dir.join("program").into_os_string(),
            ],
        ),
    ] {
        let result = Command::new(tool).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{tool}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let actual = Command::new(dir.join("program")).output().unwrap();
    assert!(actual.status.success(), "{actual:?}");
    assert_eq!(actual.stdout, expected.as_bytes());
}

#[test]
fn library_cannot_resolve_root_main_without_an_import_or_guess_internal_names() {
    let sources = [
        unit("a", "app", "module app; fn main(){}", &[]),
        unit(
            "b",
            "library",
            "module library; pub fn call_root(){main}",
            &[],
        ),
    ];
    let error = modules::compile_package("a", &sources, &Default::default()).unwrap_err();
    assert_eq!(error.diagnostic.code, "M003");
    assert_eq!(error.source_id.as_deref(), Some("b"));
}
