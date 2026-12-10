use khan::{
    check::LanguageProfile,
    modules::{ModuleDiagnostic, ModuleLimits, ModuleSource, compile_package},
};

fn source(id: &str, name: &str, text: &str, routes: &[(&str, &str)]) -> ModuleSource {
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
fn compile(app: &str, dep: &str) -> Result<khan::modules::CheckedPackage, ModuleDiagnostic> {
    compile_package(
        "a",
        &[
            source("a", "app", app, &[("dep", "b")]),
            source("b", "dep", dep, &[]),
        ],
        &ModuleLimits {
            language_profile: LanguageProfile::DataTypesExperiment0,
            ..Default::default()
        },
    )
}

#[test]
fn two_instances_of_imported_constructor_execute_with_one_original_header() {
    let dep = "# λ\nmodule dep; pub record Box generic [T] where [T Copy] {pub value T} pub word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]}";
    let app = "module app; use dep as d; fn main() effects [host-io trap] {41 generic.call d.box [i64] field.get d.Box[i64] value 1 + println true generic.call d.box [bool] field.get d.Box[bool] value println}";
    let package = compile(app, dep).unwrap();
    assert_eq!(
        khan::eval::execute(package.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "42\ntrue\n"
    );
    let records = package
        .program()
        .program()
        .types
        .types
        .iter()
        .filter_map(|def| match def {
            khan::type_context::TypeDefinition::Record { identity, .. }
                if identity.declaration == "Box" =>
            {
                Some(identity)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|identity| identity.source_digest
        == khan::digest::sha256_bytes(dep.as_bytes())
        && identity.arguments.len() == 1));
    assert_ne!(records[0].arguments, records[1].arguments);
}

#[test]
fn nested_imported_constructor_and_repeated_alias_keep_nominal_identity() {
    let dep = "module dep; pub record Box generic [T] where [T Copy] {pub value T}";
    let app = "module app; use dep as d; use dep as e; fn main() effects [host-io trap] {7 record.new d.Box[i64] record.new e.Box[d.Box[i64]] field.get d.Box[e.Box[i64]] value field.get e.Box[i64] value println}";
    let package = compile(app, dep).unwrap();
    assert_eq!(package.program().program().types.types.len(), 8);
    assert_eq!(
        khan::eval::execute(package.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "7\n"
    );
}

#[test]
fn private_constructor_in_phantom_public_argument_rejects() {
    for declaration in [
        "record Secret{} pub record Tag generic [T] where [T Copy] {} pub fn leak()->Tag[Secret] effects [] {record.new Tag[Secret]}",
        "record Secret{} pub record Tag generic [T] where [T Copy] {} pub record Public {pub field Tag[Secret]}",
        "record Secret{} pub record Tag generic [T] where [T Copy] {} pub word leak generic [T] where [T Copy] [Tag[Secret] T -- T] effects [] {swap drop}",
    ] {
        let error = compile(
            "module app; use dep as d; fn main() effects [] {}",
            &format!("module dep; {declaration}"),
        )
        .unwrap_err();
        assert_eq!(error.diagnostic.code, "M004", "{declaration}");
        assert_eq!(error.source_id.as_deref(), Some("b"));
    }
}

#[test]
fn private_generic_field_requires_defining_module_authority() {
    let dep = "module dep; pub record Box generic [T] where [T Copy] {value T} pub word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]} pub word unbox generic [T] where [T Copy] [Box[T] -- T] effects [] {field.get Box[T] value}";
    let package = compile("module app; use dep as d; fn main() effects [host-io trap] {9 generic.call d.box [i64] generic.call d.unbox [i64] println}", dep).unwrap();
    assert_eq!(
        khan::eval::execute(package.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "9\n"
    );
    for body in [
        "9 record.new d.Box[i64] drop",
        "9 generic.call d.box [i64] field.get d.Box[i64] value drop",
    ] {
        let error = compile(
            &format!("module app; use dep as d; fn main() effects [] {{{body}}}"),
            dep,
        )
        .unwrap_err();
        assert_eq!(error.diagnostic.code, "M004");
        assert_eq!(error.source_id.as_deref(), Some("a"));
    }
}

#[test]
fn private_and_unwritten_constructor_routes_are_not_authority() {
    let dep = "module dep; record Hidden generic [T] where [T Copy] {} pub record Public generic [T] where [T Copy] {}";
    for ty in [
        "d.Hidden[i64]",
        "dep.Public[i64]",
        "__km_t_1_Public[i64]",
        "d.other.Public[i64]",
    ] {
        assert!(
            compile(
                &format!("module app; use dep as d; fn main() effects [] {{record.new {ty} drop}}"),
                dep
            )
            .is_err(),
            "{ty}"
        );
    }
}

#[test]
fn unused_imported_constructor_graphs_and_bounds_are_checked() {
    for definition in [
        "pub record Loop generic [T] where [T Copy] {value Loop[T]}",
        "pub record A generic [T] where [T Copy] {value B[T]} pub record B generic [T] where [T Copy] {value A[T]}",
        "pub record Loop generic [T] where [T Copy] {value Loop[Loop[T]]}",
        "pub record Number generic [T] where [T Numeric] {value T} pub record Weak generic [T] where [T Copy] {value Number[T]}",
        "pub record Bad generic [T] where [T Copy] {value Unknown[T]}",
        "pub record Pair generic [T U] where [T Copy U Copy] {first T,second U} pub record Bad {value Pair[i64]}",
    ] {
        assert!(
            compile(
                "module app; use dep as d; fn main() effects [] {}",
                &format!("module dep; {definition}")
            )
            .is_err(),
            "{definition}"
        );
    }
}

#[test]
fn constructor_binders_cannot_shadow_module_types_aliases_functions_or_internal_names() {
    for binder in ["d", "Other", "helper", "__km_fake"] {
        let app = format!(
            "module app; use dep as d; record Other{{}} record Box generic [{binder}] where [{binder} Copy] {{}} fn helper() effects [] {{}} fn main() effects [] {{}}"
        );
        let result = compile(&app, "module dep; pub record Point{}");
        assert!(result.is_err(), "binder {binder} was accepted");
    }
}

#[test]
fn ordinary_record_can_hold_an_imported_application_with_forward_local_type() {
    let package=compile(
        "module app; use dep as d; record Outer {inner d.Box[Later]} record Later {value i64} fn main() effects [host-io trap] {12 record.new Later record.new d.Box[Later] record.new Outer field.get Outer inner field.get d.Box[Later] value field.get Later value println}",
        "module dep; pub record Box generic [T] where [T Copy] {pub value T}",
    ).unwrap();
    assert_eq!(package.program().program().type_origins.len(), 2);
    assert_eq!(
        khan::eval::execute(package.program(), "main", vec![], &Default::default())
            .unwrap()
            .output,
        "12\n"
    );
}

#[test]
fn actual_private_package_cli_executes_imported_instances_reference_native_and_wasm() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!(
        "khan-constructor-module-backends-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    for (path, text) in [
        (
            "app/Khan.toml",
            "schema_version = 4\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n[dependencies]\ndep = \"libs/dep\"\n",
        ),
        (
            "libs/dep/Khan.toml",
            "schema_version = 4\nname = \"dep\"\nversion = \"0.1.0\"\nentry = \"dep\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\ndep = \"src/dep.kh\"\n[dependencies]\n",
        ),
        (
            "libs/dep/src/dep.kh",
            "module dep; pub record Box generic [T] where [T Copy] {pub value T} pub word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]}",
        ),
        (
            "app/src/main.kh",
            "module main; use dep.dep as d; fn main() effects [host-io trap] {41 generic.call d.box [i64] field.get d.Box[i64] value 1 + println true generic.call d.box [bool] field.get d.Box[bool] value println 13 record.new d.Box[i64] record.new d.Box[d.Box[i64]] field.get d.Box[d.Box[i64]] value field.get d.Box[i64] value println}",
        ),
    ] {
        let destination = root.join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(destination, text).unwrap();
    }
    let expected = b"42\ntrue\n13\n";
    let cli = |action: &str, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg(action)
            .arg(root.join("app"))
            .arg("--workspace")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    for target in ["reference", "native-llvm", "wasm32-web"] {
        let lock = root.join(format!("{target}.lock"));
        cli("lock", &["--target", target, "-o", lock.to_str().unwrap()]);
        if target == "reference" {
            assert_eq!(
                cli("run", &["--locked", lock.to_str().unwrap()]).stdout,
                expected
            );
        } else if target == "native-llvm" {
            let executable = root.join("main.native");
            cli(
                "build",
                &[
                    "--locked",
                    lock.to_str().unwrap(),
                    "--experimental-llvm",
                    "-o",
                    executable.to_str().unwrap(),
                ],
            );
            let output = Command::new(executable).output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, expected);
        } else {
            let wasm = root.join("main.wasm");
            cli(
                "build",
                &[
                    "--locked",
                    lock.to_str().unwrap(),
                    "--target",
                    target,
                    "-o",
                    wasm.to_str().unwrap(),
                ],
            );
            let output=Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["--input-type=module","-e",r#"import fs from 'node:fs';import{instantiatePackage}from'./web/wasm-runtime.mjs';const bytes=fs.readFileSync(process.argv[1]);const manifest=JSON.parse(fs.readFileSync(process.argv[2]));if(JSON.stringify(Object.keys(manifest.functions))!==JSON.stringify(['main']))throw Error('helpers exposed');const records=manifest.types.filter(x=>x.kind==='record');if(records.length!==3||records.some(x=>x.identity.arguments.length!==1||x.identity.declaration!=='Box'))throw Error('application identities');let out='';const runtime=await instantiatePackage(manifest,bytes,{output:x=>out+=x});runtime.call('main');runtime.dispose();process.stdout.write(out);"#])
                .arg(&wasm).arg(wasm.with_extension("web.json")).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, expected);
        }
    }
    fs::remove_dir_all(root).unwrap();
}
