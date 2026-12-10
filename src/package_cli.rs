//! Local package front door. Inputs, target, and lock authority are explicit.
use super::*;
use khan::{
    modules::{CheckedPackage, ModuleDiagnostic, ModuleLimits},
    package::{BuildIdentity, PackageLimits, PackageSnapshot, TargetProfile},
};
use std::collections::BTreeMap;

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute() {
        Ok(path.into())
    } else {
        Ok(env::current_dir().map_err(|e| e.to_string())?.join(path))
    }
}
fn target(name: &str) -> Result<TargetProfile, String> {
    match name {
        "reference" => Ok(TargetProfile::Reference),
        "native-llvm" => Ok(TargetProfile::NativeLlvm),
        "native-mlir" => Ok(TargetProfile::NativeMlir),
        "wasm32-web" => Ok(TargetProfile::Wasm),
        "wasm32-local-shared-v1" => Ok(TargetProfile::WasmSharedLocal),
        "wasm32-atomic-shared-v1" => Ok(TargetProfile::WasmSharedAtomic),
        "checked-jit" => Ok(TargetProfile::CheckedJit),
        _ => Err(
            "P201: package target requires reference, native-llvm, native-mlir, wasm32-web, wasm32-local-shared-v1, wasm32-atomic-shared-v1 or checked-jit"
                .into(),
        ),
    }
}
pub(super) fn compiler_identity() -> Result<String, String> {
    let path = env::current_exe().map_err(|e| e.to_string())?;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("P201: compiler must be a regular executable".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(268_435_457)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 268_435_456 {
        return Err("P200: compiler identity byte limit".into());
    }
    Ok(khan::digest::sha256_hex(&bytes))
}
fn artifact_bytes(path: &Path) -> Result<Vec<u8>, String> {
    if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err("P205: staged artifact must be a regular file".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("P205: staged artifact must be a regular file".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(67_108_865)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 67_108_864 {
        return Err("P200: staged artifact byte budget exceeded".into());
    }
    Ok(bytes)
}
fn describe(snapshot: &PackageSnapshot, error: ModuleDiagnostic) -> String {
    if let Some(id) = &error.source_id
        && let Some(file) = snapshot.files().iter().find(|f| f.relative_path() == id)
    {
        return render(
            &file.path().display().to_string(),
            file.text(),
            &error.diagnostic,
        );
    }
    error.to_string()
}
fn public_functions(package: &CheckedPackage, legacy: bool) -> BTreeMap<String, String> {
    if legacy {
        return package
            .program()
            .signatures()
            .keys()
            .map(|n| (n.clone(), n.clone()))
            .collect();
    }
    package
        .symbols()
        .iter()
        .filter(|s| s.source_id == package.root() && !s.foreign && (s.public || s.name == "main"))
        .filter(|s| {
            package
                .program()
                .signatures()
                .contains_key(&s.internal_name)
        })
        .map(|s| (s.name.clone(), s.internal_name.clone()))
        .collect()
}
/// Root visibility is checked separately from ABI eligibility. A descriptor or
/// an imported function can never broaden this explicit source export surface.
fn data_wasm_exports(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    eligible: &BTreeMap<String, String>,
    requested: &[(String, String)],
) -> Result<BTreeMap<String, String>, String> {
    if requested.is_empty() {
        return Ok(eligible
            .iter()
            .filter(|(_, internal)| {
                kir.export_eligible(internal)
                    && program.signatures().get(*internal).is_some_and(|sig| {
                        sig.outputs.len() <= 1
                            && sig
                                .inputs
                                .iter()
                                .chain(&sig.outputs)
                                .all(|ty| ty.is_scalar())
                    })
            })
            .map(|(name, internal)| (name.clone(), internal.clone()))
            .collect());
    }
    let mut selected = BTreeMap::new();
    let mut physical = std::collections::BTreeSet::new();
    for (function, public_name) in requested {
        let internal = eligible
            .get(function)
            .ok_or("P203: Wasm export is not root-public")?;
        if public_name.is_empty()
            || public_name.len() > 256
            || !public_name.as_bytes()[0].is_ascii_alphabetic() && public_name.as_bytes()[0] != b'_'
            || !public_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        {
            return Err("B008: Wasm public names require 1..256 ASCII identifier bytes".into());
        }
        if selected
            .insert(public_name.clone(), internal.clone())
            .is_some()
        {
            return Err("B008: duplicate Wasm public export name".into());
        }
        if !physical.insert(internal) {
            return Err("B008: duplicate Wasm physical export mapping".into());
        }
    }
    Ok(selected)
}
fn input_error(snapshot: &PackageSnapshot, package: &CheckedPackage, d: Diagnostic) -> String {
    describe(snapshot, package.locate(&d))
}
struct PackageOptions<'a> {
    directory: &'a Path,
    workspace: Option<&'a Path>,
    lock: Option<&'a Path>,
    output: Option<&'a Path>,
    selected_target: Option<TargetProfile>,
    language_profile: Option<khan::check::LanguageProfile>,
    experimental: bool,
    emit: Option<&'a str>,
    inspect: Option<&'a str>,
    function: &'a str,
    values: Vec<Value>,
    limits: RunLimits,
    exports: Vec<(String, String)>,
    diagnostics: bool,
    rederive: Option<&'a Path>,
    verifier: Option<&'a Path>,
}

fn capture_options<'a>(action: &str, args: &'a [String]) -> Result<PackageOptions<'a>, String> {
    let mut options = PackageOptions {
        directory: Path::new(
            args.first()
                .ok_or("package command requires a package directory")?,
        ),
        workspace: None,
        lock: None,
        output: None,
        selected_target: None,
        language_profile: None,
        experimental: false,
        emit: None,
        inspect: None,
        function: "main",
        values: Vec::new(),
        limits: if action == "const" {
            khan::const_eval::ConstantLimits::default().execution
        } else {
            RunLimits::default()
        },
        exports: Vec::new(),
        diagnostics: false,
        rederive: None,
        verifier: None,
    };
    let mut i = 1;
    while i < args.len() {
        let value = |offset: usize| args.get(offset).ok_or("missing package option value");
        match args[i].as_str() {
            "--diagnostics" if action == "check" => {
                if options.diagnostics {
                    return Err("duplicate --diagnostics".into());
                }
                options.diagnostics = true;
            }
            "--workspace" => {
                i += 1;
                if options.workspace.is_some() {
                    return Err("duplicate --workspace".into());
                }
                options.workspace = Some(Path::new(value(i)?));
            }
            "--locked" => {
                i += 1;
                if options.lock.is_some() {
                    return Err("duplicate --locked".into());
                }
                options.lock = Some(Path::new(value(i)?));
            }
            "--rederive" => {
                i += 1;
                if options.rederive.is_some() {
                    return Err("duplicate --rederive".into());
                }
                options.rederive = Some(Path::new(value(i)?));
            }
            "--rederive-verifier" => {
                i += 1;
                if options.verifier.is_some() {
                    return Err("duplicate --rederive-verifier".into());
                }
                options.verifier = Some(Path::new(value(i)?));
            }
            "--target" => {
                i += 1;
                options.selected_target = Some(target(value(i)?)?);
            }
            "--language-profile" => {
                i += 1;
                if options.language_profile.is_some() {
                    return Err("duplicate --language-profile".into());
                }
                options.language_profile = Some(parse_language_profile(value(i)?)?);
            }
            "-o" | "--output" if action == "lock" || action == "build" => {
                i += 1;
                options.output = Some(Path::new(value(i)?));
            }
            "--experimental-llvm" if action == "build" => options.experimental = true,
            "--emit" if action == "build" => {
                i += 1;
                options.emit = Some(value(i)?);
            }
            "--export" if action == "build" => {
                i += 1;
                let (name, symbol) = value(i)?
                    .split_once('=')
                    .ok_or("--export requires function=C-symbol")?;
                options.exports.push((name.to_owned(), symbol.to_owned()));
            }
            "--hir" | "--kir" | "--mlir" | "--llvm" if action == "inspect" => {
                options.inspect = Some(&args[i]);
            }
            "--function" if action == "run" || action == "const" => {
                i += 1;
                options.function = value(i)?;
            }
            "--arg" if action == "run" || action == "const" => {
                i += 1;
                options.values.push(scalar(value(i)?)?);
            }
            "--steps" if action == "run" || action == "const" => {
                i += 1;
                options.limits.max_steps = value(i)?
                    .parse()
                    .map_err(|_| "--steps requires nonnegative integer")?;
            }
            "--link-c" => return Err("P201: extra foreign C translation units are outside the closed package build-input profile".into()),
            _ => return Err(format!("unknown package option {}", args[i])),
        }
        i += 1;
    }
    Ok(options)
}

fn command_target(action: &str, options: &PackageOptions<'_>) -> Result<TargetProfile, String> {
    let expected = match action {
        "lock" | "check" => options.selected_target.unwrap_or(TargetProfile::Reference),
        "run" | "const" => {
            if options
                .selected_target
                .is_some_and(|t| t != TargetProfile::Reference)
            {
                return Err("P201: reference execution needs reference lock target".into());
            }
            TargetProfile::Reference
        }
        "inspect" => options.selected_target.unwrap_or(TargetProfile::Reference),
        "build" => options.selected_target.unwrap_or(
            if options.experimental
                || matches!(
                    options.emit,
                    Some("llvm" | "c-header" | "c-llvm" | "c-imports")
                )
            {
                TargetProfile::NativeLlvm
            } else {
                TargetProfile::NativeMlir
            },
        ),
        _ => return Err("unsupported package command".into()),
    };
    if options.experimental && expected != TargetProfile::NativeLlvm {
        return Err("P201: --experimental-llvm requires native-llvm target".into());
    }
    if action == "build" {
        validate_build_target(expected, options)?;
    }
    Ok(expected)
}

fn validate_build_target(
    expected: TargetProfile,
    options: &PackageOptions<'_>,
) -> Result<(), String> {
    if expected == TargetProfile::Reference {
        return Err("P201: reference lock cannot authorize an artifact build".into());
    }
    if !options.exports.is_empty()
        && !expected.is_wasm()
        && !matches!(options.emit, Some("c-header" | "c-llvm"))
    {
        return Err("--export requires explicit C header or LLVM wrapper emission".into());
    }
    if let Some(kind) = options.emit {
        let required = match kind {
            "llvm" | "abi" if expected.is_shared_wasm() => expected,
            "llvm" | "c-header" | "c-llvm" | "c-imports" => TargetProfile::NativeLlvm,
            "mlir" => TargetProfile::NativeMlir,
            _ => return Err("unsupported package emission".into()),
        };
        if expected != required {
            return Err("P201: emission does not match the declared lock target".into());
        }
    }
    Ok(())
}

fn admit_profile(
    action: &str,
    options: &PackageOptions<'_>,
    expected: TargetProfile,
    snapshot: &PackageSnapshot,
) -> Result<(), String> {
    if options
        .language_profile
        .is_some_and(|profile| profile != snapshot.language_profile())
    {
        return Err(
            "P104: requested language profile differs from the anchored package manifest".into(),
        );
    }
    if expected.is_shared_wasm() && !snapshot.language_profile().is_shared() {
        return Err("P104: shared Wasm targets require shared-ownership-experiment-0".into());
    }
    if snapshot.language_profile().is_shared() {
        if expected == TargetProfile::Wasm {
            return Err("P104: shared source packages grant no serialized Wasm authority".into());
        }
        if action == "const"
            || (!options.exports.is_empty() && !expected.is_shared_wasm())
            || matches!(options.emit, Some("c-header" | "c-llvm" | "c-imports"))
        {
            return Err("P104: shared source packages grant no constant, public C or foreign interface authority".into());
        }
        if expected == TargetProfile::CheckedJit && !matches!(action, "lock" | "check") {
            return Err("P104: checked-JIT package target prepares source authority only; invoke through the checked scalar JIT API".into());
        }
    }
    if snapshot.language_profile().is_text_bytes()
        && matches!(action, "run" | "const")
        && options.limits.max_steps > RunLimits::default().max_steps
    {
        return Err(
            "P104: requested Text package steps exceed its pinned reference runtime ceiling".into(),
        );
    }
    Ok(())
}

fn prepare_snapshot(
    action: &str,
    options: &PackageOptions<'_>,
    expected: TargetProfile,
    workspace: &Path,
    directory: &Path,
) -> Result<(PackageSnapshot, Option<CheckedPackage>), String> {
    let identity =
        BuildIdentity::new(&compiler_identity()?, expected).map_err(|d| d.to_string())?;
    let mut snapshot =
        khan::package::resolve(workspace, directory, &identity, &PackageLimits::default())
            .map_err(|d| d.to_string())?;
    admit_profile(action, options, expected, &snapshot)?;
    // Data artifact authority derives from the captured checked graph once,
    // before its lock is written or compared; execution reuses this result.
    // Diagnostic analysis retains its separate invalid-source front door.
    if action == "lock" && snapshot.language_profile().is_data() {
        snapshot
            .prepare_lock_contract(&ModuleLimits {
                language_profile: snapshot.language_profile(),
                ..ModuleLimits::default()
            })
            .map_err(|d| describe(&snapshot, d))?;
    }
    let prepared =
        if snapshot.language_profile().is_data() && !options.diagnostics && action != "lock" {
            Some(
                snapshot
                    .prepare_contract(&ModuleLimits {
                        language_profile: snapshot.language_profile(),
                        ..ModuleLimits::default()
                    })
                    .map_err(|d| describe(&snapshot, d))?,
            )
        } else {
            None
        };
    Ok((snapshot, prepared))
}

fn write_lock(
    snapshot: &PackageSnapshot,
    directory: &Path,
    options: &PackageOptions<'_>,
    expected: TargetProfile,
) -> Result<(), String> {
    if options.lock.is_some() {
        return Err("lock generation cannot use --locked".into());
    }
    let out = match options.output {
        Some(output) => absolute(output)?,
        None => absolute(&directory.join("Khan.lock"))?,
    };
    snapshot
        .write_new(&out, snapshot.lock_bytes())
        .map_err(|d| d.to_string())?;
    println!("locked {} ({})", out.display(), expected.name());
    for module in snapshot.derived_modules() {
        println!(
            "bound macro-derived module {} bundle {} generator {} isolation {} granted inputs {}",
            module.module,
            module.bundle_sha256,
            module.generator,
            module.isolation,
            module.inputs.len()
        );
    }
    Ok(())
}

/// Opt-in independent rederivation of every macro-derived module: the pinned
/// reviewed worker re-runs each captured request in its own sandbox and the
/// package is admitted only if the captured bundle is byte-identical.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn rederive(
    snapshot: &PackageSnapshot,
    review_path: &Path,
    verifier_path: Option<&Path>,
) -> Result<(), String> {
    use khan::macros::{
        Execution,
        host::{BundleBytes, IsolatedExpander, SandboxLimits},
    };
    let (bwrap, worker, review_compiler) =
        macro_cli::parse_review(&read_text(review_path, 65_536)?)?;
    let expander = IsolatedExpander::new(bwrap, worker, SandboxLimits::default())
        .map_err(|e| e.to_string())?;
    let verifier = verifier_path
        .map(|path| {
            let (bwrap, worker, compiler) = macro_cli::parse_review(&read_text(path, 65_536)?)?;
            let expander = IsolatedExpander::new(bwrap, worker, SandboxLimits::default())
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((expander, compiler))
        })
        .transpose()?;
    let mut count = 0usize;
    for module in snapshot.derived_modules() {
        count += 1;
        for compiler in std::iter::once(&review_compiler).chain(verifier.iter().map(|v| &v.1)) {
            if *compiler != module.compiler_sha256 {
                return Err(format!(
                    "MX602: a reviewed identity is for another compiler than generated module {}",
                    module.module
                ));
            }
        }
        let evidence = snapshot
            .derived_evidence(module)
            .map_err(|d| d.to_string())?;
        let bundle = BundleBytes {
            request: evidence.request,
            expanded: evidence.expanded,
            span_map: evidence.span_map,
            manifest: evidence.manifest,
        };
        let (fresh, second) = match &verifier {
            Some((verifier, _)) => expander
                .rederive_bundle_cross_checked(verifier, bundle)
                .map(|(first, second)| (first, Some(second))),
            None => expander.rederive_bundle(bundle).map(|first| (first, None)),
        }
        .map_err(|e| format!("generated module {}: {e}", module.module))?;
        let Execution::Sandbox(observed) = &fresh.manifest().execution else {
            return Err("MX622: rederivation did not run in the sandbox".into());
        };
        for (what, granted, seen) in [
            ("worker", &module.worker_sha256, &observed.worker_sha256),
            ("bwrap", &module.bwrap_sha256, &observed.bwrap_sha256),
        ] {
            if granted.as_ref().is_some_and(|granted| granted != seen) {
                return Err(format!(
                    "P208: generated module {} rederived with a {what} other than the granted pin",
                    module.module
                ));
            }
        }
        let verified = match second.as_ref().map(|s| &s.manifest().execution) {
            Some(Execution::Sandbox(other)) => {
                format!(
                    ", agreed by separately built worker {}",
                    other.worker_sha256
                )
            }
            _ => String::new(),
        };
        println!(
            "rederived macro-derived module {} byte-identical (bundle {}{verified})",
            module.module, module.bundle_sha256
        );
    }
    if count == 0 {
        return Err("P201: --rederive given but the package has no macro-derived module".into());
    }
    Ok(())
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn rederive(_: &PackageSnapshot, _: &Path, _: Option<&Path>) -> Result<(), String> {
    Err("MX601: macro rederivation requires Linux/glibc; no unconfined fallback".into())
}

fn report_diagnostics(snapshot: &mut PackageSnapshot, lock_path: &Path) -> Result<(), String> {
    let module_limits = ModuleLimits {
        language_profile: snapshot.language_profile(),
        allow_legacy_root: snapshot.is_legacy(),
        ..Default::default()
    };
    let bytes = snapshot
        .files()
        .iter()
        .try_fold(0usize, |sum, file| sum.checked_add(file.text().len()));
    if bytes.is_none_or(|n| n > module_limits.max_total_source_bytes) {
        return Err("R900: package diagnostic source copy allowance exhausted".into());
    }
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    let report = if snapshot.language_profile().is_data() {
        let root_id = snapshot.root_source_id().to_owned();
        let sources = snapshot.module_sources();
        let report = khan::diagnostics::analyze_package_with_checker(
            &root_id,
            &sources,
            &module_limits,
            &Default::default(),
            || snapshot.prepare_contract(&module_limits).map(|_| ()),
        );
        // Semantic preparation derives the expected exact ABI. No report
        // output precedes anchored lock/content validation.
        snapshot.load_lock(lock_path).map_err(|d| d.to_string())?;
        report
    } else {
        khan::diagnostics::analyze_package(
            snapshot.root_source_id(),
            &snapshot.module_sources(),
            &module_limits,
            &Default::default(),
        )
    };
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    let sources=report.sources.iter().map(|source|serde_json::json!({"source_id":source.source_id,"semantic_checked":source.report.semantic_checked,"truncated":source.report.truncated,"work":source.report.work,"diagnostics":report_entries(&source.report)})).collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::json!({"schema_version":1,"kind":"khan-package-diagnostic-report","span_encoding":"utf-8-bytes","semantic_checked":report.semantic_checked,"truncated":report.truncated,"work":report.work,"diagnostics":report.diagnostics.iter().map(report_entry).collect::<Vec<_>>(),"sources":sources})
    );
    if report.has_errors() {
        Err("CHECK_FAILED: package has diagnostics".into())
    } else {
        Ok(())
    }
}

struct CheckedCommand<'a> {
    snapshot: &'a PackageSnapshot,
    package: &'a CheckedPackage,
    eligible: &'a BTreeMap<String, String>,
}

impl CheckedCommand<'_> {
    fn diagnostic(&self, diagnostic: Diagnostic) -> String {
        input_error(self.snapshot, self.package, diagnostic)
    }
}

fn run_package(
    command: &CheckedCommand<'_>,
    action: &str,
    options: PackageOptions<'_>,
) -> Result<(), String> {
    let internal = command
        .eligible
        .get(options.function)
        .ok_or("P203: function is not in the root package public surface")?;
    command
        .snapshot
        .verify_unchanged()
        .map_err(|d| d.to_string())?;
    if action == "const" {
        let result = khan::const_eval::evaluate(
            command.package.program(),
            internal,
            options.values,
            &khan::const_eval::ConstantLimits {
                execution: options.limits,
                ..Default::default()
            },
        )
        .map_err(|d| command.diagnostic(d))?;
        for value in result.values {
            println!("{value}");
        }
    } else {
        execute_with_writer(
            command.package.program(),
            internal,
            options.values,
            &options.limits,
            &mut io::stdout(),
        )
        .map_err(|d| command.diagnostic(d))?;
    }
    Ok(())
}

fn inspect_package(
    command: &CheckedCommand<'_>,
    inspect: Option<&str>,
    expected: TargetProfile,
) -> Result<(), String> {
    let snapshot = command.snapshot;
    let package = command.package;
    let program = package.program();
    let diagnostic = |d| command.diagnostic(d);
    if snapshot.language_profile().is_shared()
        && inspect == Some("--mlir")
        && snapshot.target() != TargetProfile::NativeMlir
    {
        return Err(
            "P104: shared MLIR inspection requires its exact native target contract".into(),
        );
    }
    if snapshot.language_profile().is_text_bytes()
        && inspect == Some("--llvm")
        && snapshot.target() != TargetProfile::NativeLlvm
        && !snapshot.target().is_shared_wasm()
    {
        return Err(
            "P104: Text package LLVM inspection requires its exact native target contract".into(),
        );
    }
    let kir = khan::kir::lower(program).map_err(diagnostic)?;
    let text = match inspect {
        Some("--hir") => format!("{:#?}", program.program()),
        Some("--kir") => format!("{:#?}", kir.program()),
        Some("--llvm") if expected.is_shared_wasm() => {
            khan::wasm_shared::prepare_package(snapshot, package, &[])
                .map_err(diagnostic)?
                .llvm_ir()
                .to_owned()
        }
        Some("--llvm") => khan::native::emit_verified_llvm(
            &kir,
            program.profile().is_shared().then_some(package.entry()),
        )
        .map_err(diagnostic)?,
        Some("--mlir") => khan::mlir::emit_with_entry(
            &kir,
            program.profile().is_shared().then_some(package.entry()),
        )
        .map_err(diagnostic)?,
        _ => return Err("inspect requires --hir, --kir, --mlir or --llvm".into()),
    };
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    println!("{text}");
    Ok(())
}

fn build_shared_wasm(
    command: &CheckedCommand<'_>,
    options: &PackageOptions<'_>,
    out: &Path,
) -> Result<(), String> {
    let snapshot = command.snapshot;
    let diagnostic = |d| command.diagnostic(d);
    wasm_export_selection(&options.exports)?;
    let artifact = khan::wasm_shared::prepare_package(snapshot, command.package, &options.exports)
        .map_err(diagnostic)?;
    match options.emit {
        Some("llvm") => {
            snapshot.verify_unchanged().map_err(|d| d.to_string())?;
            snapshot
                .write_new(out, artifact.llvm_ir().as_bytes())
                .map_err(|d| d.to_string())?;
        }
        Some("abi") => {
            let contract = artifact.contract_json().map_err(diagnostic)?;
            snapshot.verify_unchanged().map_err(|d| d.to_string())?;
            snapshot
                .write_new(out, contract.as_bytes())
                .map_err(|d| d.to_string())?;
        }
        None => {
            if out.extension().and_then(|x| x.to_str()) != Some("wasm") {
                return Err("Wasm output requires .wasm".into());
            }
            let manifest = out.with_extension("web.json");
            snapshot
                .protect_output(&manifest)
                .map_err(|d| d.to_string())?;
            protect_artifact_pair(out, &manifest)?;
            if manifest.symlink_metadata().is_ok() {
                return Err("P205: package manifest output already exists".into());
            }
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos();
            let work = BuildDirectory::create(
                out.parent()
                    .ok_or("output needs parent")?
                    .join(format!(".khan-package-{}-{nonce}", process::id())),
            )?;
            let staged = work
                .0
                .join(out.file_name().ok_or("Wasm output needs basename")?);
            artifact.write(&staged)?;
            let module = artifact_bytes(&staged)?;
            let metadata = artifact_bytes(&staged.with_extension("web.json"))?;
            snapshot.verify_unchanged().map_err(|d| d.to_string())?;
            snapshot
                .write_new(out, &module)
                .map_err(|d| d.to_string())?;
            snapshot
                .write_new(&manifest, &metadata)
                .map_err(|d| d.to_string())?;
        }
        Some(_) => return Err("shared Wasm supports --emit llvm or abi".into()),
    }
    Ok(())
}

fn validate_wasm_contract(
    command: &CheckedCommand<'_>,
    kir: &khan::kir::VerifiedProgram,
    contract: &str,
) -> Result<(), String> {
    let snapshot = command.snapshot;
    let program = command.package.program();
    if program.profile().is_data() {
        let actual: serde_json::Value =
            serde_json::from_str(contract).map_err(|_| "P104: malformed semantic Wasm contract")?;
        if actual["abi_version"].as_str()
            != Some(
                snapshot
                    .artifact_abi()
                    .ok_or("P104: missing Data artifact authority")?,
            )
        {
            return Err("P104: artifact ABI differs from prepared package contract".into());
        }
    }
    if program.profile().is_text_bytes() {
        let digest = if program.profile().is_returned_loans() {
            khan::native::returned_wasm_layout_sha256(kir)
        } else {
            khan::native::text_wasm_layout_sha256(kir)
        }
        .map_err(|d| command.diagnostic(d))?;
        let expected = format!("storage-type-layout\t{digest}\n");
        if !std::str::from_utf8(snapshot.lock_bytes())
            .map_err(|_| "P104: invalid prepared Text lock")?
            .contains(&expected)
        {
            return Err("P104: artifact type layout differs from prepared Text authority".into());
        }
    }
    Ok(())
}

fn build_serialized_wasm(
    command: &CheckedCommand<'_>,
    options: &PackageOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    out: &Path,
) -> Result<(), String> {
    let snapshot = command.snapshot;
    let program = command.package.program();
    let diagnostic = |d| command.diagnostic(d);
    if options.emit.is_some() {
        return Err("Wasm package build cannot combine --emit".into());
    }
    let records = program.profile().is_data();
    if !records && !options.exports.is_empty() {
        return Err("--export requires explicit C header or LLVM wrapper emission".into());
    }
    let data_exports;
    let selected = if records {
        data_exports = data_wasm_exports(program, kir, command.eligible, &options.exports)?;
        &data_exports
    } else {
        command.eligible
    };
    if out.extension().and_then(|x| x.to_str()) != Some("wasm") {
        return Err("Wasm output requires .wasm".into());
    }
    if program
        .program()
        .functions
        .iter()
        .any(|f| f.kind == khan::ast::FunctionKind::ExternC)
    {
        return Err("F004: Wasm packages reject foreign declarations".into());
    }
    khan::kir::reject_foreign_calls(kir, None, "Wasm").map_err(diagnostic)?;
    let manifest = out.with_extension("web.json");
    snapshot
        .protect_output(&manifest)
        .map_err(|d| d.to_string())?;
    if manifest.exists() {
        return Err("P205: package manifest output already exists".into());
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work = BuildDirectory::create(
        out.parent()
            .ok_or("output needs parent")?
            .join(format!(".khan-package-{}-{nonce}", process::id())),
    )?;
    let leaf = out
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Wasm basename must be UTF8")?;
    if leaf.is_empty()
        || !leaf
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("unsafe Wasm basename".into());
    }
    let staged = work.0.join(leaf);
    let contract = wasm_contract_selected(program, kir, Some(selected))?;
    validate_wasm_contract(command, kir, &contract)?;
    if records {
        wasm_manifest_text(leaf, &"0".repeat(64), &contract)?;
    }
    let symbols = selected
        .values()
        .map(|name| {
            if program.profile().is_text_bytes() || khan::native::uses_partial_storage(kir) {
                khan::native::partial_wasm_export_symbol(name)
            } else {
                format!(
                    "khan_{}",
                    name.bytes().map(|b| format!("{b:02x}")).collect::<String>()
                )
            }
        })
        .collect::<Vec<_>>();
    wasm_build_selected(
        &super::wasm_llvm_selected(program, kir, Some(selected))?,
        &contract,
        &staged,
        Some(&symbols),
        khan::wasm_features::FeatureSet::Mvp,
    )?;
    let metadata = wasm_manifest_selected(&staged, &contract)?;
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    snapshot
        .write_new(out, &artifact_bytes(&staged)?)
        .map_err(|d| d.to_string())?;
    snapshot
        .write_new(&manifest, metadata.as_bytes())
        .map_err(|d| d.to_string())?;
    Ok(())
}

fn emit_package(
    command: &CheckedCommand<'_>,
    exports: &[(String, String)],
    kir: &khan::kir::VerifiedProgram,
    kind: &str,
    out: &Path,
) -> Result<(), String> {
    let package = command.package;
    let program = package.program();
    let diagnostic = |d| command.diagnostic(d);
    let data = match kind {
        "llvm" => khan::native::emit_verified_llvm(
            kir,
            program.profile().is_shared().then_some(package.entry()),
        )
        .map_err(diagnostic)?,
        "mlir" => khan::mlir::emit_with_entry(
            kir,
            program.profile().is_shared().then_some(package.entry()),
        )
        .map_err(diagnostic)?,
        "c-imports" => khan::c_abi::imports_header(kir).map_err(diagnostic)?,
        "c-header" | "c-llvm" => {
            let selected = exports
                .iter()
                .map(|(name, symbol)| {
                    command
                        .eligible
                        .get(name)
                        .map(|internal| (internal.clone(), symbol.clone()))
                        .ok_or("P203: C export is not root-public")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let requested = selected
                .iter()
                .map(|(function, symbol)| khan::c_abi::Export {
                    function: function.clone(),
                    symbol: symbol.clone(),
                })
                .collect::<Vec<_>>();
            let artifact = khan::c_abi::generate(program, &requested).map_err(diagnostic)?;
            if kind == "c-header" {
                artifact.header().to_owned()
            } else {
                artifact.llvm_ir().to_owned()
            }
        }
        _ => return Err("unsupported package emission".into()),
    };
    command
        .snapshot
        .write_new(out, data.as_bytes())
        .map_err(|d| d.to_string())?;
    Ok(())
}

fn build_native_executable(
    command: &CheckedCommand<'_>,
    exports: &[(String, String)],
    kir: &khan::kir::VerifiedProgram,
    expected: TargetProfile,
    out: &Path,
) -> Result<(), String> {
    let snapshot = command.snapshot;
    let package = command.package;
    let program = package.program();
    let diagnostic = |d| command.diagnostic(d);
    if !exports.is_empty() {
        return Err("--export requires C emission".into());
    }
    let ir = if expected == TargetProfile::NativeLlvm {
        khan::native::emit_verified_llvm(kir, Some(package.entry())).map_err(diagnostic)?
    } else if expected == TargetProfile::NativeMlir {
        let mlir = khan::mlir::emit_with_entry(kir, Some(package.entry())).map_err(diagnostic)?;
        khan::mlir::Driver::local()
            .validate_and_translate(&mlir)
            .map_err(diagnostic)?
    } else {
        return Err("P201: executable build needs native or Wasm lock target".into());
    };
    let imports = if program.profile().is_data()
        && !program
            .program()
            .functions
            .iter()
            .any(|f| f.kind == khan::ast::FunctionKind::ExternC)
        && khan::kir::foreign_prototypes(kir).is_empty()
    {
        String::new()
    } else {
        khan::c_abi::imports_header(kir).map_err(diagnostic)?
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work = BuildDirectory::create(
        out.parent()
            .ok_or("output needs parent")?
            .join(format!(".khan-package-{}-{nonce}", process::id())),
    )?;
    let staged = work.0.join("program");
    native_build(&ir, &staged, &[], &imports, None, None)?;
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    snapshot
        .write_new_executable(out, &artifact_bytes(&staged)?)
        .map_err(|d| d.to_string())?;
    Ok(())
}

fn build_package(
    command: &CheckedCommand<'_>,
    options: &PackageOptions<'_>,
    expected: TargetProfile,
) -> Result<(), String> {
    let out = absolute(
        options
            .output
            .ok_or("package build requires -o <new-output>")?,
    )?;
    command
        .snapshot
        .protect_output(&out)
        .map_err(|d| d.to_string())?;
    if out.exists() {
        return Err("P205: package output already exists; use a new artifact path".into());
    }
    if expected.is_shared_wasm() {
        build_shared_wasm(command, options, &out)?;
    } else {
        let kir = khan::kir::lower(command.package.program()).map_err(|d| command.diagnostic(d))?;
        if expected == TargetProfile::Wasm {
            build_serialized_wasm(command, options, &kir, &out)?;
        } else if let Some(kind) = options.emit {
            emit_package(command, &options.exports, &kir, kind, &out)?;
        } else {
            build_native_executable(command, &options.exports, &kir, expected, &out)?;
        }
    }
    println!("built {} (locked package, experimental)", out.display());
    Ok(())
}

pub(super) fn command(action: &str, args: &[String]) -> Result<(), String> {
    let options = capture_options(action, args)?;
    let workspace = absolute(
        options
            .workspace
            .ok_or("P201: package commands require --workspace <explicit-root>")?,
    )?;
    let directory = absolute(options.directory)?;
    let expected = command_target(action, &options)?;
    let (mut snapshot, prepared) =
        prepare_snapshot(action, &options, expected, &workspace, &directory)?;
    if options.verifier.is_some() && options.rederive.is_none() {
        return Err("P201: --rederive-verifier requires --rederive".into());
    }
    if let Some(review) = options.rederive {
        rederive(&snapshot, review, options.verifier)?;
    }
    if action == "lock" {
        return write_lock(&snapshot, &directory, &options, expected);
    }
    let lock_path = absolute(
        options
            .lock
            .ok_or("P201: package commands require --locked <lock-file>")?,
    )?;
    if !options.diagnostics || !snapshot.language_profile().is_data() {
        snapshot.load_lock(&lock_path).map_err(|d| d.to_string())?;
    }
    if options.diagnostics {
        return report_diagnostics(&mut snapshot, &lock_path);
    }
    let package = match prepared {
        Some(package) => package,
        None => snapshot
            .compile(&ModuleLimits {
                language_profile: snapshot.language_profile(),
                ..ModuleLimits::default()
            })
            .map_err(|d| describe(&snapshot, d))?,
    };
    let eligible = public_functions(&package, snapshot.is_legacy());
    let checked = CheckedCommand {
        snapshot: &snapshot,
        package: &package,
        eligible: &eligible,
    };
    match action {
        "check" => {
            snapshot.verify_unchanged().map_err(|d| d.to_string())?;
            println!(
                "checked package {} ({} sources)",
                snapshot.cache_key(),
                package.sources().len()
            );
        }
        "run" | "const" => run_package(&checked, action, options)?,
        "inspect" => inspect_package(&checked, options.inspect, expected)?,
        "build" => build_package(&checked, &options, expected)?,
        _ => unreachable!(),
    }
    snapshot.verify_unchanged().map_err(|d| d.to_string())?;
    Ok(())
}
