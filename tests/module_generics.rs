use khan::{
    ast::{FunctionKind, SignatureOrigin},
    check::LanguageProfile,
    eval::{Value, execute},
    modules::{self, ModuleLimits, ModuleSource},
};
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

fn unit(id: &str, name: &str, text: &str, routes: &[(&str, &str)]) -> ModuleSource {
    ModuleSource {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(p, id)| ((*p).into(), (*id).into()))
            .collect::<BTreeMap<_, _>>(),
    }
}
fn limits() -> ModuleLimits {
    ModuleLimits {
        language_profile: LanguageProfile::AnnotatedGenericsExperiment0,
        ..Default::default()
    }
}
fn example() -> [ModuleSource; 2] {
    [
        unit(
            "app",
            "app",
            "module app; use math as m; pub fn twice(x i64)->i64 effects []{x generic.call m.twice [i64]} fn main() effects []{}",
            &[("math", "math")],
        ),
        unit(
            "math",
            "math",
            "module math; pub word twice generic [T] where [T Numeric] [T -- T] effects []{dup +}",
            &[],
        ),
    ]
}

#[test]
fn imported_templates_execute_through_reference_and_keep_only_concrete_exports() {
    let package = modules::compile_package("app", &example(), &limits()).unwrap();
    let name = package.exported_symbol("app", "twice").unwrap();
    assert_eq!(
        execute(
            package.program(),
            name,
            vec![Value::I64(21)],
            &Default::default()
        )
        .unwrap()
        .values,
        vec![Value::I64(42)]
    );
    assert!(package.exported_symbol("math", "twice").is_none());
    let provenance = package.program().generics().unwrap();
    assert_eq!(provenance.templates().len(), 1);
    assert_eq!(provenance.instances().len(), 1);
    let instance = &provenance.instances()[0];
    let concrete = package
        .program()
        .program()
        .functions
        .iter()
        .find(|f| f.name == instance.symbol())
        .unwrap();
    assert_eq!(concrete.kind, FunctionKind::Word);
    assert_eq!(concrete.signature_origin, SignatureOrigin::Specialized);
    let ir = khan::kir::lower(package.program()).unwrap();
    assert!(ir.export_eligible(name));
    assert!(!ir.export_eligible(instance.symbol()));
    assert_eq!(
        khan::c_abi::generate(
            package.program(),
            &[khan::c_abi::Export {
                function: instance.symbol().into(),
                symbol: "leak".into()
            }]
        )
        .unwrap_err()
        .code,
        "F006"
    );
}

#[test]
fn imported_specializations_reach_actual_native_and_wasm_execution() {
    let package = modules::compile_package("app", &example(), &limits()).unwrap();
    let artifact = khan::c_abi::generate(
        package.program(),
        &[khan::c_abi::Export {
            function: package.exported_symbol("app", "twice").unwrap().into(),
            symbol: "api_twice".into(),
        }],
    )
    .unwrap();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/module-generics/{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let llvm = dir.join("module.ll");
    fs::write(&llvm, artifact.llvm_ir()).unwrap();
    let main = dir.join("main.c");
    fs::write(&main, "#include <stdint.h>\n#include <stdio.h>\nextern int64_t api_twice(int64_t);\nint main(void){printf(\"%lld\\n\",(long long)api_twice(21));return 0;}\n").unwrap();
    let native = dir.join("native");
    let built = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(&llvm)
        .arg(&main)
        .arg("-o")
        .arg(&native)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let run = Command::new(&native).output().unwrap();
    assert!(run.status.success());
    assert_eq!(run.stdout, b"42\n");
    let wasm = dir.join("module.wasm");
    let built = Command::new("clang")
        .args([
            "--target=wasm32-unknown-unknown",
            "-O2",
            "-nostdlib",
            "-Wno-override-module",
            "-Wl,--no-entry",
            "-Wl,--allow-undefined",
            "-Wl,--export=api_twice",
        ])
        .arg(&llvm)
        .arg("-o")
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let run = Command::new("node").args(["--input-type=module", "-e", "import {readFile} from 'node:fs/promises';const bytes=await readFile(process.argv[1]);const {instance}=await WebAssembly.instantiate(bytes);if(instance.exports.api_twice(21n)!==42n)throw Error('wrong specialization');if(Object.keys(instance.exports).some(n=>n.includes('__kg')||n.includes('twice')&&n!=='api_twice'))throw Error('private export');process.stdout.write('42\\n');"]).arg(wasm).output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"42\n");
}

#[test]
fn privacy_routes_and_guessed_names_are_checked_even_after_trap() {
    for (body, code) in [
        ("generic.call m.secret [i64]", "M004"),
        ("trap generic.call m.secret [i64]", "M004"),
        ("generic.call __km_f_1_secret [i64]", "M003"),
        ("generic.call absent.secret [i64]", "M003"),
    ] {
        let sources = [
            unit(
                "app",
                "app",
                &format!("module app; use math as m; fn main() effects [trap]{{1 {body} drop}}"),
                &[("math", "math")],
            ),
            unit(
                "math",
                "math",
                "module math; word secret generic [T] where [T Copy] [T -- T] effects []{}",
                &[],
            ),
        ];
        let error = modules::compile_package("app", &sources, &limits()).unwrap_err();
        assert_eq!(error.diagnostic.code, code, "{error}");
        assert_eq!(error.source_id.as_deref(), Some("app"));
    }
}

#[test]
fn all_unused_templates_are_checked_and_errors_locate_original_unicode_source() {
    let text = "module unused; # λ\n word bad generic [T] where [T Copy] [T -- T] effects []{neg}";
    let sources = [
        unit("app", "app", "module app; fn main() effects []{}", &[]),
        unit("unused", "unused", text, &[]),
    ];
    let error = modules::compile_package("app", &sources, &limits()).unwrap_err();
    assert_eq!(error.source_id.as_deref(), Some("unused"));
    assert_eq!(
        &text[error.diagnostic.span.start..error.diagnostic.span.end],
        "neg"
    );
    assert!(!error.diagnostic.message.contains("__km_"));
}

#[test]
fn module_order_preserves_global_ids_instances_and_canonical_ir() {
    let sources = example();
    let a = modules::compile_package("app", &sources, &limits()).unwrap();
    let b = modules::compile_package("app", &[sources[1].clone(), sources[0].clone()], &limits())
        .unwrap();
    assert_eq!(a.program().generics(), b.program().generics());
    assert_eq!(a.symbols(), b.symbols());
    assert_eq!(
        khan::kir::lower(a.program()).unwrap().structural_text(),
        khan::kir::lower(b.program()).unwrap().structural_text()
    );
}

#[test]
fn distinct_module_binders_do_not_unify_and_capability_bounds_cross_imports() {
    let sources = [
        unit(
            "app",
            "app",
            "module app; use integers as i; use copies as c; fn main() effects []{7 generic.call i.id [i64] drop true generic.call c.id [bool] drop}",
            &[("integers", "i"), ("copies", "c")],
        ),
        unit(
            "i",
            "integers",
            "module integers; pub word id generic [T] where [T Integer] [T -- T] effects []{}",
            &[],
        ),
        unit(
            "c",
            "copies",
            "module copies; pub word id generic [T] where [T Copy] [T -- T] effects []{}",
            &[],
        ),
    ];
    let package = modules::compile_package("app", &sources, &limits()).unwrap();
    assert_eq!(package.program().generics().unwrap().instances().len(), 2);
    let mut bad = sources.clone();
    bad[0].text = bad[0]
        .text
        .replace("7 generic.call i.id [i64]", "true generic.call i.id [bool]");
    assert!(modules::compile_package("app", &bad, &limits()).is_err());
}

#[test]
fn template_function_conflicts_and_generic_main_are_rejected() {
    for text in [
        "module app; word id generic [T] where [T Copy] [T -- T] effects []{} fn id() effects []{} fn main() effects []{}",
        "module app; word main generic [T] where [T Copy] [T -- T] effects []{}",
    ] {
        let error = modules::compile_package("app", &[unit("app", "app", text, &[])], &limits())
            .unwrap_err();
        assert!(matches!(error.diagnostic.code, "M006" | "M008"), "{error}");
    }
}

#[test]
fn module_specialization_limits_are_configurable_and_raising_them_preserves_instances() {
    let sources = [
        unit(
            "app",
            "app",
            "module app; use math as m; fn main() effects []{7 generic.call m.id [i64] drop true generic.call m.id [bool] drop}",
            &[("math", "math")],
        ),
        unit(
            "math",
            "math",
            "module math; pub word id generic [T] where [T Copy] [T -- T] effects []{}",
            &[],
        ),
    ];
    let mut tiny = limits();
    tiny.generic_limits.max_instances = 1;
    let error = modules::compile_package("app", &sources, &tiny).unwrap_err();
    assert_eq!(error.diagnostic.code, "G900");
    assert_eq!(error.source_id.as_deref(), Some("app"));
    assert!(
        sources[0].text[error.diagnostic.span.start..error.diagnostic.span.end]
            .starts_with("generic.call")
    );
    let normal = modules::compile_package("app", &sources, &limits()).unwrap();
    tiny.generic_limits.max_instances = 100;
    let raised = modules::compile_package("app", &sources, &tiny).unwrap();
    assert_eq!(
        normal.program().generics().unwrap().instances(),
        raised.program().generics().unwrap().instances()
    );
}

#[test]
fn public_template_can_use_private_local_helpers_with_original_runtime_spans() {
    let library = "module math; # λ\n word inner generic [U] where [U Integer] [U -- U] effects [trap]{dup /} pub word outer generic [T] where [T Integer] [T -- T] effects [trap]{generic.call inner [T]}";
    let sources = [
        unit(
            "app",
            "app",
            "module app; use math as m; fn main() effects [trap]{0 generic.call m.outer [i64] drop}",
            &[("math", "math")],
        ),
        unit("math", "math", library, &[]),
    ];
    let package = modules::compile_package("app", &sources, &limits()).unwrap();
    assert_eq!(package.program().generics().unwrap().templates().len(), 2);
    assert_eq!(package.program().generics().unwrap().instances().len(), 2);
    let error = execute(
        package.program(),
        package.entry(),
        vec![],
        &Default::default(),
    )
    .unwrap_err();
    let located = package.locate(&error);
    assert_eq!(located.source_id.as_deref(), Some("math"));
    assert_eq!(
        &library[located.diagnostic.span.start..located.diagnostic.span.end],
        "/"
    );
}

#[test]
fn authorized_route_still_requires_a_written_use_and_legacy_profile_rejects_templates() {
    let mut sources = example();
    sources[0].text = sources[0].text.replace("use math as m; ", "");
    assert_eq!(
        modules::compile_package("app", &sources, &limits())
            .unwrap_err()
            .diagnostic
            .code,
        "M003"
    );
    assert!(modules::compile_package("app", &example(), &Default::default()).is_err());
}

#[test]
fn public_root_templates_remain_source_only_and_original_names_are_validated() {
    let text = "module app; pub word id generic [T] where [T Copy] [T -- T] effects []{} pub fn answer()->i64 effects []{42 generic.call id [i64]} fn main() effects []{}";
    let package =
        modules::compile_package("app", &[unit("app", "app", text, &[])], &limits()).unwrap();
    assert!(package.symbols().iter().any(|s| s.name == "id" && s.public));
    assert!(package.exported_symbol("app", "id").is_none());
    assert!(package.exported_symbol("app", "answer").is_some());
    let ir = khan::kir::lower(package.program()).unwrap();
    for symbol in package.program().generics().unwrap().instances() {
        assert!(!ir.export_eligible(symbol.symbol()));
    }
    for text in [
        "module app; word println generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{}",
        "module app; word __km_hidden generic [T] where [T Copy] [T -- T] effects []{} fn main() effects []{}",
        "module app; word id generic [T] where [T Copy] [T -- T] effects []{let __km_capture __km_capture} fn main() effects []{}",
        "module app; word id generic [T] where [T Copy] [T -- T] effects []{let id id} fn main() effects []{}",
        "module app; word id generic [T] where [T Copy] [T -- T] effects []{let value let value value} fn main() effects []{}",
    ] {
        assert!(
            modules::compile_package("app", &[unit("app", "app", text, &[])], &limits()).is_err(),
            "{text}"
        );
    }
}

#[test]
fn provenance_preserves_original_units_declarations_and_call_sites() {
    let sources = example();
    let package = modules::compile_package("app", &sources, &limits()).unwrap();
    let provenance = package.program().generics().unwrap();
    let identity = provenance.source_identity();
    assert_eq!(
        identity.kind(),
        khan::generics::SourceIdentityKind::ModuleGraph
    );
    assert_eq!(identity.root_id(), Some("app"));
    assert_eq!(
        provenance.source_sha256(),
        khan::digest::sha256_hex(sources[0].text.as_bytes())
    );
    assert_eq!(
        identity.units().iter().map(|u| u.id()).collect::<Vec<_>>(),
        vec!["app", "math"]
    );
    assert_eq!(
        identity.units()[0].routes(),
        &[("math".into(), "math".into())]
    );
    let template = &provenance.templates()[0];
    let origin = &identity.declarations()[template.declaration() as usize];
    assert_eq!(origin.source_id(), "math");
    assert_eq!(origin.original_name(), "twice");
    assert_eq!(origin.local_ordinal(), 0);
    assert_eq!(origin.virtual_span(), template.span());
    assert!(
        sources[1].text[origin.local_span().start..origin.local_span().end]
            .starts_with("word twice generic")
    );
    let instance = &provenance.instances()[0];
    assert_eq!(instance.declaration(), template.declaration());
    assert_eq!(instance.template_span(), template.span());
    let call = &instance.call_sites()[0];
    let located = package.locate(&khan::Diagnostic::new("TEST", "instantiation", call.span()));
    assert_eq!(located.source_id.as_deref(), Some("app"));
    assert!(
        sources[0].text[located.diagnostic.span.start..located.diagnostic.span.end]
            .starts_with("generic.call m.twice")
    );
    assert!(matches!(
        call.caller(),
        khan::generics::CallerOrigin::Function(_)
    ));
}

#[test]
fn unused_authorized_routes_and_units_are_bound_into_source_identity() {
    let mut sources = example().to_vec();
    sources[0]
        .imports
        .insert("unused.route".into(), "math".into());
    sources.push(unit("unused", "unused", "module unused;", &[]));
    let complete = modules::compile_package("app", &sources, &limits()).unwrap();
    let full = complete.program().generics().unwrap().source_identity();
    assert_eq!(full.units().len(), 3);
    assert!(
        full.units()[0]
            .routes()
            .contains(&("unused.route".into(), "math".into()))
    );
    sources[0].imports.remove("unused.route");
    let reduced = modules::compile_package("app", &sources, &limits()).unwrap();
    assert_ne!(
        full.semantic_sha256(),
        reduced
            .program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256()
    );
    assert_eq!(
        complete.program().generics().unwrap().source_sha256(),
        reduced.program().generics().unwrap().source_sha256()
    );
}

#[test]
fn structured_identity_binds_root_and_active_routes_without_changing_root_text_hash() {
    let mut sources = vec![
        unit(
            "app",
            "app",
            "module app; use chosen as m; fn main() effects [host-io trap]{12 5 generic.call m.combine [i64] println}",
            &[("chosen", "plus")],
        ),
        unit(
            "plus",
            "plus",
            "module plus; pub word combine generic [T] where [T Integer] [T T -- T] effects []{+}",
            &[],
        ),
        unit(
            "minus",
            "minus",
            "module minus; pub word combine generic [T] where [T Integer] [T T -- T] effects []{-}",
            &[],
        ),
    ];
    let first = modules::compile_package("app", &sources, &limits()).unwrap();
    sources[0].imports.insert("chosen".into(), "minus".into());
    let second = modules::compile_package("app", &sources, &limits()).unwrap();
    let a = first.program().generics().unwrap();
    let b = second.program().generics().unwrap();
    assert_eq!(a.source_sha256(), b.source_sha256());
    assert_ne!(
        a.source_identity().semantic_sha256(),
        b.source_identity().semantic_sha256()
    );
    assert_eq!(
        khan::eval::execute(first.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "17\n"
    );
    assert_eq!(
        khan::eval::execute(second.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n"
    );
    let call = &b.instances()[0].call_sites()[0];
    let coordinate = b.source_identity().locate(call.span()).unwrap();
    assert_eq!(coordinate.source_id(), "app");
    assert_eq!(coordinate.virtual_span(), call.span());
    assert_eq!(
        &sources[0].text[coordinate.local_span().start..coordinate.local_span().end],
        "generic.call m.combine [i64]"
    );
    assert!(b.source_identity().locate(khan::Span::default()).is_none());
    let roots = vec![
        unit("a", "a", "module a; fn main() effects []{}", &[]),
        unit("b", "b", "module b; fn main() effects []{}", &[]),
    ];
    let root_a = modules::compile_package("a", &roots, &limits()).unwrap();
    let root_b = modules::compile_package("b", &roots, &limits()).unwrap();
    assert_ne!(
        root_a
            .program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256(),
        root_b
            .program()
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256()
    );
}
