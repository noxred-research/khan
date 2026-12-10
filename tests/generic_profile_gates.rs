use khan::{check::LanguageProfile, source::Limits};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
fn compile(source: &str) -> khan::CheckedProgram {
    khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::AnnotatedGenericsExperiment0,
    )
    .unwrap()
}
const GENERIC: &str = "word duplicate generic [T] where [T Copy] [T -- T T] effects [] {dup} fn answer()->i64 effects []{21 generic.call duplicate [i64] +} fn main() effects [host-io trap]{answer println}";
const FINITE: &str = "word descend generic [T] where [T Copy] [T i64 -- T] effects [trap nontermination-possible]{dup 0 > if{1 - generic.call descend [T]}else{drop}} fn main() effects [host-io trap nontermination-possible]{42 4 generic.call descend [i64] println true 3 generic.call descend [bool] println 1.5f32 2 generic.call descend [f32] println}";
fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&base).unwrap();
    loop {
        let path = base.join(format!(
            "generic-profile-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("test directory: {e}"),
        }
    }
}

#[test]
fn finishing_generic_recursion_matches_reference_and_actual_native_execution() {
    let checked = compile(FINITE);
    assert_eq!(checked.generics().unwrap().instances().len(), 3);
    let reference = khan::eval::execute(&checked, "main", vec![], &Default::default()).unwrap();
    assert_eq!(reference.output, "42\ntrue\n1.5\n");
    let dir = directory();
    let source = dir.join("recursive.kh");
    let executable = dir.join("recursive");
    fs::write(&source, FINITE).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "annotated-generics-experiment-0",
            "--experimental-llvm",
            "-o",
        ])
        .arg(&executable)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let result = Command::new(executable).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, reference.output.as_bytes());
}
#[test]
fn generic_profile_preserves_declared_c_export_boundaries() {
    let checked = compile("fn hidden()->i64{7} fn wrapper()->i64 effects []{hidden}");
    let ir = khan::kir::lower(&checked).unwrap();
    assert!(!ir.export_eligible("hidden"));
    assert!(ir.export_eligible("wrapper"));
    let select = |name: &str| {
        [khan::c_abi::Export {
            function: name.into(),
            symbol: "external_answer".into(),
        }]
    };
    assert_eq!(
        khan::c_abi::generate(&checked, &select("hidden"))
            .unwrap_err()
            .code,
        "F006"
    );
    assert_eq!(
        khan::c_abi::generate_verified(&ir, &select("hidden"))
            .unwrap_err()
            .code,
        "F006"
    );
    assert!(khan::c_abi::generate_verified(&ir, &select("wrapper")).is_ok());
    let mut restricted = ir.into_program();
    restricted
        .source_interfaces
        .get_mut("wrapper")
        .unwrap()
        .export_allowed = false;
    let verified = khan::kir::verify(restricted, &Default::default()).unwrap();
    assert!(!verified.export_eligible("wrapper"));
    assert_eq!(
        khan::c_abi::generate_verified(&verified, &select("wrapper"))
            .unwrap_err()
            .code,
        "F006"
    );
}
#[test]
fn constructed_generic_profile_ir_requires_complete_budgeted_and_truthful_interfaces() {
    let checked = compile("fn noisy() effects [host-io trap]{1 println}");
    let ir = khan::kir::lower(&checked).unwrap();
    let mut missing = ir.clone().into_program();
    missing.source_interfaces.clear();
    assert_eq!(
        khan::kir::verify(missing, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
    let mut false_bound = ir.clone().into_program();
    false_bound
        .source_interfaces
        .get_mut("noisy")
        .unwrap()
        .declared_effects = Some(khan::effects::EffectSet::empty());
    assert_eq!(
        khan::kir::verify(false_bound, &Default::default())
            .unwrap_err()
            .code,
        "EF002"
    );
    let mut relabeled = ir.clone().into_program();
    relabeled.profile = LanguageProfile::Legacy;
    assert_eq!(
        khan::kir::verify(relabeled, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
    let limits = khan::kir::VerificationLimits {
        max_metadata_bytes: 8,
        ..Default::default()
    };
    assert_eq!(
        khan::kir::verify(ir.into_program(), &limits)
            .unwrap_err()
            .code,
        "K900"
    );
}
#[test]
fn generated_instances_remain_private_despite_concrete_explicit_signatures() {
    let checked = compile(GENERIC);
    let ir = khan::kir::lower(&checked).unwrap();
    let instances: Vec<_> = ir
        .program()
        .functions
        .iter()
        .filter(|f| f.name != "answer" && f.name != "main")
        .collect();
    assert!(!instances.is_empty());
    for f in instances {
        assert!(!ir.export_eligible(&f.name));
        assert_eq!(
            khan::c_abi::generate_verified(
                &ir,
                &[khan::c_abi::Export {
                    function: f.name.clone(),
                    symbol: "external_instance".into()
                }]
            )
            .unwrap_err()
            .code,
            "F006"
        );
    }
    assert!(ir.export_eligible("answer"));
    assert!(ir.export_eligible("main"));
    let result = khan::eval::execute(&checked, "answer", vec![], &Default::default()).unwrap();
    assert_eq!(result.values, vec![khan::eval::Value::I64(42)]);
}
#[test]
fn actual_cli_generic_wasm_exports_only_wrappers_and_executes_the_elaborated_guest() {
    assert_wasm_wrapper_exports(GENERIC);
}
#[test]
fn actual_cli_generic_profile_enforces_private_exports_for_ordinary_functions() {
    assert_wasm_wrapper_exports(
        "fn hidden()->i64{42} fn answer()->i64 effects []{hidden} fn main() effects [host-io trap]{answer println}",
    );
}
fn assert_wasm_wrapper_exports(program_source: &str) {
    let dir = directory();
    let source = dir.join("generic.kh");
    let wasm = dir.join("generic.wasm");
    fs::write(&source, program_source).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&source)
        .args([
            "--language-profile",
            "annotated-generics-experiment-0",
            "--target",
            "wasm32-web",
            "-o",
        ])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(wasm.with_extension("web.json")).unwrap()).unwrap();
    let names: BTreeSet<_> = manifest["functions"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(names, BTreeSet::from(["answer", "main"]));
    let loader = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
    let script = "import{readFile}from'node:fs/promises';import{pathToFileURL}from'node:url';const bytes=await readFile(process.argv[2]);const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));const mod=await WebAssembly.compile(bytes);const actual=WebAssembly.Module.exports(mod).filter(x=>x.kind==='function').map(x=>x.name).sort();const expected=Object.values(manifest.functions).map(x=>x.export).sort();if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error('private instance exported');const{instantiatePackage}=await import(pathToFileURL(process.argv[1]));let output='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>output+=t});if(runtime.call('answer')!==42n)throw Error('wrong generic result');runtime.call('main');process.stdout.write(output);runtime.dispose();";
    let run = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .arg(loader)
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(run.stdout, b"42\n");
}

#[test]
fn specialized_kir_provenance_requires_its_profile_declared_bound_and_private_mask() {
    let checked = khan::compile("word instance [-- i64]{1}").unwrap();
    let mut raw = khan::kir::lower(&checked).unwrap().into_program();
    raw.profile = LanguageProfile::AnnotatedGenericsExperiment0;
    raw.source_interfaces.insert(
        "instance".into(),
        khan::kir::SourceInterface {
            signature_origin: khan::ast::SignatureOrigin::Specialized,
            declared_effects: Some(khan::effects::EffectSet::empty()),
            export_allowed: false,
        },
    );
    let valid = khan::kir::verify(raw.clone(), &Default::default()).unwrap();
    assert!(!valid.export_eligible("instance"));
    let folded = khan::kir::fold_constants(&valid).unwrap();
    assert_eq!(
        folded.program().profile,
        LanguageProfile::AnnotatedGenericsExperiment0
    );
    assert!(!folded.export_eligible("instance"));
    let mut changed_origin = raw.clone();
    changed_origin
        .source_interfaces
        .get_mut("instance")
        .unwrap()
        .signature_origin = khan::ast::SignatureOrigin::Explicit;
    let still_private = khan::kir::verify(changed_origin, &Default::default()).unwrap();
    assert!(!still_private.export_eligible("instance"));
    assert_eq!(
        khan::c_abi::generate_verified(
            &still_private,
            &[khan::c_abi::Export {
                function: "instance".into(),
                symbol: "external_instance".into()
            }]
        )
        .unwrap_err()
        .code,
        "F006"
    );
    let mut wrong_profile = raw.clone();
    wrong_profile.profile = LanguageProfile::RowEffectsExperiment0;
    assert_eq!(
        khan::kir::verify(wrong_profile, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
    let mut no_bound = raw.clone();
    no_bound
        .source_interfaces
        .get_mut("instance")
        .unwrap()
        .declared_effects = None;
    assert_eq!(
        khan::kir::verify(no_bound, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
    let mut public = raw;
    public
        .source_interfaces
        .get_mut("instance")
        .unwrap()
        .export_allowed = true;
    assert_eq!(
        khan::kir::verify(public, &Default::default())
            .unwrap_err()
            .code,
        "K001"
    );
}

#[test]
fn raw_ground_checker_cannot_send_a_generic_call_to_execution_or_lowering() {
    let mut source = khan::compile("fn ordinary(){}").unwrap().into_program();
    source.functions[0].body.push(khan::ast::Node {
        kind: khan::ast::NodeKind::GenericCall {
            callee: "unelaborated".into(),
            type_arguments: vec![khan::ast::TypeExpr::Ground(khan::ast::Type::I64)],
        },
        span: khan::Span::new(0, 1),
    });
    for profile in [
        LanguageProfile::Legacy,
        LanguageProfile::RowEffectsExperiment0,
        LanguageProfile::AnnotatedGenericsExperiment0,
    ] {
        assert_eq!(
            khan::check::check_with_profile(source.clone(), &Limits::default(), profile)
                .unwrap_err()
                .code,
            "G901"
        );
    }
}
