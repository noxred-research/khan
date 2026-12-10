use khan::{
    eval::{RunLimits, Value, execute_with_writer},
    native::emit_llvm,
    source::{Diagnostic, Limits},
};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{self, Command},
    time::{SystemTime, UNIX_EPOCH},
};
mod cross_target;
mod macro_cli;
mod package_cli;
fn main() {
    if let Err(message) = command() {
        eprintln!("{message}");
        process::exit(1);
    }
}
fn usage() -> &'static str {
    concat!(
        "Khan local experimental toolchain\n  khan new <directory> [--name <private-name>]\n  khan fmt <file.kh> [--check]\n  khan test <file.kh> --expect <stdout.txt>\n  khan test <file.md> --doc\n  khan lock <package-dir> --workspace <root> [--target reference|native-llvm|native-mlir|wasm32-web] [-o <new-lock>]\n  khan check|run|const|inspect|build <package-dir> --workspace <root> --locked <lock> [options]\n  khan check <file.kh> [--diagnostics]\n  khan run <file.kh> [--function <name>] [--arg <typed scalar>] [--steps <N>]\n  khan const <file.kh> [--function <name>] [--arg <typed scalar>] [--steps <N>]\n  khan inspect <file.kh> --hir|--kir|--mlir|--llvm\n  khan build <file.kh> --emit llvm|mlir -o <file>\n  khan build <file.kh> --emit c-header|c-llvm|c-manifest --export <function>=<C-symbol> -o <file>\n  khan build <file.kh> --emit c-imports -o <header.h>\n  khan build <file.kh> -o <executable>\n  khan build <file.kh> --experimental-llvm [--link-c <foreign.c> ...] -o <executable>\n  khan build <file.kh> --target wasm32-web -o <module.wasm>\n  khan build <kernel.kh> --target webgpu-wgsl -o <shader.wgsl> [--workgroup-size <N>] [--debug-source-map <private-path>]\n  khan build <kernel.kh> --target nvptx64 --gpu-arch sm_70|sm_80|sm_90|sm_120 -o <module.ptx> [--workgroup-size <N>] [--emit ptx|llvm|cubin]; tile matmul sources (a b c gpu.tensor.matmul[.relu]) use one fixed 64-lane image and accept only --workgroup-size 64\n  khan repl [--steps <N>] [--language-profile <profile>] [--execution reference|experimental-llvm-orc] [--jit-cache <absolute-private-directory>]\n  khan lsp --stdio [--language-profile <profile>]\n  khan doctor\nStandalone check/run/const/inspect/build accept --language-profile legacy|row-effects-experiment-0|annotated-generics-experiment-0|data-types-experiment-0|text-bytes-experiment-0|text-views-experiment-0|text-views-variants-experiment-0|active-variants-reference-v1|text-variants-experiment-0. Text/Bytes use explicit experimental reference, native LLVM and standalone Wasm contracts. Original combined/view artifact routes remain closed. Standalone --native-contract lexical-octets-native-v1 selects the private native view/sum contract with optional --native-view-heap-bytes, --native-view-owners, --native-view-controls and --native-view-work ceilings. Package/default-Wasm/C/JIT/MLIR view routes remain closed. Package --language-profile asserts the manifest-bound profile; it cannot override it.\nAll package metadata disables publication. MLIR native builds require actual MLIR tools; LLVM bypass is an explicit local experiment.",
        "\nPrivate native debug: khan build <file.kh> --experimental-llvm --native-debug scalar-dwarf-native-v1 [--emit llvm] -o <new-private-output>. Standalone Legacy scalar-only; executable Clang -O0 -g, no resources/packages/modules/C/views/Wasm/GPU/JIT/MLIR or DAP grant.",
        "\nExperimental reference-evaluator debug adapter: khan dap --stdio --language-profile legacy|row-effects-experiment-0|annotated-generics-experiment-0 --source-root <absolute-dir>. Source-line breakpoints, stepping, stack and variables over DAP; no attach, evaluate, native, JIT, Wasm or GPU authority.",
        "\nPrivate lexical Wasm: khan build <file.kh> --target wasm32-web --wasm-contract lexical-octets-wasm-v1 --language-profile text-views-experiment-0|text-views-variants-experiment-0 -o <output> [--emit llvm]. Optional --wasm-view-heap-bytes, --wasm-view-owners, --wasm-view-controls and --wasm-view-work ceilings. Separate schema6; no package/module/C/JIT/GPU grant.",
        "\nExperimental AMD artifacts: khan build <kernel.kh> --target amdgpu --gpu-arch gfx900|gfx90a|gfx942|gfx1030|gfx1100|gfx1201 -o <new-module.hsaco> [--workgroup-size <N>] [--emit llvm]. LLVM output requires .ll. Produces private new-only reflection and receipts; runtime execution requires a separately admitted HIP profile.",
        "\nNative CUDA images: khan build <kernel.kh> --target nvptx64 --gpu-arch sm_70|sm_80|sm_90|sm_120 --emit cubin -o <new-module.cubin>. Uses pinned ptxas; native-only runtime never falls back to PTX.",
        "\nIsolated macros: khan expand <source.kh> --review <pinned-identity.json> -o <new-source.kh> [--check|--run] [--language-profile <profile>] [--seed <u64>] [--input-root <root> --input NAME:tokens|octets:SHA256:RELATIVE_PATH]. Identity descriptors are operator inputs, not review or publication approval.",
        "\nMacro identity snapshot: khan macro-identity <worker-executable> [--bwrap <absolute-path>] -o <new-identity.json>. Captures bytes and dependencies only; no review approval.",
        "\nPrivate native GPU inspection: khan build <kernel.kh> --target nvptx64 --gpu-arch sm_70|sm_80|sm_90|sm_120 --gpu-debug-bundle <new-private-directory> [--workgroup-size <N>]. Emits source/LLVM/PTX/cubin/SASS and actual assembler resources; no device/profiler qualification. No -o/--emit combination.",
        "\nBrowser deployment diagnostics: khan web doctor --allow-loopback --url <loopback-http-url> --browser <absolute-chromium-path> [--cors-url <second-loopback-origin>] [--embed-url <embedding-page>] [--policy-file <fixture.policy.json>]. Executes Worker/Wasm probes in a fresh private profile; no server policy changes.",
        "\nReturned loans: --language-profile returned-loans-experiment-0 selects explicit input-owner results. Native LLVM/MLIR and schema7 Wasm remain private experiments; only scalar Wasm exports leave the instance.",
        "\nPrivate source sharing: --language-profile shared-ownership-experiment-0 selects Local/Atomic strong/weak source operations for reference and standalone native LLVM/MLIR execution on the admitted x86_64 Linux target. The checked ORC API supports scalar entries with recoverable invocation-local sharing. Legacy wasm32-web/GPU, public C, constant evaluation, source concurrency and old package contracts remain unsupported.",
        "\nPrivate source sharing packages: exact Khan.toml schema7 and khan-lock-v8 bind original source, semantic ownership and target ABI. --target checked-jit prepares lock/check contracts; package run retains reference semantics. Native LLVM/MLIR builds remain explicit. No standalone run --execution native option or automatic JIT fallback exists.",
        "\nPrivate source sharing Wasm: standalone and locked package builds accept --target wasm32-local-shared-v1|wasm32-atomic-shared-v1 with shared-ownership-experiment-0. Build -o <module.wasm> or emit --emit llvm|abi; optional --export <original-function>=<public-name> selects scalar entries. Package entries must be root-public or main. Local rejects Atomic descriptors; Atomic uses real shared memory. No C or source task/channel grant.",
        "\nWasm feature sets (standalone --target wasm32-web, scalar/resource profile): --wasm-feature-set mvp|simd128|threads builds one artifact for that feature set; --wasm-feature-sets with -o <directory> writes a new web-dist directory: khan.web.json (the web package manifest, schema khan/schemas/v1/khan-web-manifest.schema.json) plus content-hashed wasm/<name>.<set>.<sha256-12>.wasm for mvp, simd128 and (scalar ABI only) threads, and the content-hashed js/ and workers/ loader assets. Every artifact is inspected for the optional instructions, memory flags and sections its set allows; mvp is the default. memory64 is refused.",
        "\nWhole-tensor modular WGSL: khan build <kernel.kh> --target webgpu-collective-dag --logical-length <u32> -o <package.json> [--gpu-reference-work <u64>]. Source-checked mask-free u32 reduction/scan, fixed W64; package emission alone does not execute a device.",
        "\nWhole-tensor u32 histogram WGSL: khan build <kernel.kh> --target webgpu-histogram --logical-length <u32> --bins <u32> -o <package.json> [--gpu-reference-work <u64>]. Source-checked `tensor.histogram`, zero-fill then relaxed atomic adds, minimum-failing-index fault word; package emission alone does not execute a device.",
        "\nWeb-dist GPU section: khan build <program.kh> --target wasm32-web --wasm-feature-sets --gpu-kernel <kernel.kh>[:<fallback entry>] ... -o <dir>. Each elementwise kernel is emitted as a hashed wgsl/ and reflection/ asset listed in khan.web.json; the optional fallback names a Wasm entry point.",
        "\nFinite-f32 transpose: khan build <kernel.kh> --target webgpu-transpose --rows <u32> --columns <u32> -o <package.json> [--gpu-reference-work <u64>]. Fixed 8x8 bit-preserving target; package emission alone does not execute a device.",
        "\nMLIR tool selection: standalone build/inspect MLIR paths accept --mlir-opt <path> and --mlir-translate <path>; both tools require LLVM23.1.7."
    )
}
fn parse_language_profile(value: &str) -> Result<khan::check::LanguageProfile, String> {
    khan::tooling::profile_from_name(value).ok_or_else(|| "unknown language profile".to_string())
}
fn report_entries(report: &khan::diagnostics::DiagnosticReport) -> Vec<serde_json::Value> {
    report.diagnostics.iter().map(report_entry).collect()
}
fn report_entry(entry: &khan::diagnostics::ReportedDiagnostic) -> serde_json::Value {
    serde_json::json!({"code":entry.diagnostic.code,"message":entry.diagnostic.message,
        "span":{"start":entry.diagnostic.span.start,"end":entry.diagnostic.span.end},
        "fixits":entry.fixits.iter().map(|fix|serde_json::json!({"span":{"start":fix.span.start,"end":fix.span.end},"replacement":fix.replacement})).collect::<Vec<_>>() })
}
fn print_diagnostic_report(
    source: &str,
    report: &khan::diagnostics::DiagnosticReport,
) -> Result<(), String> {
    let value = serde_json::json!({"schema_version":1,"kind":"khan-diagnostic-report","source":source,"span_encoding":"utf-8-bytes", "semantic_checked":report.semantic_checked,"truncated":report.truncated,"work":report.work,"diagnostics":report_entries(report)});
    println!(
        "{}",
        serde_json::to_string(&value).map_err(|_| "diagnostic serialization failed")?
    );
    Ok(())
}
fn interactive_command(action: &str, args: &[String]) -> Result<(), String> {
    // Validate the complete invocation before acquiring any stdin authority.
    let mut profile = None;
    let mut steps = None;
    let mut execution = None;
    let mut jit_cache = None;
    let mut stdio = false;
    let mut source_root = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--jit-cache" if action == "repl" => {
                if jit_cache.is_some() {
                    return Err("duplicate --jit-cache".into());
                }
                index += 1;
                jit_cache = Some(PathBuf::from(
                    args.get(index).ok_or("missing --jit-cache directory")?,
                ));
            }
            "--execution" if action == "repl" => {
                if execution.is_some() {
                    return Err("duplicate --execution".into());
                }
                index += 1;
                execution = Some(
                    match args.get(index).ok_or("missing --execution value")?.as_str() {
                        "reference" => khan::repl::ExecutionBackend::Reference,
                        "experimental-llvm-orc" => {
                            khan::repl::ExecutionBackend::ExperimentalLlvmOrc
                        }
                        _ => return Err("unknown REPL execution backend".into()),
                    },
                );
            }
            "--language-profile" => {
                if profile.is_some() {
                    return Err("duplicate --language-profile".into());
                }
                index += 1;
                profile = Some(parse_language_profile(
                    args.get(index).ok_or("missing --language-profile value")?,
                )?);
            }
            "--steps" if action == "repl" => {
                if steps.is_some() {
                    return Err("duplicate --steps".into());
                }
                index += 1;
                steps = Some(
                    args.get(index)
                        .ok_or("missing --steps value")?
                        .parse::<usize>()
                        .map_err(|_| "--steps requires a nonnegative integer")?,
                );
            }
            "--source-root" if action == "dap" => {
                if source_root.is_some() {
                    return Err("duplicate --source-root".into());
                }
                index += 1;
                source_root = Some(PathBuf::from(
                    args.get(index).ok_or("missing --source-root directory")?,
                ));
            }
            "--stdio" if action == "lsp" || action == "dap" => {
                if stdio {
                    return Err("duplicate --stdio".into());
                }
                stdio = true;
            }
            key => return Err(format!("unsupported {action} option {key}")),
        }
        index += 1;
    }
    if action == "dap" {
        if !stdio {
            return Err("dap requires --stdio".into());
        }
        let profile = profile.ok_or("dap requires an explicit --language-profile")?;
        let root = source_root.ok_or("dap requires an explicit absolute --source-root")?;
        let config = khan::dap::DapConfig::new(profile, &root).map_err(|e| e.to_string())?;
        return khan::dap::serve(io::stdin().lock(), io::stdout(), &config)
            .map_err(|e| e.to_string());
    }
    if action == "lsp" {
        if !stdio {
            return Err("lsp requires --stdio".into());
        }
        let limits = khan::lsp::LspLimits::default();
        return match profile {
            Some(profile) => khan::lsp::serve_with_profile(
                io::stdin().lock(),
                io::stdout().lock(),
                &limits,
                profile,
            ),
            None => khan::lsp::serve(io::stdin().lock(), io::stdout().lock(), &limits),
        }
        .map_err(|e| e.to_string());
    }
    let mut limits = khan::repl::ReplLimits::default();
    if let Some(steps) = steps {
        limits.runtime.max_steps = steps;
    }
    if jit_cache.is_some() && execution != Some(khan::repl::ExecutionBackend::ExperimentalLlvmOrc) {
        return Err("--jit-cache requires --execution experimental-llvm-orc".into());
    }
    let report = khan::repl::serve_with_backend_and_cache(
        &mut io::stdin().lock(),
        &mut io::stdout().lock(),
        limits,
        profile.unwrap_or(khan::check::LanguageProfile::Legacy),
        execution.unwrap_or(khan::repl::ExecutionBackend::Reference),
        jit_cache.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    if report.stop == khan::repl::StopReason::Limit {
        return Err("REPL session budget exhausted".into());
    }
    Ok(())
}
fn command() -> Result<(), String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let Some(action) = args.first().map(String::as_str) else {
        println!("{}", usage());
        return Ok(());
    };
    if args.iter().any(|arg| arg == "--native-debug") && action != "build" {
        return Err("scalar-dwarf-native-v1 is a private standalone build-only contract; no inspect/run/JIT/LSP grant".into());
    }
    match action {
        "--help"|"help"=>{println!("{}",usage());return Ok(());},
        "--version"=>{println!("khan {} (local experimental)",env!("CARGO_PKG_VERSION"));return Ok(());},
        "publish"|"deploy"=>return Err("PUBLISH_DISABLED: this workspace is local-only; publication and deployment are forbidden".into()),
        "doctor"=>{for tool in ["rustc","clang","llvm-as","mlir-opt","mlir-translate","wasm-ld","node"]{let probe=Command::new(tool).arg("--version").output();match probe {Ok(p) if p.status.success()=>println!("{tool}: {}",String::from_utf8_lossy(&p.stdout).lines().next().unwrap_or("available")),_=>println!("{tool}: unavailable")}}return Ok(());},
        "web"=>return khan::web_doctor::command(&args[1..]),
        "new"|"fmt"|"test"=>return developer_command(action, &args[1..]),
        "lock"=>return package_cli::command(action, &args[1..]),
        "expand"=>return macro_cli::command(&args[1..]),
        "macro-identity"=>return macro_cli::identity(&args[1..]),
        "lsp"|"repl"|"dap"=>return interactive_command(action, &args[1..]),
        "check"|"run"|"const"|"build"|"inspect"=>{},
        _=>return Err(format!("unknown command {action}\n{}",usage())),
    }
    let path = args.get(1).ok_or_else(|| usage().to_string())?;
    let input = Path::new(path);
    if input.is_dir()
        || args
            .iter()
            .any(|x| matches!(x.as_str(), "--workspace" | "--locked"))
    {
        if args.iter().any(|arg| arg == "--native-debug") {
            return Err(
                "scalar-dwarf-native-v1 grants no package or module build authority".into(),
            );
        }
        if args.iter().any(|arg| arg == "--gpu-debug-bundle") {
            return Err(
                "native GPU inspection is standalone-only; no package or module grant".into(),
            );
        }
        return package_cli::command(action, &args[1..]);
    }
    let source = read_text(input, Limits::default().max_source_bytes)?;
    let options = parse_source_options(action, &args)?;
    validate_source_options(action, &options)?;
    let SourceOptions {
        function,
        values,
        limits,
        output,
        emit,
        target,
        language_profile,
        inspect,
        exports,
        gpu:
            SourceGpuOptions {
                workgroup_size,
                debug_source_map,
                gpu_debug_bundle,
                gpu_arch,
                collective_length,
                collective_reference_work,
                transpose_rows,
                transpose_columns,
                histogram_bins,
                gpu_kernels,
            },
        mlir_driver,
        link_c,
        diagnostics,
        contracts:
            SourceContracts {
                experimental,
                native_debug,
                native_views,
                native_view_limits,
                wasm_views,
                wasm_view_limits,
                wasm_features,
                cpu_baseline,
                cpu_variants,
                ..
            },
        ..
    } = options;
    if let Some(bundle) = gpu_debug_bundle {
        if target.as_deref() != Some("nvptx64")
            || experimental
            || output.is_some()
            || emit.is_some()
        {
            return Err("--gpu-debug-bundle requires standalone --target nvptx64, explicit --gpu-arch and no -o/--emit/--experimental-llvm".into());
        }
        return native_gpu_debug_command(
            input,
            path,
            &source,
            &bundle,
            workgroup_size,
            gpu_arch.as_deref(),
        );
    }
    if target.as_deref() == Some("nvptx64") {
        if experimental {
            return Err("nvptx64 cannot combine --experimental-llvm".into());
        }
        return nvptx_build_command(input, path, &source, output, workgroup_size, gpu_arch, emit);
    }
    if target.as_deref() == Some("amdgpu") {
        if experimental {
            return Err("amdgpu cannot combine --experimental-llvm".into());
        }
        return amdgpu_build_command(input, path, &source, output, workgroup_size, gpu_arch, emit);
    }
    if target.as_deref() == Some("webgpu-collective-dag") {
        if emit.is_some() || experimental {
            return Err(
                "webgpu-collective-dag cannot combine --emit or --experimental-llvm".into(),
            );
        }
        return collective_dag_build_command(
            path,
            &source,
            output,
            collective_length.ok_or("webgpu-collective-dag requires --logical-length")?,
            collective_reference_work,
        );
    }
    if target.as_deref() == Some("webgpu-histogram") {
        if emit.is_some() || experimental {
            return Err("webgpu-histogram cannot combine --emit or --experimental-llvm".into());
        }
        return histogram_build_command(
            path,
            &source,
            output,
            (
                collective_length.ok_or("webgpu-histogram requires --logical-length")?,
                histogram_bins.ok_or("webgpu-histogram requires --bins")?,
            ),
            collective_reference_work,
        );
    }
    if target.as_deref() == Some("webgpu-transpose") {
        if emit.is_some() || experimental {
            return Err("webgpu-transpose cannot combine --emit or --experimental-llvm".into());
        }
        return transpose_build_command(
            path,
            &source,
            output,
            (
                transpose_rows.ok_or("webgpu-transpose requires --rows")?,
                transpose_columns.ok_or("webgpu-transpose requires --columns")?,
            ),
            collective_reference_work,
        );
    }
    // The kernel profile has its own target-legal parser. Its explicit routing
    // occurs before the scalar parser, so unsupported kernels cannot be treated
    // as scalar programs or silently emitted through the native backend.
    if target.as_deref() == Some("webgpu-wgsl") {
        if emit.is_some() || experimental {
            return Err("webgpu-wgsl cannot combine --emit or --experimental-llvm".into());
        }
        return gpu_build_command(
            input,
            path,
            &source,
            output,
            workgroup_size,
            debug_source_map,
        );
    }
    if diagnostics {
        let report = khan::diagnostics::analyze(
            &source,
            &Limits::default(),
            language_profile.unwrap_or(khan::check::LanguageProfile::Legacy),
            &Default::default(),
        );
        print_diagnostic_report(path, &report)?;
        return if report.has_errors() {
            Err("CHECK_FAILED: source has diagnostics".into())
        } else {
            Ok(())
        };
    }
    let program = khan::compile_with_profile(
        &source,
        &Limits::default(),
        language_profile.unwrap_or(khan::check::LanguageProfile::Legacy),
    )
    .map_err(|d| render(path, &source, &d))?;
    if program.profile().is_shared()
        && (action == "build"
            || action == "inspect" && matches!(inspect.as_deref(), Some("--llvm" | "--mlir")))
        && program
            .program()
            .functions
            .iter()
            .any(|function| function.kind == khan::ast::FunctionKind::ExternC)
    {
        return Err("SH001: shared execution does not admit foreign declarations".into());
    }
    match action {
        "check" => println!("checked {} functions", program.program().functions.len()),
        "const" => {
            let constant_limits = khan::const_eval::ConstantLimits {
                execution: limits,
                ..Default::default()
            };
            let result = khan::const_eval::evaluate(&program, &function, values, &constant_limits)
                .map_err(|d| render(path, &source, &d))?;
            for value in result.values {
                println!("{value}");
            }
        }
        "run" => {
            let result = execute_with_writer(
                &program,
                &function,
                values,
                &limits,
                &mut io::stdout().lock(),
            )
            .map_err(|d| render(path, &source, &d))?;
            if function != "main" {
                for value in result.values {
                    println!("{value}");
                }
            }
        }
        "inspect" => {
            inspect_source_program(&program, path, &source, inspect.as_deref(), &mlir_driver)?
        }
        "build" => {
            let out =
                output.ok_or("build requires -o <output>; existing source files are protected")?;
            let cpu_plan = source_cpu_plan(cpu_baseline.as_deref(), &cpu_variants)?;
            build_source_program(
                &SourceProgram {
                    input,
                    path,
                    source: &source,
                    program: &program,
                },
                &SourceBuildOptions {
                    target: target.as_deref(),
                    emit: emit.as_deref(),
                    exports: &exports,
                    link_c: &link_c,
                    experimental,
                    native_debug,
                    native_views,
                    native_view_limits: &native_view_limits,
                    wasm_views,
                    wasm_view_limits: &wasm_view_limits,
                    wasm_features,
                    gpu_kernels: &gpu_kernels,
                    mlir_driver: &mlir_driver,
                    cpu: cpu_plan.as_ref(),
                },
                &out,
            )?;
        }
        _ => unreachable!(),
    }
    Ok(())
}
fn validate_source_options(action: &str, options: &SourceOptions) -> Result<(), String> {
    let contracts = &options.contracts;
    let shared_wasm_target = matches!(
        options.target.as_deref(),
        Some("wasm32-local-shared-v1" | "wasm32-atomic-shared-v1")
    );
    if options
        .language_profile
        .is_some_and(|profile| profile.is_shared())
        && (action == "const"
            || action == "build"
                && !shared_wasm_target
                && (options.target.is_some()
                    || contracts.native_views
                    || contracts.wasm_views
                    || contracts.native_debug
                    || !options.link_c.is_empty()
                    || !options.exports.is_empty()
                    || !matches!(options.emit.as_deref(), None | Some("llvm" | "mlir"))))
    {
        return Err(
            "SH001: source sharing refuses constant, C/foreign, legacy Wasm/GPU and unsupported native contracts; select an explicit admitted native or shared Wasm build"
                .into(),
        );
    }
    validate_source_gpu_shape_options(options.target.as_deref(), &options.gpu)?;
    validate_source_contract_options(action, options)?;
    validate_source_cpu_options(action, options)?;
    validate_source_backend_options(action, options, shared_wasm_target)
}
fn validate_source_gpu_shape_options(
    target: Option<&str>,
    gpu: &SourceGpuOptions,
) -> Result<(), String> {
    if !matches!(target, Some("webgpu-collective-dag" | "webgpu-histogram"))
        && gpu.collective_length.is_some()
    {
        return Err(
            "logical-length requires --target webgpu-collective-dag or webgpu-histogram".into(),
        );
    }
    if target != Some("webgpu-histogram") && gpu.histogram_bins.is_some() {
        return Err("bins requires --target webgpu-histogram".into());
    }
    if target != Some("wasm32-web") && !gpu.gpu_kernels.is_empty() {
        return Err("--gpu-kernel requires --target wasm32-web with --wasm-feature-sets".into());
    }
    if target != Some("webgpu-transpose")
        && (gpu.transpose_rows.is_some() || gpu.transpose_columns.is_some())
    {
        return Err("rows/columns require --target webgpu-transpose".into());
    }
    if !matches!(
        target,
        Some("webgpu-collective-dag" | "webgpu-transpose" | "webgpu-histogram")
    ) && gpu.collective_reference_work.is_some()
    {
        return Err(
            "gpu-reference-work requires --target webgpu-collective-dag, webgpu-transpose or webgpu-histogram".into(),
        );
    }
    Ok(())
}
fn validate_source_contract_options(action: &str, options: &SourceOptions) -> Result<(), String> {
    let SourceOptions {
        ref target,
        ref emit,
        language_profile,
        ref link_c,
        ref exports,
        contracts:
            SourceContracts {
                native_views,
                wasm_views,
                native_debug,
                experimental,
                native_view_limit_given,
                wasm_view_limit_given,
                ..
            },
        gpu:
            SourceGpuOptions {
                workgroup_size,
                ref gpu_arch,
                ref debug_source_map,
                ..
            },
        ..
    } = *options;
    if language_profile.is_some_and(|profile| profile.is_returned_loans())
        && (native_views || wasm_views)
    {
        return Err(
            "RL028: returned-loans-experiment-0 cannot use legacy lexical-octets backend contracts"
                .into(),
        );
    }
    if options.contracts.wasm_features.is_some()
        && (target.as_deref() != Some("wasm32-web")
            || wasm_views
            || native_views
            || native_debug
            || experimental
            || !link_c.is_empty()
            || emit.is_some())
    {
        return Err("WF006: --wasm-feature-set(s) require a standalone --target wasm32-web build with no emit, native, lexical or C contract".into());
    }
    if wasm_view_limit_given && !wasm_views {
        return Err("Wasm view ceilings require lexical-octets-wasm-v1".into());
    }
    if wasm_views
        && (target.as_deref() != Some("wasm32-web")
            || native_views
            || native_debug
            || native_view_limit_given
            || experimental
            || !link_c.is_empty()
            || !matches!(emit.as_deref(), None | Some("llvm")))
    {
        return Err("lexical-octets-wasm-v1 requires standalone --target wasm32-web with optional --emit llvm; no native/C/package grant".into());
    }
    if native_debug
        && (!experimental
            || target.is_some()
            || native_views
            || native_view_limit_given
            || !link_c.is_empty()
            || !exports.is_empty()
            || !matches!(emit.as_deref(), None | Some("llvm"))
            || language_profile
                .is_some_and(|profile| profile != khan::check::LanguageProfile::Legacy)
            || workgroup_size.is_some()
            || gpu_arch.is_some()
            || debug_source_map.is_some())
    {
        return Err("scalar-dwarf-native-v1 requires standalone Legacy --experimental-llvm, optional --emit llvm; no resource/profile/target/C/view/MLIR grant".into());
    }
    if native_view_limit_given && !native_views {
        return Err(
            "native view ceilings require explicit lexical-octets-native-v1 contract".into(),
        );
    }
    if native_views
        && (action != "build"
            || target.is_some()
            || !link_c.is_empty()
            || !matches!(emit.as_deref(), None | Some("llvm"))
            || (emit.is_none() && !experimental))
    {
        return Err("lexical-octets-native-v1 requires a standalone build --experimental-llvm or --emit llvm; no target/C/package/JIT grant".into());
    }
    Ok(())
}
fn validate_source_backend_options(
    action: &str,
    options: &SourceOptions,
    shared_wasm_target: bool,
) -> Result<(), String> {
    let SourceOptions {
        ref target,
        ref emit,
        language_profile,
        ref link_c,
        ref exports,
        ref inspect,
        mlir_opt_given,
        mlir_translate_given,
        contracts:
            SourceContracts {
                experimental,
                native_debug,
                native_views,
                ..
            },
        gpu:
            SourceGpuOptions {
                workgroup_size,
                ref gpu_arch,
                ref debug_source_map,
                ..
            },
        ..
    } = *options;
    let c_profile = matches!(emit.as_deref(), Some("c-header" | "c-llvm" | "c-manifest"));
    if language_profile.is_some()
        && matches!(
            target.as_deref(),
            Some(
                "webgpu-wgsl"
                    | "webgpu-collective-dag"
                    | "webgpu-transpose"
                    | "webgpu-histogram"
                    | "nvptx64"
                    | "amdgpu"
            )
        )
    {
        return Err("--language-profile selects a scalar language profile; kernel targets use their separate checked profile".into());
    }
    if !link_c.is_empty() && (!experimental || target.is_some() || emit.is_some()) {
        return Err("--link-c requires a native --experimental-llvm executable build".into());
    }
    let record_wasm_exports = target.as_deref() == Some("wasm32-web")
        && (emit.is_none() || emit.as_deref() == Some("llvm"))
        && language_profile.is_some_and(|p| p.is_data());
    if !exports.is_empty() && !c_profile && !record_wasm_exports && !shared_wasm_target {
        return Err("--export is supported only with --emit c-header or c-llvm".into());
    }
    if c_profile && (target.is_some() || experimental) {
        return Err("C wrapper emission cannot combine --target or --experimental-llvm".into());
    }
    if !matches!(
        target.as_deref(),
        Some("webgpu-wgsl" | "nvptx64" | "amdgpu")
    ) && workgroup_size.is_some()
    {
        return Err("workgroup options require --target webgpu-wgsl, nvptx64 or amdgpu".into());
    }
    if target.as_deref() != Some("webgpu-wgsl") && debug_source_map.is_some() {
        return Err("private source-map options require --target webgpu-wgsl".into());
    }
    if !matches!(target.as_deref(), Some("nvptx64" | "amdgpu")) && gpu_arch.is_some() {
        return Err("--gpu-arch requires --target nvptx64 or amdgpu".into());
    }
    if (mlir_opt_given || mlir_translate_given)
        && !((action == "inspect" && inspect.as_deref() == Some("--mlir"))
            || (action == "build"
                && target.is_none()
                && !experimental
                && !native_debug
                && !native_views
                && matches!(emit.as_deref(), None | Some("mlir"))))
    {
        return Err(
            "MLIR tool selection requires an inspect --mlir or native MLIR build path".into(),
        );
    }
    Ok(())
}
#[derive(Clone, Copy)]
enum WasmFeatureRequest {
    One(khan::wasm_features::FeatureSet),
    Bundle,
}
#[derive(Default)]
struct SourceContracts {
    experimental: bool,
    native_debug: bool,
    native_views: bool,
    native_view_limits: khan::native::NativeViewLimits,
    native_view_limit_given: bool,
    wasm_views: bool,
    wasm_view_limits: khan::native::NativeViewLimits,
    wasm_view_limit_given: bool,
    wasm_features: Option<WasmFeatureRequest>,
    cpu_baseline: Option<String>,
    cpu_variants: Vec<String>,
}
#[derive(Default)]
struct SourceGpuOptions {
    workgroup_size: Option<u32>,
    debug_source_map: Option<PathBuf>,
    gpu_debug_bundle: Option<PathBuf>,
    gpu_arch: Option<String>,
    collective_length: Option<u32>,
    collective_reference_work: Option<u64>,
    transpose_rows: Option<u32>,
    transpose_columns: Option<u32>,
    histogram_bins: Option<u32>,
    /// `--gpu-kernel <kernel.kh>[:<fallback entry>]`, repeatable: elementwise kernels listed in the web-dist `gpu` section.
    gpu_kernels: Vec<String>,
}
struct SourceOptions {
    function: String,
    values: Vec<Value>,
    limits: RunLimits,
    output: Option<PathBuf>,
    emit: Option<String>,
    target: Option<String>,
    language_profile: Option<khan::check::LanguageProfile>,
    inspect: Option<String>,
    exports: Vec<(String, String)>,
    gpu: SourceGpuOptions,
    mlir_driver: khan::mlir::Driver,
    mlir_opt_given: bool,
    mlir_translate_given: bool,
    link_c: Vec<(PathBuf, String)>,
    diagnostics: bool,
    contracts: SourceContracts,
}
fn parse_source_options(action: &str, args: &[String]) -> Result<SourceOptions, String> {
    let mut function = "main".to_string();
    let mut values = Vec::new();
    let mut limits = if action == "const" {
        khan::const_eval::ConstantLimits::default().execution
    } else {
        RunLimits::default()
    };
    let mut output = None;
    let mut emit = None;
    let mut contracts = SourceContracts::default();
    let mut target = None;
    let mut language_profile = None;
    let mut inspect = None;
    let mut exports = Vec::new();
    let mut gpu = SourceGpuOptions::default();
    let mut mlir_driver = khan::mlir::Driver::local();
    let mut mlir_opt_given = false;
    let mut mlir_translate_given = false;
    let mut link_c = Vec::new();
    let mut diagnostics = false;
    let mut index = 2;
    while index < args.len() {
        let key = args[index].as_str();
        if action == "build" && parse_source_contract_option(key, args, &mut index, &mut contracts)?
        {
            index += 1;
            continue;
        }
        if action == "build" && parse_source_gpu_option(key, args, &mut index, &mut gpu)? {
            index += 1;
            continue;
        }
        match key {
            "--mlir-opt" | "--mlir-translate" if matches!(action, "build" | "inspect") => {
                let seen = if key == "--mlir-opt" {
                    &mut mlir_opt_given
                } else {
                    &mut mlir_translate_given
                };
                if *seen {
                    return Err(format!("duplicate {key}"));
                }
                *seen = true;
                index += 1;
                let path = PathBuf::from(
                    args.get(index)
                        .ok_or_else(|| format!("missing {key} value"))?,
                );
                if key == "--mlir-opt" {
                    mlir_driver.opt = path;
                } else {
                    mlir_driver.translate = path;
                }
            }
            "--diagnostics" if action == "check" => {
                if diagnostics {
                    return Err("duplicate --diagnostics".into());
                }
                diagnostics = true;
            }
            "--language-profile" => {
                if language_profile.is_some() {
                    return Err("duplicate --language-profile".into());
                }
                index += 1;
                language_profile = Some(parse_language_profile(
                    args.get(index).ok_or("missing --language-profile value")?,
                )?);
            }
            "--hir" | "--kir" | "--mlir" | "--llvm" if action == "inspect" => {
                inspect = Some(key.to_string())
            }
            "--function" if action == "run" || action == "const" => {
                index += 1;
                function = args.get(index).ok_or("missing --function value")?.clone();
            }
            "--arg" if action == "run" || action == "const" => {
                index += 1;
                values.push(scalar(args.get(index).ok_or("missing --arg value")?)?);
            }
            "--steps" if action == "run" || action == "const" => {
                index += 1;
                limits.max_steps = args
                    .get(index)
                    .ok_or("missing --steps value")?
                    .parse()
                    .map_err(|_| "--steps requires a nonnegative integer")?;
            }
            "-o" | "--output" if action == "build" => {
                index += 1;
                output = Some(PathBuf::from(args.get(index).ok_or("missing output path")?));
            }
            "--emit" if action == "build" => {
                index += 1;
                emit = Some(args.get(index).ok_or("missing --emit format")?.clone());
            }
            "--target" if action == "build" => {
                index += 1;
                target = Some(args.get(index).ok_or("missing --target value")?.clone());
            }
            "--export" if action == "build" => {
                index += 1;
                let (function, symbol) = args
                    .get(index)
                    .ok_or("missing --export mapping")?
                    .split_once('=')
                    .ok_or("--export requires <function>=<C-symbol>")?;
                exports.push((function.to_string(), symbol.to_string()));
            }
            "--link-c" if action == "build" => {
                index += 1;
                if link_c.len() >= 16 {
                    return Err("B004: at most 16 C translation units may be linked".into());
                }
                let file = PathBuf::from(args.get(index).ok_or("missing --link-c source path")?);
                if file.extension().and_then(|s| s.to_str()) != Some("c") {
                    return Err("--link-c requires an explicit .c source file".into());
                }
                let text = read_text(&file, Limits::default().max_source_bytes)?;
                link_c.push((file, text));
            }
            _ => return Err(format!("unknown option {key} for {action}")),
        }
        index += 1;
    }
    Ok(SourceOptions {
        function,
        values,
        limits,
        output,
        emit,
        target,
        language_profile,
        inspect,
        exports,
        gpu,
        mlir_driver,
        mlir_opt_given,
        mlir_translate_given,
        link_c,
        diagnostics,
        contracts,
    })
}
fn parse_source_gpu_option(
    key: &str,
    args: &[String],
    index: &mut usize,
    gpu: &mut SourceGpuOptions,
) -> Result<bool, String> {
    match key {
        "--gpu-debug-bundle" => {
            if gpu.gpu_debug_bundle.is_some() {
                return Err("duplicate --gpu-debug-bundle".into());
            }
            *index += 1;
            gpu.gpu_debug_bundle = Some(PathBuf::from(
                args.get(*index)
                    .ok_or("missing private GPU inspection directory")?,
            ));
        }
        "--gpu-arch" => {
            *index += 1;
            gpu.gpu_arch = Some(args.get(*index).ok_or("missing --gpu-arch value")?.clone());
        }
        "--workgroup-size" => {
            *index += 1;
            gpu.workgroup_size = Some(
                args.get(*index)
                    .ok_or("missing --workgroup-size value")?
                    .parse::<u32>()
                    .map_err(|_| "--workgroup-size requires a positive u32 integer")?,
            );
        }
        "--logical-length" => {
            if gpu.collective_length.is_some() {
                return Err("duplicate --logical-length".into());
            }
            *index += 1;
            gpu.collective_length = Some(
                args.get(*index)
                    .ok_or("missing --logical-length value")?
                    .parse::<u32>()
                    .map_err(|_| "--logical-length requires a nonnegative u32 integer")?,
            );
        }
        "--bins" => {
            if gpu.histogram_bins.is_some() {
                return Err("duplicate --bins".into());
            }
            *index += 1;
            gpu.histogram_bins = Some(
                args.get(*index)
                    .ok_or("missing --bins value")?
                    .parse::<u32>()
                    .map_err(|_| "--bins requires a nonnegative u32 integer")?,
            );
        }
        "--gpu-kernel" => {
            *index += 1;
            gpu.gpu_kernels.push(
                args.get(*index)
                    .ok_or("missing --gpu-kernel value")?
                    .clone(),
            );
        }
        "--rows" | "--columns" => {
            let slot = if key == "--rows" {
                &mut gpu.transpose_rows
            } else {
                &mut gpu.transpose_columns
            };
            if slot.is_some() {
                return Err(format!("duplicate {key}"));
            }
            *index += 1;
            *slot = Some(
                args.get(*index)
                    .ok_or_else(|| format!("missing {key} value"))?
                    .parse::<u32>()
                    .map_err(|_| format!("{key} requires a nonnegative u32 integer"))?,
            );
        }
        "--gpu-reference-work" => {
            if gpu.collective_reference_work.is_some() {
                return Err("duplicate --gpu-reference-work".into());
            }
            *index += 1;
            let work = args
                .get(*index)
                .ok_or("missing --gpu-reference-work value")?
                .parse::<u64>()
                .map_err(|_| "--gpu-reference-work requires a nonnegative u64 integer")?;
            if work > khan::gpu_collective_source::MAX_REFERENCE_WORK {
                return Err(
                    "--gpu-reference-work exceeds the bounded source admission ceiling".into(),
                );
            }
            gpu.collective_reference_work = Some(work);
        }
        "--debug-source-map" => {
            *index += 1;
            gpu.debug_source_map = Some(PathBuf::from(
                args.get(*index).ok_or("missing private source-map path")?,
            ));
        }
        _ => return Ok(false),
    }
    Ok(true)
}
fn parse_source_contract_option(
    key: &str,
    args: &[String],
    index: &mut usize,
    contracts: &mut SourceContracts,
) -> Result<bool, String> {
    match key {
        "--wasm-contract" => {
            if contracts.wasm_views {
                return Err("duplicate --wasm-contract".into());
            }
            *index += 1;
            if args.get(*index).ok_or("missing --wasm-contract value")? != "lexical-octets-wasm-v1"
            {
                return Err("unknown explicit Wasm contract".into());
            }
            contracts.wasm_views = true;
        }
        "--wasm-view-heap-bytes"
        | "--wasm-view-owners"
        | "--wasm-view-controls"
        | "--wasm-view-work" => {
            *index += 1;
            let value: usize = args
                .get(*index)
                .ok_or("missing Wasm view ceiling")?
                .parse()
                .map_err(|_| "Wasm view ceiling requires a nonnegative integer")?;
            match key {
                "--wasm-view-heap-bytes" => contracts.wasm_view_limits.max_heap_bytes = value,
                "--wasm-view-owners" => contracts.wasm_view_limits.max_owners = value,
                "--wasm-view-controls" => contracts.wasm_view_limits.max_views = value,
                _ => contracts.wasm_view_limits.max_work = value,
            }
            contracts.wasm_view_limit_given = true;
        }
        "--wasm-feature-set" | "--wasm-feature-sets" => {
            if contracts.wasm_features.is_some() {
                return Err("duplicate --wasm-feature-set or --wasm-feature-sets".into());
            }
            contracts.wasm_features = Some(if key == "--wasm-feature-sets" {
                WasmFeatureRequest::Bundle
            } else {
                *index += 1;
                let name = args.get(*index).ok_or("missing --wasm-feature-set value")?;
                WasmFeatureRequest::One(khan::wasm_features::FeatureSet::parse(name)?)
            });
        }
        "--cpu-baseline" => {
            if contracts.cpu_baseline.is_some() {
                return Err("duplicate --cpu-baseline".into());
            }
            *index += 1;
            contracts.cpu_baseline = Some(
                args.get(*index)
                    .ok_or("missing --cpu-baseline value")?
                    .clone(),
            );
        }
        "--cpu-variant" => {
            *index += 1;
            contracts.cpu_variants.push(
                args.get(*index)
                    .ok_or("missing --cpu-variant value")?
                    .clone(),
            );
        }
        "--experimental-llvm" => contracts.experimental = true,
        "--native-debug" => {
            if contracts.native_debug {
                return Err("duplicate --native-debug".into());
            }
            *index += 1;
            if args.get(*index).ok_or("missing --native-debug value")? != "scalar-dwarf-native-v1" {
                return Err("unknown explicit native debug contract".into());
            }
            contracts.native_debug = true;
        }
        "--native-view-heap-bytes"
        | "--native-view-owners"
        | "--native-view-controls"
        | "--native-view-work" => {
            *index += 1;
            let value: usize = args
                .get(*index)
                .ok_or("missing native view ceiling")?
                .parse()
                .map_err(|_| "native view ceiling requires a nonnegative integer")?;
            match key {
                "--native-view-heap-bytes" => contracts.native_view_limits.max_heap_bytes = value,
                "--native-view-owners" => contracts.native_view_limits.max_owners = value,
                "--native-view-controls" => contracts.native_view_limits.max_views = value,
                _ => contracts.native_view_limits.max_work = value,
            }
            contracts.native_view_limit_given = true;
        }
        "--native-contract" => {
            if contracts.native_views {
                return Err("duplicate --native-contract".into());
            }
            *index += 1;
            if args.get(*index).ok_or("missing --native-contract value")?
                != "lexical-octets-native-v1"
            {
                return Err("unknown explicit native contract".into());
            }
            contracts.native_views = true;
        }
        _ => return Ok(false),
    }
    Ok(true)
}
struct SourceProgram<'a> {
    input: &'a Path,
    path: &'a str,
    source: &'a str,
    program: &'a khan::check::CheckedProgram,
}
struct SourceBuildOptions<'a> {
    target: Option<&'a str>,
    emit: Option<&'a str>,
    exports: &'a [(String, String)],
    link_c: &'a [(PathBuf, String)],
    experimental: bool,
    native_debug: bool,
    native_views: bool,
    native_view_limits: &'a khan::native::NativeViewLimits,
    wasm_views: bool,
    wasm_view_limits: &'a khan::native::NativeViewLimits,
    wasm_features: Option<WasmFeatureRequest>,
    gpu_kernels: &'a [String],
    mlir_driver: &'a khan::mlir::Driver,
    cpu: Option<&'a khan::cpu_target::CpuPlan>,
}
fn inspect_source_program(
    program: &khan::check::CheckedProgram,
    path: &str,
    source: &str,
    inspect: Option<&str>,
    mlir_driver: &khan::mlir::Driver,
) -> Result<(), String> {
    match inspect {
        Some("--hir") => println!("{:#?}", program.program()),
        Some("--kir") => print!(
            "{}",
            khan::kir::lower(program)
                .map_err(|d| render(path, source, &d))?
                .structural_text()
        ),
        Some("--mlir") => {
            let kir = khan::kir::lower(program).map_err(|d| render(path, source, &d))?;
            print!(
                "{}",
                if program.profile().is_shared() {
                    khan::mlir::emit_shared_with_driver(&kir, Some("main"), mlir_driver)
                } else if program.profile().is_returned_loans() {
                    khan::mlir::emit_returned_with_driver(&kir, None, mlir_driver)
                } else {
                    khan::mlir::emit(&kir)
                }
                .map_err(|d| render(path, source, &d))?
            );
        }
        Some("--llvm") => print!(
            "{}",
            emit_llvm(program, Some("main")).map_err(|d| render(path, source, &d))?
        ),
        _ => return Err("inspect requires --hir, --kir, --mlir or --llvm".into()),
    }
    Ok(())
}
fn source_cpu_plan(
    baseline: Option<&str>,
    variants: &[String],
) -> Result<Option<khan::cpu_target::CpuPlan>, String> {
    if baseline.is_none() && variants.is_empty() {
        return Ok(None);
    }
    let variants = variants.iter().map(String::as_str).collect::<Vec<_>>();
    khan::cpu_target::CpuPlan::parse(baseline, &variants)
        .map(Some)
        .map_err(|d| format!("{}: {}", d.code, d.message))
}
/// CPU feature levels describe x86-64 native code only; every other route
/// refuses them rather than ignoring them.
fn validate_source_cpu_options(action: &str, options: &SourceOptions) -> Result<(), String> {
    let contracts = &options.contracts;
    if contracts.cpu_baseline.is_none() && contracts.cpu_variants.is_empty() {
        return Ok(());
    }
    let emit = options.emit.as_deref();
    let c_emit = matches!(emit, Some("c-header" | "c-llvm" | "c-manifest"));
    let native_executable = contracts.experimental && options.target.is_none() && emit.is_none();
    let native_llvm = options.target.is_none() && matches!(emit, Some("llvm" | "cpu-manifest"));
    if action != "build"
        || !(c_emit || native_executable || native_llvm)
        || contracts.native_debug
        || contracts.native_views
        || contracts.wasm_views
        || contracts.wasm_features.is_some()
        || !options.link_c.is_empty() && !native_executable
    {
        return Err("--cpu-baseline and --cpu-variant apply only to native x86-64 builds: --experimental-llvm executables, --emit llvm|cpu-manifest, or C exports (--emit c-header|c-llvm|c-manifest)".into());
    }
    source_cpu_plan(contracts.cpu_baseline.as_deref(), &contracts.cpu_variants).map(|_| ())
}
fn build_source_program(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    out: &Path,
) -> Result<(), String> {
    protect_source(context.input, out)?;
    for (foreign, _) in options.link_c {
        protect_source(foreign, out)?;
    }
    if options.native_debug {
        build_native_debug_source(context, options, out)?;
        return Ok(());
    }
    let shared_target = match options.target {
        Some("wasm32-local-shared-v1") => Some(khan::wasm_shared::Target::Local),
        Some("wasm32-atomic-shared-v1") => Some(khan::wasm_shared::Target::Atomic),
        _ => None,
    };
    if let Some(shared_target) = shared_target {
        build_shared_wasm_source(context, options, shared_target, out)?;
        return Ok(());
    }
    if let Some(cross) = options.target.and_then(cross_target::CrossTarget::parse) {
        build_cross_native_source(context, options, cross, out)?;
        println!("built {}", out.display());
        return Ok(());
    }
    if options.target.is_some_and(|t| t != "wasm32-web") {
        return Err(
            "unsupported target; explicit Wasm targets are wasm32-web, wasm32-local-shared-v1 and wasm32-atomic-shared-v1, and the cross-compilation target aarch64-unknown-linux-musl (with --experimental-llvm)"
                .into(),
        );
    }
    let wasm = options.target == Some("wasm32-web");
    if options.experimental && wasm {
        return Err("--experimental-llvm is a native-only option".into());
    }
    if wasm && context.program.profile().is_shared() {
        return Err("SH001: wasm32-web grants no shared ownership authority; select an explicit shared Wasm target".into());
    }
    let kir =
        khan::kir::lower(context.program).map_err(|d| render(context.path, context.source, &d))?;
    validate_source_wasm_build(context, options, &kir, wasm)?;
    emit_source_build(context, options, &kir, wasm, out)?;
    let built = if matches!(options.wasm_features, Some(WasmFeatureRequest::Bundle)) {
        out.join("khan.web.json")
    } else {
        out.to_path_buf()
    };
    println!("built {}", built.display());
    Ok(())
}
/// Cross-compiled native executable for an explicitly named target. The route is the scalar
/// `--experimental-llvm` LLVM with the same runtime; every option that depends on x86-64 ABI
/// choices, a C ABI, shared ownership or a CPU feature level is refused rather than ignored.
fn build_cross_native_source(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    cross: cross_target::CrossTarget,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram {
        path,
        source,
        program,
        ..
    } = *context;
    if !options.experimental
        || options.emit.is_some()
        || !options.link_c.is_empty()
        || options.native_views
        || options.wasm_views
        || options.wasm_features.is_some()
        || options.cpu.is_some()
        || !options.gpu_kernels.is_empty()
        || program.profile().is_shared()
        || program.profile().is_returned_loans()
        || program.profile().is_data()
    {
        return Err(format!(
            "B011: --target {} builds only scalar/resource --experimental-llvm executables: no --emit, --link-c, native or Wasm views, CPU feature levels, GPU kernels, or shared, returned-loan or data language profiles",
            cross.triple()
        ));
    }
    let kir = khan::kir::lower(program).map_err(|d| render(path, source, &d))?;
    if program
        .program()
        .functions
        .iter()
        .any(|f| f.kind == khan::ast::FunctionKind::ExternC)
        || !khan::kir::foreign_prototypes(&kir).is_empty()
    {
        return Err("B011: cross-compiled executables have no foreign C ABI contract".into());
    }
    let ir = khan::native::emit_verified_llvm(&kir, Some("main"))
        .map_err(|d| render(path, source, &d))?;
    native_build(&ir, out, &[], "", None, Some(cross))
}
fn build_native_debug_source(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram {
        input,
        path,
        source,
        program,
    } = *context;
    if out.symlink_metadata().is_ok() {
        return Err("native debug output must be new; refusing to replace an existing path".into());
    }
    let basename = native_debug_basename(input)?;
    let ir = khan::native::emit_debug_llvm(program, "main", source, &basename)
        .map_err(|d| render(path, source, &d))?;
    if options.emit == Some("llvm") {
        verify_native_debug_source(input, source)?;
        write_private_debug_output(out, ir.as_bytes())?;
    } else {
        native_build(&ir, out, &[], "", Some((input, source)), None)?;
    }
    println!("built private native debug {}", out.display());
    Ok(())
}
fn build_shared_wasm_source(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    shared_target: khan::wasm_shared::Target,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram {
        input,
        path,
        source,
        program,
    } = *context;
    if !program.profile().is_shared() {
        return Err("SH001: shared Wasm targets require shared-ownership-experiment-0".into());
    }
    if options.experimental {
        return Err("--experimental-llvm is a native-only option".into());
    }
    if !matches!(options.emit, None | Some("llvm" | "abi")) {
        return Err("shared Wasm supports --emit llvm or abi".into());
    }
    wasm_export_selection(options.exports)?;
    let artifact = khan::wasm_shared::prepare_standalone(
        program,
        path,
        options.exports,
        shared_target,
        &package_cli::compiler_identity()?,
    )
    .map_err(|d| render(path, source, &d))?;
    match options.emit {
        Some("llvm") => write_output_atomically(out, artifact.llvm_ir().as_bytes())?,
        Some("abi") => {
            let contract = artifact
                .contract_json()
                .map_err(|d| render(path, source, &d))?;
            write_output_atomically(out, contract.as_bytes())?;
        }
        None => {
            if out.extension().and_then(|x| x.to_str()) != Some("wasm") {
                return Err("Wasm output requires .wasm".into());
            }
            let manifest = out.with_extension("web.json");
            protect_source(input, &manifest)?;
            protect_artifact_pair(out, &manifest)?;
            artifact.write(out)?;
        }
        Some(_) => unreachable!(),
    }
    println!("built {} (shared Wasm, experimental)", out.display());
    Ok(())
}
fn validate_source_wasm_build(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    wasm: bool,
) -> Result<(), String> {
    if wasm
        && options.emit == Some("llvm")
        && !options.exports.is_empty()
        && !khan::native::uses_partial_storage(kir)
        && !context.program.profile().is_text_bytes()
    {
        return Err("--export is supported only with --emit c-header or c-llvm".into());
    }
    if wasm
        && context
            .program
            .program()
            .functions
            .iter()
            .any(|f| f.kind == khan::ast::FunctionKind::ExternC)
    {
        return Err("B004: native C declarations are unsupported by the Wasm profile".into());
    }
    if wasm {
        khan::kir::reject_foreign_calls(kir, None, "Wasm")
            .map_err(|d| render(context.path, context.source, &d))?;
    }
    Ok(())
}
fn emit_source_build(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    wasm: bool,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram {
        path,
        source,
        program,
        ..
    } = *context;
    match options.emit {
        Some("c-imports") => {
            if options.target.is_some() || options.experimental {
                return Err("C import header emission cannot combine target/backend flags".into());
            }
            let header = khan::c_abi::imports_header(kir).map_err(|d| render(path, source, &d))?;
            write_output_atomically(out, header.as_bytes())?;
        }
        Some(format @ ("c-header" | "c-llvm" | "c-manifest")) => {
            let selected = options
                .exports
                .iter()
                .map(|(function, symbol)| khan::c_abi::Export {
                    function: function.clone(),
                    symbol: symbol.clone(),
                })
                .collect::<Vec<_>>();
            let artifact = match options.cpu {
                Some(plan) => khan::c_abi::generate_for_cpu(program, &selected, plan),
                None => khan::c_abi::generate(program, &selected),
            }
            .map_err(|d| render(path, source, &d))?;
            let text = match format {
                "c-header" => artifact.header(),
                "c-manifest" => artifact.manifest(),
                _ => artifact.llvm_ir(),
            };
            write_output_atomically(out, text.as_bytes())?;
        }
        Some("llvm") => {
            let ir = source_build_llvm(context, options, kir, wasm)?;
            let ir = match options.cpu {
                Some(plan) => {
                    khan::cpu_target::apply(&ir, plan)
                        .map_err(|d| render(path, source, &d))?
                        .ir
                }
                None => ir,
            };
            write_output_atomically(out, ir.as_bytes())?;
        }
        Some("cpu-manifest") => {
            let ir = khan::native::emit_verified_llvm(kir, Some("main"))
                .map_err(|d| render(path, source, &d))?;
            let plan = options.cpu.cloned().unwrap_or_default();
            let applied =
                khan::cpu_target::apply(&ir, &plan).map_err(|d| render(path, source, &d))?;
            write_output_atomically(out, applied.manifest.as_bytes())?;
        }
        Some("mlir") => {
            if wasm {
                return Err(
                    "MLIR emission currently supports the scalar/resource native profile".into(),
                );
            }
            let text = if program.profile().is_shared() {
                khan::mlir::emit_shared_with_driver(kir, Some("main"), options.mlir_driver)
            } else if program.profile().is_returned_loans() {
                khan::mlir::emit_returned_with_driver(kir, None, options.mlir_driver)
            } else {
                khan::mlir::emit(kir)
            }
            .map_err(|d| render(path, source, &d))?;
            write_output_atomically(out, text.as_bytes())?;
        }
        Some(other) => return Err(format!("unsupported emission format {other}")),
        None if wasm => build_source_wasm_executable(context, options, kir, out)?,
        None => build_source_native_executable(context, options, kir, out)?,
    }
    Ok(())
}
fn source_build_llvm(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    wasm: bool,
) -> Result<String, String> {
    let SourceProgram {
        path,
        source,
        program,
        ..
    } = *context;
    if options.native_views {
        khan::native::emit_views_llvm_with_limits(program, "main", options.native_view_limits)
            .map_err(|d| render(path, source, &d))
    } else if options.wasm_views {
        Ok(lexical_wasm_artifact(program, kir, options.exports, options.wasm_view_limits)?.0)
    } else if wasm && (khan::native::uses_partial_storage(kir) || program.profile().is_text_bytes())
    {
        let selection = wasm_export_selection(options.exports)?;
        wasm_contract_selected(program, kir, selection.as_ref())?;
        wasm_llvm_selected(program, kir, selection.as_ref())
    } else {
        khan::native::emit_verified_llvm(kir, if wasm { None } else { Some("main") })
            .map_err(|d| render(path, source, &d))
    }
}
fn build_source_wasm_executable(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram { input, program, .. } = *context;
    let filename = out
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Wasm output needs a UTF-8 basename")?;
    if filename.is_empty()
        || filename == "."
        || filename == ".."
        || !filename
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    {
        return Err(
            "Wasm artifact basename allows only ASCII letters, digits, underscore, dot and hyphen"
                .into(),
        );
    }
    if program.profile().is_data() && filename.len() > 255 {
        return Err("B003: Copy record Wasm artifact basename byte budget exceeded".into());
    }
    let manifest = out.with_extension("web.json");
    protect_source(input, &manifest)?;
    let selection = wasm_export_selection(options.exports)?;
    let (ir, abi_contract) = if options.wasm_views {
        lexical_wasm_artifact(program, kir, options.exports, options.wasm_view_limits)?
    } else {
        (
            wasm_llvm_selected(program, kir, selection.as_ref())?,
            wasm_contract_selected(program, kir, selection.as_ref())?,
        )
    };
    if program.profile().is_data() {
        // Validate the complete sidecar envelope before installing the
        // Wasm. Its checksum has a fixed 64-byte representation.
        wasm_manifest_text(filename, &"0".repeat(64), &abi_contract)?;
    }
    if matches!(options.wasm_features, Some(WasmFeatureRequest::Bundle)) {
        return build_wasm_feature_bundle(
            input,
            out,
            &ir,
            &abi_contract,
            program.profile().is_experimental(),
            options.gpu_kernels,
        );
    }
    if !options.gpu_kernels.is_empty() {
        return Err(
            "WD013: --gpu-kernel needs --wasm-feature-sets: only a web-dist carries a gpu section"
                .into(),
        );
    }
    let set = match options.wasm_features {
        Some(WasmFeatureRequest::One(set)) => set,
        _ => khan::wasm_features::FeatureSet::Mvp,
    };
    let abi_contract = wasm_contract_feature_set(&abi_contract, set)?;
    if program.profile().is_experimental() {
        let exports = wasm_contract_export_names(&abi_contract)?;
        wasm_build_selected(&ir, &abi_contract, out, Some(&exports), set)?;
    } else {
        wasm_build_selected(&ir, &abi_contract, out, None, set)?;
    }
    write_output_atomically(
        &manifest,
        wasm_manifest_selected(out, &abi_contract)?.as_bytes(),
    )?;
    Ok(())
}
/// The ABI record names the feature set of its module; only the scalar and
/// resource schema 1 profiles can carry an optional set.
fn wasm_contract_feature_set(
    contract: &str,
    set: khan::wasm_features::FeatureSet,
) -> Result<String, String> {
    use khan::wasm_features::FeatureSet;
    if set == FeatureSet::Mvp {
        return Ok(contract.to_owned());
    }
    if !contract.starts_with("{\"schema_version\":1,") {
        return Err(format!(
            "WF006: feature set {} supports only the scalar/resource profile; other profiles build the mvp baseline",
            set.name()
        ));
    }
    if set == FeatureSet::Threads && contract.contains("\"abi_version\":\"resource-wasm-0\"") {
        return Err("WF006: feature set threads supports only the scalar-wasm-0 ABI; resource programs build mvp and simd128".into());
    }
    Ok(contract.replacen(
        "\"feature_set\":\"mvp\"",
        &format!("\"feature_set\":\"{}\"", set.name()),
        1,
    ))
}
/// One artifact and package manifest per feature set plus the feature-set
/// manifest the probe-gated loader consumes.
fn build_wasm_feature_bundle(
    input: &Path,
    out: &Path,
    ir: &str,
    abi_contract: &str,
    experimental: bool,
    gpu_kernels: &[String],
) -> Result<(), String> {
    use khan::wasm_features::FeatureSet;
    let shaders = gpu_kernels
        .iter()
        .map(|request| gpu_kernel_shader(request))
        .collect::<Result<Vec<_>, _>>()?;
    let resource = abi_contract.contains("\"abi_version\":\"resource-wasm-0\"");
    let exports = if experimental {
        Some(wasm_contract_export_names(abi_contract)?)
    } else {
        None
    };
    let name = input
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("WD003: web-dist package name needs a UTF-8 source file stem")?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work =
        BuildDirectory::create(parent.join(format!(".khan-dist-work-{}-{nonce}", process::id())))?;
    let mut modules = Vec::new();
    for set in FeatureSet::ALL {
        if set == FeatureSet::Threads && resource {
            continue;
        }
        let contract = wasm_contract_feature_set(abi_contract, set)?;
        let wasm_path = work.0.join(format!("{name}.{}.wasm", set.name()));
        wasm_build_selected(ir, &contract, &wasm_path, exports.as_deref(), set)?;
        let bytes = fs::read(&wasm_path).map_err(|e| e.to_string())?;
        let sidecar =
            wasm_manifest_text("module.wasm", &khan::digest::sha256_hex(&bytes), &contract)?;
        let abi: serde_json::Value =
            serde_json::from_str(&sidecar).map_err(|_| "B003: invalid package manifest")?;
        modules.push(khan::web_dist::DistModule {
            feature_set: set,
            bytes,
            abi,
        });
    }
    let clang_version = Command::new("clang")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|text| text.lines().next().map(str::to_owned))
        .unwrap_or_default();
    khan::web_dist::write_web_dist(
        out,
        &khan::web_dist::DistRequest {
            name,
            modules,
            shaders,
            clang_version,
        },
    )?;
    Ok(())
}
/// One `--gpu-kernel <kernel.kh>[:<fallback entry>]`: compile the elementwise kernel with the checked GPU front end and
/// emit its WGSL and reflection exactly as `--target webgpu-wgsl` does; the web-dist lists them in the `gpu` section.
fn gpu_kernel_shader(request: &str) -> Result<khan::web_dist::DistShader, String> {
    let (path, fallback_entry) = match request.rsplit_once(':') {
        Some((path, name))
            if !path.is_empty()
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            (path, Some(name.to_owned()))
        }
        _ => (request, None),
    };
    let source =
        fs::read_to_string(path).map_err(|e| format!("cannot read GPU kernel {path}: {e}"))?;
    let schedule = khan::gpu::Schedule::default();
    let checked = khan::gpu::compile(&source, &khan::gpu::GpuLimits::default(), &schedule)
        .map_err(|d| render(path, &source, &d))?;
    let artifact = khan::gpu::emit(&checked, path).map_err(|d| render(path, &source, &d))?;
    let reflection: serde_json::Value =
        serde_json::from_str(&artifact.reflection).map_err(|_| "B003: invalid GPU reflection")?;
    let workgroup = reflection["workgroupSize"]
        .as_array()
        .and_then(|sizes| {
            let size = |i: usize| sizes.get(i)?.as_u64().and_then(|v| u32::try_from(v).ok());
            Some([size(0)?, size(1)?, size(2)?])
        })
        .ok_or("B003: GPU reflection has no workgroup size")?;
    Ok(khan::web_dist::DistShader {
        entry: checked.ir().name.clone(),
        wgsl: artifact.wgsl.into_bytes(),
        bindings: reflection["bindings"].as_array().map_or(0, Vec::len),
        reflection: artifact.reflection.into_bytes(),
        workgroup_size: workgroup,
        fallback_entry,
    })
}
fn wasm_contract_export_names(abi_contract: &str) -> Result<Vec<String>, String> {
    let contract: serde_json::Value =
        serde_json::from_str(abi_contract).map_err(|_| "B003: invalid generated ABI contract")?;
    contract["functions"]
        .as_object()
        .ok_or("B003: missing ABI functions")?
        .values()
        .map(|function| {
            function["export"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "B003: missing ABI export".to_string())
        })
        .collect()
}
fn build_source_native_executable(
    context: &SourceProgram<'_>,
    options: &SourceBuildOptions<'_>,
    kir: &khan::kir::VerifiedProgram,
    out: &Path,
) -> Result<(), String> {
    let SourceProgram {
        path,
        source,
        program,
        ..
    } = *context;
    let ir = if options.native_views {
        khan::native::emit_views_llvm_with_limits(program, "main", options.native_view_limits)
            .map_err(|d| render(path, source, &d))?
    } else if options.experimental {
        khan::native::emit_verified_llvm(kir, Some("main")).map_err(|d| render(path, source, &d))?
    } else {
        let text = if program.profile().is_shared() {
            khan::mlir::emit_shared_with_driver(kir, Some("main"), options.mlir_driver)
        } else if program.profile().is_returned_loans() {
            khan::mlir::emit_returned_with_driver(kir, Some("main"), options.mlir_driver)
        } else {
            khan::mlir::emit_with_entry(kir, Some("main"))
        }
        .map_err(|d| render(path, source, &d))?;
        options
            .mlir_driver
            .validate_and_translate(&text)
            .map_err(|d| render(path, source, &d))?
    };
    let imports = if (program.profile().is_data() || program.profile().is_shared())
        && options.link_c.is_empty()
        && !program
            .program()
            .functions
            .iter()
            .any(|f| f.kind == khan::ast::FunctionKind::ExternC)
        && khan::kir::foreign_prototypes(kir).is_empty()
    {
        String::new()
    } else {
        khan::c_abi::imports_header(kir).map_err(|d| render(path, source, &d))?
    };
    let ir = match options.cpu {
        Some(plan) => {
            let applied =
                khan::cpu_target::apply(&ir, plan).map_err(|d| render(path, source, &d))?;
            write_output_atomically(&out.with_extension("cpu.json"), applied.manifest.as_bytes())?;
            applied.ir
        }
        None => ir,
    };
    native_build(&ir, out, options.link_c, &imports, None, None)
}
fn amdgpu_build_command(
    input: &Path,
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    workgroup_size: Option<u32>,
    architecture: Option<String>,
    emit: Option<String>,
) -> Result<(), String> {
    use khan::amdgpu::{self, AmdArchitecture, AmdOptions};
    let architecture =
        AmdArchitecture::parse(architecture.as_deref().ok_or(
            "A001: amdgpu requires --gpu-arch gfx900|gfx90a|gfx942|gfx1030|gfx1100|gfx1201",
        )?)
        .map_err(|d| render(path, source, &d))?;
    let llvm_only = match emit.as_deref() {
        None => false,
        Some("llvm") => true,
        _ => return Err("amdgpu supports code objects or --emit llvm".into()),
    };
    let output = output.ok_or("amdgpu requires an output path")?;
    let extension = if llvm_only { "ll" } else { "hsaco" };
    if output.extension().and_then(|value| value.to_str()) != Some(extension) {
        return Err("amdgpu output extension must match emission (.hsaco or .ll)".into());
    }
    let reflection = output.with_extension("reflect.json");
    let receipt = output.with_extension("amdgpu.json");
    let destinations = [&output, &reflection, &receipt];
    for (index, destination) in destinations.iter().enumerate() {
        protect_source(input, destination)?;
        if fs::symlink_metadata(destination).is_ok() {
            return Err(format!(
                "AMDGPU output must be new: {}",
                destination.display()
            ));
        }
        for other in &destinations[..index] {
            protect_artifact_pair(other, destination)?;
        }
    }
    let kernel = khan::gpu::compile(
        source,
        &Default::default(),
        &khan::gpu::Schedule {
            workgroup_size: workgroup_size.unwrap_or(khan::gpu::Schedule::default().workgroup_size),
        },
    )
    .map_err(|d| render(path, source, &d))?;
    let artifact = amdgpu::emit(&kernel, &AmdOptions { architecture })
        .map_err(|d| render(path, source, &d))?;
    let compiled = if llvm_only {
        None
    } else {
        Some(
            artifact
                .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
                .map_err(|d| render(path, source, &d))?,
        )
    };
    if read_text(input, Limits::default().max_source_bytes)? != source {
        return Err("A003: kernel source changed during AMDGPU compilation".into());
    }
    let mut certificate = if let Some(compiled) = &compiled {
        compiled.certificate()
    } else {
        serde_json::json!({
            "schemaVersion": 1, "kind": "khan-amdgpu-llvm",
            "abiVersion": "elementwise-amdgpu-0",
            "architecture": architecture.name(),
            "llvmSha256": khan::digest::sha256_hex(artifact.llvm_ir().as_bytes()),
            "reflectionSha256": khan::digest::sha256_hex(artifact.reflection().as_bytes()),
            "qualification": "not-qualified"
        })
    };
    certificate["artifactPath"] = serde_json::json!(
        output
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("AMDGPU artifact basename must be UTF-8")?
    );
    certificate["reflectionPath"] = serde_json::json!(
        reflection
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("AMDGPU reflection basename must be UTF-8")?
    );
    let receipt_bytes = format!("{certificate}\n");
    let bytes = compiled.as_ref().map_or_else(
        || artifact.llvm_ir().as_bytes(),
        |compiled| compiled.code_object(),
    );
    write_private_debug_output(&output, bytes)?;
    write_private_debug_output(&reflection, artifact.reflection().as_bytes())?;
    write_private_debug_output(&receipt, receipt_bytes.as_bytes())?;
    println!(
        "built experimental {} (device execution unqualified)",
        output.display()
    );
    Ok(())
}
fn native_gpu_debug_command(
    input: &Path,
    path: &str,
    source: &str,
    bundle: &Path,
    workgroup_size: Option<u32>,
    architecture: Option<&str>,
) -> Result<(), String> {
    use khan::gpu::{NvidiaArchitecture, NvptxOptions, Schedule};
    protect_source(input, bundle)?;
    if fs::symlink_metadata(bundle).is_ok() {
        return Err("native GPU inspection directory must be new".into());
    }
    let architecture = NvidiaArchitecture::parse(
        architecture.ok_or("native GPU inspection requires explicit --gpu-arch")?,
    )
    .map_err(|d| render(path, source, &d))?;
    let kernel = khan::gpu::compile(
        source,
        &Default::default(),
        &Schedule {
            workgroup_size: workgroup_size.unwrap_or(Schedule::default().workgroup_size),
        },
    )
    .map_err(|d| render(path, source, &d))?;
    let artifact = khan::gpu::emit_nvptx_debug(&kernel, &NvptxOptions { architecture }, source)
        .map_err(|d| render(path, source, &d))?;
    let image = artifact
        .compile_ptx(Path::new("llc"))
        .and_then(|ptx| ptx.compile_cubin(Path::new("ptxas")))
        .map_err(|d| render(path, source, &d))?;
    let inspection = image
        .inspect_debug(Path::new("nvdisasm"))
        .map_err(|d| render(path, source, &d))?;
    if read_text(input, Limits::default().max_source_bytes)? != source {
        return Err("N002: kernel source changed during private native inspection".into());
    }
    image
        .publish_debug_bundle(bundle, &inspection)
        .map_err(|d| render(path, source, &d))?;
    println!(
        "built private native GPU inspection {} (device and profiler qualification pending)",
        bundle.display()
    );
    Ok(())
}

fn nvptx_build_command(
    input: &Path,
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    workgroup_size: Option<u32>,
    architecture: Option<String>,
    emit: Option<String>,
) -> Result<(), String> {
    use khan::gpu::{NvidiaArchitecture, NvptxOptions, Schedule};
    let architecture = NvidiaArchitecture::parse(
        architecture
            .as_deref()
            .ok_or("nvptx64 requires an explicit --gpu-arch sm_70|sm_80|sm_90|sm_120")?,
    )
    .map_err(|d| render(path, source, &d))?;
    let cubin_only = emit.as_deref() == Some("cubin");
    let llvm_only = match emit.as_deref() {
        None | Some("ptx" | "cubin") => false,
        Some("llvm") => true,
        _ => return Err("nvptx64 supports --emit ptx, cubin or llvm".into()),
    };
    let out = output.ok_or("nvptx64 requires an output path")?;
    let (reflection, receipt) = nvptx_build_destinations(input, &out, llvm_only, cubin_only)?;
    let schedule = Schedule {
        workgroup_size: workgroup_size.unwrap_or(Schedule::default().workgroup_size),
    };
    let (artifact, tile_image) = if khan::gpu_structured::uses_structured_profile(source) {
        let kernel =
            khan::gpu_structured::compile(source, &khan::gpu::GpuLimits::default(), &schedule)
                .map_err(|d| render(path, source, &d))?;
        (
            khan::gpu_structured::emit_nvptx(&kernel, &NvptxOptions { architecture })
                .map_err(|d| render(path, source, &d))?,
            false,
        )
    } else {
        match khan::gpu::compile(source, &Default::default(), &schedule) {
            Ok(kernel) => (
                khan::gpu::emit_nvptx(&kernel, &NvptxOptions { architecture })
                    .map_err(|d| render(path, source, &d))?,
                false,
            ),
            Err(d) if is_tile_matmul_word(&d) => (
                tile_nvptx_artifact(path, source, workgroup_size, architecture)?,
                true,
            ),
            Err(d) => return Err(render(path, source, &d)),
        }
    };
    let compiled = if llvm_only {
        None
    } else {
        Some(
            artifact
                .compile_ptx(Path::new("llc"))
                .map_err(|d| render(path, source, &d))?,
        )
    };
    let native_image = if cubin_only {
        Some(
            compiled
                .as_ref()
                .expect("native image requires sealed PTX")
                .compile_cubin(Path::new("ptxas"))
                .map_err(|d| render(path, source, &d))?,
        )
    } else {
        None
    };
    // Trusted tool execution may still change an input; publish no result from a stale snapshot.
    if read_text(input, Limits::default().max_source_bytes)? != source {
        return Err("N002: kernel source changed during native GPU compilation".into());
    }
    if let Some(image) = native_image {
        write_private_debug_output(&out, image.cubin())?;
        write_private_debug_output(&reflection, artifact.reflection().as_bytes())?;
        write_private_debug_output(&receipt, image.manifest().as_bytes())?;
        println!(
            "built experimental native-only CUDA image {} (qualification pending)",
            out.display()
        );
        if tile_image {
            println!("{TILE_IMAGE_NOTE}");
        }
        return Ok(());
    }
    let bytes = compiled
        .as_ref()
        .map_or(artifact.llvm_ir(), |c| c.ptx())
        .as_bytes();
    write_output_atomically(&out, bytes)?;
    write_output_atomically(&reflection, artifact.reflection().as_bytes())?;
    write_nvptx_receipt(
        architecture,
        llvm_only,
        &out,
        &reflection,
        &receipt,
        compiled.as_ref().map(|c| c.tool_identity()),
    )?;
    println!(
        "built experimental {} (device execution unqualified)",
        out.display()
    );
    if tile_image {
        println!("{TILE_IMAGE_NOTE}");
    }
    Ok(())
}

/// The elementwise compiler stops at a tile word with exactly this E0503 message; the build
/// then dispatches to the tile pipeline. Every other failure keeps its elementwise diagnostic.
fn is_tile_matmul_word(diagnostic: &Diagnostic) -> bool {
    diagnostic.code == "E0503"
        && diagnostic
            .message
            .strip_prefix("unsupported GPU word/call/collective: ")
            .is_some_and(|word| matches!(word, "gpu.tensor.matmul" | "gpu.tensor.matmul.relu"))
}

const TILE_IMAGE_NOTE: &str = "tile matmul image: fixed 64-lane 8x8 tile schedule; shape independent (extents are kernel scalars), bound to the source SHA-256";

/// Lower a `a b c gpu.tensor.matmul[.relu]` source to its sm_NN kernel image. The image does not
/// depend on the shape (M, N, K and batch are runtime scalar arguments), so a fixed 1x1x1
/// placeholder shape is used only to obtain a non-empty plan, which is the only plan that emits a
/// kernel. The schedule is fixed at 64 lanes, so only `--workgroup-size 64` is accepted.
fn tile_nvptx_artifact(
    path: &str,
    source: &str,
    workgroup_size: Option<u32>,
    architecture: khan::gpu::NvidiaArchitecture,
) -> Result<khan::gpu::NvptxArtifact, String> {
    use khan::gpu_tile_plan::{LANES, MatmulShape};
    if let Some(size) = workgroup_size
        && size != LANES
    {
        return Err(format!(
            "{path}: tile matmul images use the fixed {LANES}-lane schedule; --workgroup-size {size} is not supported (omit it or pass {LANES})"
        ));
    }
    let checked = khan::gpu_tile::compile(
        source,
        MatmulShape::rank2(1, 1, 1),
        &khan::gpu_collective_source::Limits::default(),
    )
    .map_err(|d| render(path, source, &d))?;
    let program = khan::gpu_tile_nvptx::lower_source(&checked, architecture)
        .map_err(|d| render(path, source, &d))?;
    program
        .kernels()
        .first()
        .cloned()
        .ok_or_else(|| format!("{path}: tile lowering produced no kernel"))
}
fn nvptx_build_destinations(
    input: &Path,
    out: &Path,
    llvm_only: bool,
    cubin_only: bool,
) -> Result<(PathBuf, PathBuf), String> {
    let extension = if llvm_only {
        "ll"
    } else if cubin_only {
        "cubin"
    } else {
        "ptx"
    };
    if out.extension().and_then(|s| s.to_str()) != Some(extension) {
        return Err("nvptx64 output extension must match emission (.ptx, .cubin or .ll)".into());
    }
    let reflection = out.with_extension(if cubin_only {
        "nv.cubin.reflect.json"
    } else {
        "nv.reflect.json"
    });
    let receipt = out.with_extension(if cubin_only {
        "nv.cubin.json"
    } else {
        "nv.json"
    });
    let destinations = [out, reflection.as_path(), receipt.as_path()];
    for (index, destination) in destinations.iter().enumerate() {
        protect_source(input, destination)?;
        if cubin_only && fs::symlink_metadata(destination).is_ok() {
            return Err(format!(
                "native CUDA output must be new: {}",
                destination.display()
            ));
        }
        for other in &destinations[..index] {
            protect_artifact_pair(other, destination)?;
        }
    }
    Ok((reflection, receipt))
}
fn write_nvptx_receipt(
    architecture: khan::gpu::NvidiaArchitecture,
    llvm_only: bool,
    out: &Path,
    reflection: &Path,
    receipt: &Path,
    identity: Option<&khan::gpu::NvptxToolIdentity>,
) -> Result<(), String> {
    let tool = identity
        .map(|t| {
            format!(
                "{{\"path\":{},\"version\":{},\"sha256\":{}}}",
                json_string(&t.path),
                json_string(&t.version),
                json_string(&t.sha256)
            )
        })
        .unwrap_or_else(|| "null".into());
    let basename = |p: &Path| {
        p.file_name()
            .and_then(|s| s.to_str())
            .map(str::to_owned)
            .ok_or("native GPU artifact basename must be UTF-8")
    };
    let record = format!(
        "{{\"schema_version\":1,\"kind\":\"khan-nvptx-package\",\"abi_version\":\"elementwise-nvptx-0\",\"experimental\":true,\"qualified\":false,\"architecture\":{},\"emission\":{},\"artifact\":{{\"path\":{},\"sha256\":{}}},\"reflection\":{{\"path\":{},\"sha256\":{}}},\"tool\":{tool}}}\n",
        json_string(architecture.name()),
        json_string(if llvm_only { "llvm" } else { "ptx" }),
        json_string(&basename(out)?),
        json_string(&hash_artifact(out)?),
        json_string(&basename(reflection)?),
        json_string(&hash_artifact(reflection)?)
    );
    write_output_atomically(receipt, record.as_bytes())
}
fn transpose_build_command(
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    shape: (u32, u32),
    reference_work: Option<u64>,
) -> Result<(), String> {
    let out = output.ok_or("transpose emission requires -o <package.json>")?;
    if out.extension().and_then(|s| s.to_str()) != Some("json") {
        return Err("transpose emission output must have .json extension".into());
    }
    protect_source(Path::new(path), &out)?;
    let mut limits = khan::gpu_transpose::SourceLimits::default();
    if let Some(work) = reference_work {
        limits.host.max_work = work;
    }
    let checked = khan::gpu_transpose::compile(source, shape.0, shape.1, &limits)
        .map_err(|d| render(path, source, &d))?;
    let artifact = khan::gpu_transpose::emit(&checked, &Default::default())
        .map_err(|d| render(path, source, &d))?;
    write_output_atomically(&out, artifact.package_bytes())?;
    println!(
        "built {} (sha256 {}; source-checked finite-f32 transpose; no device execution implied)",
        out.display(),
        artifact.sha256()
    );
    Ok(())
}

fn histogram_build_command(
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    (length, bins): (u32, u32),
    reference_work: Option<u64>,
) -> Result<(), String> {
    let out = output.ok_or("histogram emission requires -o <package.json>")?;
    if out.extension().and_then(|s| s.to_str()) != Some("json") {
        return Err("histogram emission output must have .json extension".into());
    }
    protect_source(Path::new(path), &out)?;
    let mut limits = khan::gpu_collective_source::Limits::default();
    if let Some(work) = reference_work {
        limits.host.max_work = work;
    }
    let checked = khan::gpu_histogram::compile(source, length, bins, &limits)
        .map_err(|d| render(path, source, &d))?;
    let artifact =
        khan::gpu_collective_wgsl::emit_histogram(checked.host_semantics(), &Default::default())
            .map_err(|d| render(path, source, &d))?;
    write_output_atomically(&out, artifact.package_bytes())?;
    println!(
        "built {} (sha256 {}; source-checked u32 histogram WGSL package; no device execution implied)",
        out.display(),
        artifact.sha256()
    );
    Ok(())
}

fn collective_dag_build_command(
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    logical_length: u32,
    reference_work: Option<u64>,
) -> Result<(), String> {
    let out = output.ok_or("collective emission requires -o <package.json>")?;
    if out.extension().and_then(|s| s.to_str()) != Some("json") {
        return Err("collective emission output must have .json extension".into());
    }
    protect_source(Path::new(path), &out)?;
    let mut limits = khan::gpu_collective_source::Limits::default();
    if let Some(work) = reference_work {
        limits.host.max_work = work;
    }
    let checked = khan::gpu_collective_source::compile(source, logical_length, &limits)
        .map_err(|d| render(path, source, &d))?;
    let artifact = khan::gpu_collective_source::emit(&checked, &Default::default())
        .map_err(|d| render(path, source, &d))?;
    write_output_atomically(&out, artifact.package_bytes())?;
    println!(
        "built {} (sha256 {}; source-checked modular WGSL package; no device execution implied)",
        out.display(),
        artifact.sha256()
    );
    Ok(())
}

fn gpu_build_command(
    input: &Path,
    path: &str,
    source: &str,
    output: Option<PathBuf>,
    workgroup_size: Option<u32>,
    private_map: Option<PathBuf>,
) -> Result<(), String> {
    let out = output.ok_or("GPU emission requires -o <output.wgsl>")?;
    if out.extension().and_then(|s| s.to_str()) != Some("wgsl") {
        return Err("GPU emission output must have .wgsl extension".into());
    }
    let reflection = out.with_extension("reflect.json");
    let receipt = out.with_extension("gpu.json");
    let mut paths = vec![out.as_path(), reflection.as_path(), receipt.as_path()];
    if let Some(map) = &private_map {
        paths.push(map.as_path());
    }
    for (index, destination) in paths.iter().enumerate() {
        protect_source(input, destination)?;
        for other in &paths[..index] {
            protect_artifact_pair(other, destination)?;
        }
    }
    let schedule = khan::gpu::Schedule {
        workgroup_size: workgroup_size.unwrap_or(khan::gpu::Schedule::default().workgroup_size),
    };
    let structured = khan::gpu_structured::uses_structured_profile(source);
    let artifact = if structured {
        let checked =
            khan::gpu_structured::compile(source, &khan::gpu::GpuLimits::default(), &schedule)
                .map_err(|d| render(path, source, &d))?;
        khan::gpu_structured::emit_wgsl(&checked, path).map_err(|d| render(path, source, &d))?
    } else {
        let checked = khan::gpu::compile(source, &khan::gpu::GpuLimits::default(), &schedule)
            .map_err(|d| render(path, source, &d))?;
        khan::gpu::emit(&checked, path).map_err(|d| render(path, source, &d))?
    };
    let abi_version = if structured {
        khan::gpu_structured::WGSL_ABI
    } else {
        "elementwise-wgsl-0"
    };
    write_output_atomically(&out, artifact.wgsl.as_bytes())?;
    write_output_atomically(&reflection, artifact.reflection.as_bytes())?;
    if let Some(map) = private_map {
        write_output_atomically(&map, artifact.private_source_map.as_bytes())?;
    }
    let shader_hash = hash_artifact(&out)?;
    let reflection_hash = hash_artifact(&reflection)?;
    let leaf = |p: &Path| {
        p.file_name()
            .and_then(|s| s.to_str())
            .map(json_string)
            .ok_or("GPU artifact filename must be UTF-8")
    };
    let package = format!(
        "{{\"schema_version\":1,\"kind\":\"khan-gpu-package\",\"experimental\":true,\"abi_version\":{},\"wgsl\":{{\"path\":{},\"sha256\":{}}},\"reflection\":{{\"path\":{},\"sha256\":{}}}}}\n",
        json_string(abi_version),
        leaf(&out)?,
        json_string(&shader_hash),
        leaf(&reflection)?,
        json_string(&reflection_hash),
    );
    write_output_atomically(&receipt, package.as_bytes())?;
    println!(
        "built {} and {} (experimental WGSL; no browser execution implied)",
        out.display(),
        reflection.display()
    );
    Ok(())
}

fn protect_artifact_pair(a: &Path, b: &Path) -> Result<(), String> {
    #[cfg(unix)]
    if let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b)) {
        use std::os::unix::fs::MetadataExt;
        if a.dev() == b.dev() && a.ino() == b.ino() {
            return Err("artifact destinations must not alias each other".into());
        }
    }
    let normalize = |p: &Path| -> Result<PathBuf, String> {
        if p.exists() {
            return fs::canonicalize(p).map_err(|e| e.to_string());
        }
        let parent = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Ok(fs::canonicalize(parent)
            .map_err(|e| e.to_string())?
            .join(p.file_name().ok_or("invalid artifact path")?))
    };
    if normalize(a)? == normalize(b)? {
        return Err("artifact destinations must be distinct".into());
    }
    Ok(())
}

fn read_text(path: &Path, max_bytes: usize) -> Result<String, String> {
    // Reject streams before open, which could otherwise wait indefinitely for a writer.
    if !fs::metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .is_file()
    {
        return Err("input must be a regular file".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Linux O_NONBLOCK also prevents a raced replacement with a FIFO from blocking.
        options.custom_flags(1 << 11);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("input must be a regular file".into());
    }
    if meta.len() > max_bytes as u64 {
        return Err("E0001: source byte limit exceeded".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > max_bytes {
        return Err("E0001: source byte limit exceeded".into());
    }
    String::from_utf8(bytes).map_err(|e| format!("cannot read UTF-8 input {}: {e}", path.display()))
}
fn developer_command(action: &str, args: &[String]) -> Result<(), String> {
    use khan::tooling::{self, SourceTest};
    let path = Path::new(args.first().ok_or_else(|| usage().to_string())?);
    match action {
        "new" => {
            let name = match &args[1..] {
                [] => path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("project path needs a UTF-8 basename")?,
                [key, name] if key == "--name" => name,
                _ => return Err("new accepts <directory> [--name <private-name>]".into()),
            };
            tooling::create_project(path, name).map_err(|d| d.to_string())?;
            println!("created private local package {}", path.display());
        }
        "fmt" => {
            let check = match &args[1..] {
                [] => false,
                [key] if key == "--check" => true,
                _ => {
                    return Err(
                        "fmt accepts <file.kh> [--check] and writes formatted text to stdout"
                            .into(),
                    );
                }
            };
            let source = read_text(path, Limits::default().max_source_bytes)?;
            let formatted = tooling::format_source(&source)
                .map_err(|d| render(&path.display().to_string(), &source, &d))?;
            if check {
                if formatted != source {
                    return Err("T003: source is not formatted".into());
                }
                println!("format checked {}", path.display());
            } else {
                print!("{formatted}");
            }
        }
        "test" => {
            let cases = match &args[1..] {
                [key] if key == "--doc" => {
                    let markdown = read_text(path, 4_194_304)?;
                    let report = tooling::run_doc_page(&markdown, &RunLimits::default())
                        .map_err(|d| d.to_string())?;
                    print!("{}", report.stdout);
                    eprint!("{}", report.stderr);
                    return report.failure.map_or(Ok(()), Err);
                }
                [key, expected] if key == "--expect" => vec![SourceTest {
                    name: path.display().to_string(),
                    source: read_text(path, Limits::default().max_source_bytes)?,
                    expected_output: read_text(
                        Path::new(expected),
                        RunLimits::default().max_output_bytes,
                    )?,
                }],
                _ => {
                    return Err(
                        "test requires <file.kh> --expect <stdout.txt> or <file.md> --doc".into(),
                    );
                }
            };
            let results = tooling::run_test_sources(&cases, &RunLimits::default());
            let mut failures = 0;
            for result in &results {
                if result.passed {
                    println!("PASS {} ({} steps)", result.name, result.steps.unwrap_or(0));
                } else {
                    failures += 1;
                    eprintln!(
                        "FAIL {}: {}",
                        result.name,
                        result
                            .diagnostic
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default()
                    );
                }
            }
            if failures != 0 {
                return Err(format!("{failures}/{} tests failed", results.len()));
            }
            println!("{} tests passed", results.len());
        }
        _ => unreachable!(),
    }
    Ok(())
}
fn wasm_build_selected(
    ir: &str,
    abi_contract: &str,
    output: &Path,
    exports: Option<&[String]>,
    set: khan::wasm_features::FeatureSet,
) -> Result<(), String> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work =
        BuildDirectory::create(parent.join(format!(".khan-wasm-{}-{nonce}", process::id())))?;
    let ll = work.0.join("module.ll");
    let wasm = work.0.join("module.wasm");
    fs::write(&ll, ir).map_err(|e| e.to_string())?;
    let mut command = Command::new("clang");
    command.args([
        "--target=wasm32-unknown-unknown",
        "-mcpu=mvp",
        "-O2",
        // Clang otherwise invokes an ambient wasm-opt when available. Its
        // function merging can alias distinct exported wrapper identities.
        // Keep LLVM optimization, with no implicit post-link transformer.
        "--no-wasm-opt",
        "-nostdlib",
        "-Wno-override-module",
        "-Wl,--no-entry",
        "-Wl,--allow-undefined",
        "-Wl,--initial-memory=2097152",
        "-Wl,--max-memory=16777216",
    ]);
    command.args(set.link_arguments());
    if abi_contract.starts_with("{\"schema_version\":4,")
        || abi_contract.starts_with("{\"schema_version\":5,")
        || abi_contract.starts_with("{\"schema_version\":6,")
        || abi_contract.starts_with("{\"schema_version\":7,")
    {
        // One maximum transaction frame must fit before ordinary nested calls.
        // Schema 1/2/3 retain their existing linker layout and emitted bytes.
        command.arg("-Wl,-z,stack-size=1048576");
    }
    if let Some(names) = exports {
        command.args(["-Wl,--export-memory", "-Wl,--export=__heap_base"]);
        for name in names {
            command.arg(format!("-Wl,--export={name}"));
        }
    } else {
        command.arg("-Wl,--export-all");
    }
    tool(command.arg(&ll).arg("-o").arg(&wasm), "Wasm link")?;
    let mut bytes = fs::read(&wasm).map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("B003: Wasm artifact byte budget exceeded".into());
    }
    khan::wasm_features::verify_module(&bytes, set)?;
    let name = b"khan.abi";
    let mut payload = Vec::new();
    wasm_u32(&mut payload, name.len() as u32);
    payload.extend_from_slice(name);
    payload.extend_from_slice(abi_contract.as_bytes());
    bytes.push(0);
    wasm_u32(
        &mut bytes,
        u32::try_from(payload.len()).map_err(|_| "B003: ABI payload overflow")?,
    );
    bytes.extend_from_slice(&payload);
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("B003: Wasm artifact byte budget exceeded".into());
    }
    let manifest: serde_json::Value =
        serde_json::from_str(abi_contract).map_err(|_| "B003: invalid ABI contract JSON")?;
    let mut host_paths = vec![work.0.to_string_lossy().into_owned()];
    host_paths.extend(
        fs::canonicalize(&work.0)
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
    );
    host_paths.extend(
        fs::canonicalize(parent)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| p.len() >= 8),
    );
    // Release gate (P009-T02): no artifact that breaks its pinned profile is ever written.
    khan::wasm_features::release_scan(
        &bytes,
        &manifest,
        &khan::wasm_features::ScanOptions {
            release: true,
            host_paths,
        },
    )?;
    fs::write(&wasm, bytes).map_err(|e| e.to_string())?;
    fs::rename(wasm, output).map_err(|e| e.to_string())?;
    Ok(())
}
fn wasm_u32(bytes: &mut Vec<u8>, mut value: u32) {
    loop {
        let lower = (value & 0x7f) as u8;
        value >>= 7;
        bytes.push(lower | if value != 0 { 0x80 } else { 0 });
        if value == 0 {
            break;
        }
    }
}
fn wasm_export_selection(
    exports: &[(String, String)],
) -> Result<Option<std::collections::BTreeMap<String, String>>, String> {
    Ok(if exports.is_empty() {
        None
    } else {
        let mut selected = std::collections::BTreeMap::new();
        for (function, public_name) in exports {
            if public_name.is_empty()
                || public_name.len() > 256
                || !public_name.as_bytes()[0].is_ascii_alphabetic()
                    && public_name.as_bytes()[0] != b'_'
                || !public_name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
            {
                return Err("B008: Wasm public names require 1..256 ASCII identifier bytes".into());
            }
            if selected
                .insert(public_name.clone(), function.clone())
                .is_some()
            {
                return Err("B008: duplicate Wasm public export name".into());
            }
        }
        let internal = selected.values().collect::<std::collections::BTreeSet<_>>();
        if internal.len() != selected.len() {
            return Err("B008: duplicate Wasm physical export mapping".into());
        }
        Some(selected)
    })
}

fn lexical_wasm_artifact(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    exports: &[(String, String)],
    limits: &khan::native::NativeViewLimits,
) -> Result<(String, String), String> {
    use khan::type_context::TypeDefinition as D;
    if program.type_context().has_shared_descriptors() {
        return Err("B008: Wasm contracts do not admit shared-family descriptors".into());
    }
    if limits.max_heap_bytes > 16777216
        || limits.max_owners > 4096
        || limits.max_views == 0
        || limits.max_views > 1024
        || limits.max_work > 262144
    {
        return Err("WV002: lexical Wasm ceilings exceed the fixed contract".into());
    }
    let selected = wasm_export_selection(exports)?.unwrap_or_else(|| {
        program
            .signatures()
            .iter()
            .filter(|(name, sig)| {
                kir.export_eligible(name)
                    && ((sig.outputs.len() <= 1
                        && sig.inputs.iter().chain(&sig.outputs).all(|t| t.is_scalar()))
                        || (name.as_str() == "main"
                            && sig.inputs.is_empty()
                            && sig.outputs.iter().any(|t| !t.is_scalar())))
            })
            .map(|(name, _)| (name.clone(), name.clone()))
            .collect()
    });
    let emission = khan::native::emit_views_wasm_llvm(
        program,
        &selected.values().cloned().collect::<Vec<_>>(),
    )
    .map_err(|d| d.to_string())?;
    let context = program.type_context();
    let ids = (0..context.len())
        .map(|index| {
            context
                .canonical_hash(
                    &context
                        .type_id(index)
                        .ok_or("WV003: invalid type reference")?,
                )
                .map(|hash| hash.iter().map(|b| format!("{b:02x}")).collect::<String>())
                .map_err(|e| e.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let fields = |items: &[khan::type_context::Field]| {
        items
            .iter()
            .map(|f| serde_json::json!({"name":f.name,"type":ids[f.ty]}))
            .collect::<Vec<_>>()
    };
    let mut types = Vec::with_capacity(context.len());
    for index in 0..context.len() {
        let ty = context.ground_type(index).map_err(|e| e.to_string())?;
        let mut item = serde_json::json!({"id":ids[index]});
        match context.definition_of(ty).map_err(|e| e.to_string())? {
            D::Primitive(t) => {
                item["kind"] = "primitive".into();
                item["name"] = t.to_string().into();
            }
            D::OwnedText => item["kind"] = "owned-text".into(),
            D::OwnedBytes => item["kind"] = "owned-bytes".into(),
            D::Record { identity, .. } | D::TaggedUnion { identity, .. } => {
                item["identity"] = serde_json::json!({
                    "source_sha256":identity.source_digest.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                    "declaration":identity.declaration,
                    "arguments":identity.arguments.iter().map(|i| &ids[*i]).collect::<Vec<_>>()
                });
                match context.definition_of(ty).map_err(|e| e.to_string())? {
                    D::Record {
                        fields: members, ..
                    } => {
                        item["kind"] = "record".into();
                        item["fields"] = serde_json::json!(fields(members));
                    }
                    D::TaggedUnion { variants, .. } => {
                        item["kind"] = "sum".into();
                        item["variants"] =
                            serde_json::json!(variants
                            .iter()
                            .map(|v| {
                                serde_json::json!({"name":v.name,"fields":fields(&v.fields)})
                            })
                            .collect::<Vec<_>>());
                    }
                    _ => unreachable!(),
                }
            }
            D::ProcessAtomic { .. } | D::ThreadAtomic { .. } => {
                return Err("B008: Wasm contracts do not admit numeric atomic descriptors".into());
            }
            D::LocalShared { .. }
            | D::LocalWeak { .. }
            | D::AtomicShared { .. }
            | D::AtomicWeak { .. }
            | D::LocalUpgrade { .. }
            | D::AtomicUpgrade { .. }
            | D::LocalUnwrap { .. }
            | D::AtomicUnwrap { .. } => {
                return Err("B008: Wasm contracts do not admit shared-family descriptors".into());
            }
        }
        types.push(item);
    }
    types.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let mut functions = serde_json::Map::new();
    for (public, internal) in &selected {
        let sig = &program.signatures()[internal];
        functions.insert(
            public.clone(),
            serde_json::json!({
                "export":khan::native::partial_wasm_export_symbol(internal),
                "inputs":sig.inputs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "outputs":if internal == "main" && sig.outputs.iter().any(|t| !t.is_scalar()) {
                    Vec::<String>::new()
                } else {
                    sig.outputs.iter().map(ToString::to_string).collect::<Vec<_>>()
                },
                "callable":true
            }),
        );
    }
    // Keep the schema/kind prefix stable for the sidecar envelope.
    let fields = serde_json::json!({
        "abi_version":"lexical-octets-wasm-v1","language_profile":program.profile().name(),
        "resource_mode":"lexical-extents-active-tag-product-v1","feature_set":"mvp",
        "max_memory_bytes":16777216,"max_resource_bytes":limits.max_heap_bytes,
        "max_resource_handles":limits.max_owners,"max_views":limits.max_views,
        "max_view_work":limits.max_work,"max_octet_work":8388608,"max_output_bytes":1048576,
        "ownership_contract":{"version":"lexical-octets-wasm-v1","layout_sha256":emission.layout_sha256,
            "max_roots":4096,"max_metadata_bytes":1048576,"max_transaction_bytes":1048576},
        "types":types,"functions":functions
    });
    let encoded = serde_json::to_string(&fields).map_err(|e| e.to_string())?;
    let contract = format!(
        "{{\"schema_version\":6,\"kind\":\"khan-wasm-abi\",{}",
        &encoded[1..]
    );
    if contract.len() > WASM_RECORD_ABI_BYTES {
        return Err("B003: lexical Wasm ABI byte budget exceeded".into());
    }
    Ok((emission.llvm_ir, contract))
}

fn wasm_llvm_selected(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    selection: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<String, String> {
    if !khan::native::uses_partial_storage(kir) && !program.profile().is_text_bytes() {
        return khan::native::emit_verified_llvm(kir, None).map_err(|d| d.to_string());
    }
    let exports = if let Some(selected) = selection {
        selected.values().cloned().collect()
    } else {
        program
            .signatures()
            .iter()
            .filter(|(name, sig)| {
                kir.export_eligible(name)
                    && sig.outputs.len() <= 1
                    && sig.inputs.iter().chain(&sig.outputs).all(|t| t.is_scalar())
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
    };
    (if program.profile().is_returned_loans() {
        khan::native::emit_returned_wasm_llvm(kir, &exports)
    } else if program.profile().is_text_bytes() {
        khan::native::emit_text_wasm_llvm(kir, &exports)
    } else {
        khan::native::emit_partial_wasm_llvm(kir, &exports)
    })
    .map(|emission| emission.llvm_ir)
    .map_err(|d| d.to_string())
}

fn wasm_contract_selected(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    selection: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<String, String> {
    if program.profile().is_cpu()
        || kir.program().profile.is_cpu()
        || !program.program().controls.is_empty()
        || !kir.program().controls.is_empty()
    {
        return Err("B008: CPU source has no admitted legacy Wasm ABI contract".into());
    }
    if program.type_context().has_shared_descriptors() {
        return Err("B008: Wasm contracts do not admit shared-family descriptors".into());
    }
    let records = program.profile().is_data();
    let partial = program.profile().is_text_bytes() || khan::native::uses_partial_storage(kir);
    if !records
        && kir
            .program()
            .types
            .types
            .iter()
            .any(|ty| !matches!(ty, khan::type_context::TypeDefinition::Primitive(_)))
    {
        return Err("B008: Wasm ABI schema does not yet admit nominal data descriptors".into());
    }
    if program
        .signatures()
        .values()
        .any(|sig| sig.inputs.len() > 4096 || sig.outputs.len() > 65536)
    {
        return Err("B003: Wasm package source signature budget exceeded".into());
    }
    let mut resources = false;
    for function in &kir.program().functions {
        for sort in function.inputs.iter().chain(&function.outputs) {
            let ty = sort
                .data()
                .ok_or("B008: control sorts cannot enter a legacy Wasm ABI contract")?;
            resources |= ty == khan::ast::Type::BufferI64;
        }
        for block in &function.blocks {
            match &block.terminator {
                khan::kir::Terminator::CpuInvoke { .. }
                | khan::kir::Terminator::CpuFailure { .. } => {
                    return Err(
                        "B008: CPU exception edges cannot enter a legacy Wasm ABI contract".into(),
                    );
                }
                khan::kir::Terminator::TagSwitch { .. }
                | khan::kir::Terminator::Jump(_)
                | khan::kir::Terminator::Branch { .. }
                | khan::kir::Terminator::Return(_)
                | khan::kir::Terminator::Trap { .. } => {}
            }
            for instruction in &block.instructions {
                if matches!(instruction.kind, khan::kir::InstructionKind::Cpu(_)) {
                    return Err(
                        "B008: CPU operations cannot enter a legacy Wasm ABI contract".into(),
                    );
                }
                for output in instruction.kind.outputs() {
                    let ty = output
                        .ty
                        .data()
                        .ok_or("B008: control outputs cannot enter a legacy Wasm ABI contract")?;
                    resources |= ty == khan::ast::Type::BufferI64;
                }
            }
        }
    }
    let selected = select_wasm_contract_exports(program, kir, selection, records, partial)?;
    if records {
        return wasm_record_contract_with_layout(program, kir, &selected, resources, partial);
    }
    wasm_scalar_contract(program, &selected, resources)
}
fn select_wasm_contract_exports(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    selection: Option<&std::collections::BTreeMap<String, String>>,
    records: bool,
    partial: bool,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let scalar_signature = |name: &str| {
        program.signatures().get(name).is_some_and(|sig| {
            sig.outputs.len() <= 1 && sig.inputs.iter().chain(&sig.outputs).all(|t| t.is_scalar())
        })
    };
    if records
        && !partial
        && program
            .signatures()
            .get("main")
            .is_some_and(|sig| !sig.inputs.is_empty() || !sig.outputs.is_empty())
    {
        return Err(
            "B008: Copy record Wasm main must have an empty input and output interface".into(),
        );
    }
    let selected = selection.cloned().unwrap_or_else(|| {
        program
            .signatures()
            .keys()
            .filter(|name| {
                program.profile() == khan::check::LanguageProfile::Legacy
                    || (kir.export_eligible(name) && (!records || scalar_signature(name)))
            })
            .map(|n| (n.clone(), n.clone()))
            .collect()
    });
    if selected
        .values()
        .any(|name| !program.signatures().contains_key(name))
    {
        return Err("B008: unknown Wasm export function".into());
    }
    if records && selected.values().any(|name| !scalar_signature(name)) {
        return Err(if partial { "B008: partial record Wasm exports require scalar inputs and at most one scalar result; aggregate/resource helpers remain internal" } else { "B008: Copy record Wasm exports require scalar inputs and at most one scalar result; aggregate/resource helpers remain internal" }.into());
    }
    if records && selected.keys().any(|name| name.len() > 256) {
        return Err("B008: Copy record Wasm public function name byte budget exceeded".into());
    }
    if program.profile().is_experimental()
        && selected.values().any(|name| !kir.export_eligible(name))
    {
        return Err(
            "F006: experimental Wasm exports require declared stack and effect interfaces".into(),
        );
    }
    Ok(selected)
}
fn wasm_record_contract_with_layout(
    program: &khan::check::CheckedProgram,
    kir: &khan::kir::VerifiedProgram,
    selected: &std::collections::BTreeMap<String, String>,
    resources: bool,
    partial: bool,
) -> Result<String, String> {
    let partial_digest = if partial {
        Some(
            (if program.profile().is_returned_loans() {
                khan::native::returned_wasm_layout_sha256(kir)
            } else if program.profile().is_text_bytes() {
                khan::native::text_wasm_layout_sha256(kir)
            } else {
                khan::native::partial_wasm_layout_sha256(kir)
            })
            .map_err(|d| d.to_string())?,
        )
    } else {
        None
    };
    let returned_digest = if program.profile().is_returned_loans() {
        Some(
            khan::returned_loan_identity::program_digest(kir, 16_777_216)
                .map_err(|error| {
                    format!("RL019: returned relationship identity rejected: {error:?}")
                })?
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    } else {
        None
    };
    wasm_record_contract(
        program,
        selected,
        resources,
        partial_digest,
        returned_digest,
    )
}
fn wasm_scalar_contract(
    program: &khan::check::CheckedProgram,
    selected: &std::collections::BTreeMap<String, String>,
    resources: bool,
) -> Result<String, String> {
    let abi = if resources {
        "resource-wasm-0"
    } else {
        "scalar-wasm-0"
    };
    let resource_fields = if resources {
        ",\"max_resource_bytes\":16777216,\"max_resource_handles\":4096"
    } else {
        ""
    };
    let functions=selected.iter().map(|(name,internal)|{
        let sig=&program.signatures()[internal];
        let symbol=format!("khan_{}",internal.bytes().map(|b|format!("{b:02x}")).collect::<String>());
        let inputs=sig.inputs.iter().map(|t|json_string(&t.to_string())).collect::<Vec<_>>().join(",");
        let outputs=sig.outputs.iter().map(|t|json_string(&t.to_string())).collect::<Vec<_>>().join(",");
        format!("{}:{{\"export\":{},\"inputs\":[{inputs}],\"outputs\":[{outputs}],\"callable\":{}}}",json_string(name),json_string(&symbol),sig.outputs.len()<=1 && sig.inputs.iter().chain(&sig.outputs).all(|t|t.is_scalar()))
    }).collect::<Vec<_>>().join(",");
    let contract = format!(
        "{{\"schema_version\":1,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"{abi}\",\"feature_set\":\"mvp\",\"max_memory_bytes\":16777216{resource_fields},\"functions\":{{{functions}}}}}"
    );
    if contract.len() > 1_048_576 {
        return Err("B003: Wasm source ABI byte budget exceeded".into());
    }
    Ok(contract)
}
/// Every append charges serialized bytes before copying. No descriptor tree or
/// replicated field-hash arrays are allocated beside the bounded output text.
struct WasmAbiText(String);
const WASM_RECORD_ABI_BYTES: usize = 1_048_576 - 512;
impl WasmAbiText {
    fn push(&mut self, text: &str) -> Result<(), String> {
        if text.len() > WASM_RECORD_ABI_BYTES - self.0.len() {
            return Err("B003: Wasm source ABI byte budget exceeded".into());
        }
        self.0.push_str(text);
        Ok(())
    }
    fn quoted(&mut self, text: &str) -> Result<(), String> {
        self.push("\"")?;
        for character in text.chars() {
            match character {
                '"' => self.push("\\\"")?,
                '\\' => self.push("\\\\")?,
                c if c < ' ' => self.push(&format!("\\u{:04x}", c as u32))?,
                c => {
                    let mut bytes = [0; 4];
                    self.push(c.encode_utf8(&mut bytes))?;
                }
            }
        }
        self.push("\"")
    }
}
fn wasm_record_contract(
    program: &khan::check::CheckedProgram,
    selected: &std::collections::BTreeMap<String, String>,
    resources: bool,
    partial_digest: Option<String>,
    returned_digest: Option<String>,
) -> Result<String, String> {
    let context = program.type_context();
    let ids = (0..context.len())
        .map(|index| {
            context
                .canonical_hash(
                    &context
                        .type_id(index)
                        .ok_or("B008: invalid type reference")?,
                )
                .map(|hash| hash.iter().map(|b| format!("{b:02x}")).collect::<String>())
                .map_err(|e| format!("B008: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut order = (0..context.len()).collect::<Vec<_>>();
    order.sort_by(|a, b| ids[*a].cmp(&ids[*b]));
    let owning = wasm_record_ownership(context)?;
    let mut out = WasmAbiText(String::new());
    write_wasm_record_header(
        program,
        resources,
        owning,
        &partial_digest,
        &returned_digest,
        &mut out,
    )?;
    out.push(",\"types\":[")?;
    for (position, index) in order.into_iter().enumerate() {
        if position > 0 {
            out.push(",")?;
        }
        write_wasm_record_type(program, &ids, index, owning, &mut out)?;
    }
    write_wasm_record_functions(program, selected, &partial_digest, &mut out)?;
    Ok(out.0)
}
fn wasm_record_ownership(context: &khan::type_context::TypeContext) -> Result<bool, String> {
    use khan::type_context::TypeDefinition;
    let owning = (0..context.len()).try_fold(false, |found, index| {
        let ty = context
            .ground_type(index)
            .map_err(|e| format!("B008: {e}"))?;
        let definition = context
            .definition_of(ty)
            .map_err(|e| format!("B008: {e}"))?;
        let owner = matches!(definition, TypeDefinition::Record { .. })
            && !context
                .capabilities_of(ty)
                .map_err(|e| format!("B008: {e}"))?
                .copy;
        if owner {
            context
                .ownership_shape(ty, Default::default())
                .map_err(|e| format!("B008: {e}"))?;
        }
        Ok::<_, String>(found || owner)
    })?;
    Ok(owning)
}
fn write_wasm_record_header(
    program: &khan::check::CheckedProgram,
    resources: bool,
    owning: bool,
    partial_digest: &Option<String>,
    returned_digest: &Option<String>,
    out: &mut WasmAbiText,
) -> Result<(), String> {
    if program.profile().is_returned_loans() {
        out.push("{\"schema_version\":7,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"returned-loans-wasm-v2\",\"language_profile\":\"returned-loans-experiment-0\",\"resource_mode\":")?;
    } else if program.profile().is_text_bytes() {
        out.push("{\"schema_version\":5,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"text-bytes-wasm-0\",\"language_profile\":\"text-bytes-experiment-0\",\"resource_mode\":")?;
    } else if partial_digest.is_some() {
        out.push("{\"schema_version\":4,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"partial-records-wasm-0\",\"language_profile\":\"data-types-experiment-0\",\"resource_mode\":")?;
    } else if owning {
        out.push("{\"schema_version\":3,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"owning-records-wasm-0\",\"language_profile\":\"data-types-experiment-0\",\"resource_mode\":")?;
    } else {
        out.push("{\"schema_version\":2,\"kind\":\"khan-wasm-abi\",\"abi_version\":\"copy-records-wasm-0\",\"language_profile\":\"data-types-experiment-0\",\"resource_mode\":")?;
    }
    out.quoted(if program.profile().is_returned_loans() {
        "returned-loans-records-v1"
    } else if program.profile().is_text_bytes() {
        "buffer-i64-octets-partial-records-v2"
    } else if partial_digest.is_some() {
        "buffer-i64-partial-records-v1"
    } else if owning {
        "buffer-i64-owned-records-v1"
    } else if resources {
        "buffer-i64-v0"
    } else {
        "none"
    })?;
    out.push(",\"feature_set\":\"mvp\",\"max_memory_bytes\":16777216")?;
    if resources || owning || program.profile().is_text_bytes() {
        out.push(",\"max_resource_bytes\":16777216,\"max_resource_handles\":4096")?;
    }
    if let Some(digest) = partial_digest {
        if program.profile().is_text_bytes() {
            out.push(",\"max_octet_work\":8388608,\"max_output_bytes\":1048576,\"ownership_contract\":{\"version\":\"text-bytes-records-v2\",\"layout_sha256\":")?;
        } else {
            out.push(
                ",\"ownership_contract\":{\"version\":\"partial-records-v1\",\"layout_sha256\":",
            )?;
        }
        out.quoted(digest)?;
        out.push(
            ",\"max_roots\":4096,\"max_metadata_bytes\":1048576,\"max_transaction_bytes\":1048576}",
        )?;
    }
    if let Some(digest) = returned_digest {
        out.push(",\"max_views\":1024,\"max_view_work\":8388608,\"returned_contract\":{\"version\":2,\"relationships_sha256\":")?;
        out.quoted(digest)?;
        out.push("}")?;
    }
    Ok(())
}
fn write_wasm_record_type(
    program: &khan::check::CheckedProgram,
    ids: &[String],
    index: usize,
    owning: bool,
    out: &mut WasmAbiText,
) -> Result<(), String> {
    use khan::type_context::TypeDefinition;
    let context = program.type_context();
    out.push("{\"id\":")?;
    out.quoted(&ids[index])?;
    let ty = context
        .ground_type(index)
        .map_err(|e| format!("B008: {e}"))?;
    match context
        .definition_of(ty)
        .map_err(|e| format!("B008: {e}"))?
    {
        TypeDefinition::Primitive(primitive) => {
            out.push(",\"kind\":\"primitive\",\"name\":")?;
            out.quoted(&primitive.to_string())?;
        }
        TypeDefinition::OwnedText if program.profile().is_text_bytes() => {
            out.push(",\"kind\":\"owned-text\"")?;
        }
        TypeDefinition::OwnedBytes if program.profile().is_text_bytes() => {
            out.push(",\"kind\":\"owned-bytes\"")?;
        }
        TypeDefinition::Record { identity, fields }
            if context.capabilities_of(ty).is_ok_and(|caps| caps.copy) || owning =>
        {
            out.push(",\"kind\":\"record\",\"identity\":{\"source_sha256\":")?;
            let digest = identity
                .source_digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            out.quoted(&digest)?;
            out.push(",\"declaration\":")?;
            out.quoted(&identity.declaration)?;
            out.push(",\"arguments\":[")?;
            for (i, child) in identity.arguments.iter().enumerate() {
                if i > 0 {
                    out.push(",")?;
                }
                out.quoted(&ids[*child])?;
            }
            out.push("]},\"fields\":[")?;
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(",")?;
                }
                out.push("{\"name\":")?;
                out.quoted(&field.name)?;
                out.push(",\"type\":")?;
                out.quoted(&ids[field.ty])?;
                out.push("}")?;
            }
            out.push("]")?;
        }
        _ => {
            return Err(
                "B008: Copy record Wasm admits only primitive and derived Copy record descriptors"
                    .into(),
            );
        }
    }
    out.push("}")?;
    Ok(())
}
fn write_wasm_record_functions(
    program: &khan::check::CheckedProgram,
    selected: &std::collections::BTreeMap<String, String>,
    partial_digest: &Option<String>,
    out: &mut WasmAbiText,
) -> Result<(), String> {
    out.push("],\"functions\":{")?;
    for (position, (name, internal)) in selected.iter().enumerate() {
        if position > 0 {
            out.push(",")?;
        }
        out.quoted(name)?;
        out.push(":{\"export\":")?;
        out.push("\"khan_")?;
        if partial_digest.is_some() {
            out.push("00")?;
        }
        for byte in internal.bytes() {
            out.push(&format!("{byte:02x}"))?;
        }
        out.push("\"")?;
        let sig = &program.signatures()[internal];
        for (key, types) in [("inputs", &sig.inputs), ("outputs", &sig.outputs)] {
            out.push(",")?;
            out.quoted(key)?;
            out.push(":[")?;
            for (position, ty) in types.iter().enumerate() {
                if position > 0 {
                    out.push(",")?;
                }
                out.quoted(&ty.to_string())?;
            }
            out.push("]")?;
        }
        out.push(",\"callable\":true}")?;
    }
    out.push("}}")?;
    Ok(())
}
fn json_string(text: &str) -> String {
    let mut escaped = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            c if c < ' ' => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped.push('"');
    escaped
}
fn wasm_manifest_selected(output: &Path, contract: &str) -> Result<String, String> {
    let checksum = hash_artifact(output)?;
    let filename = output
        .file_name()
        .and_then(|f| f.to_str())
        .ok_or("Wasm artifact filename must be UTF-8")?;
    wasm_manifest_text(filename, &checksum, contract)
}
fn wasm_manifest_text(filename: &str, checksum: &str, contract: &str) -> Result<String, String> {
    let schema = if contract.starts_with("{\"schema_version\":7,") {
        7
    } else if contract.starts_with("{\"schema_version\":6,") {
        6
    } else if contract.starts_with("{\"schema_version\":5,") {
        5
    } else if contract.starts_with("{\"schema_version\":4,") {
        4
    } else if contract.starts_with("{\"schema_version\":3,") {
        3
    } else if contract.starts_with("{\"schema_version\":2,") {
        2
    } else {
        1
    };
    let prefix = format!("{{\"schema_version\":{schema},\"kind\":\"khan-wasm-abi\",");
    let fields = contract
        .strip_prefix(&prefix)
        .and_then(|s| s.strip_suffix('}'))
        .ok_or("B003: invalid internal ABI contract")?;
    let manifest = format!(
        "{{\"schema_version\":{schema},\"kind\":\"khan-web-package\",\"experimental\":true,\"module\":{{\"path\":{},\"sha256\":{}}},{fields}}}\n",
        json_string(filename),
        json_string(checksum)
    );
    if schema >= 2 && manifest.len() > 1_048_576 {
        return Err("B003: Wasm package metadata byte budget exceeded".into());
    }
    Ok(manifest)
}
fn hash_artifact(output: &Path) -> Result<String, String> {
    let result = Command::new("sha256sum")
        .arg("--zero")
        .arg("--")
        .arg(output)
        .output()
        .map_err(|e| e.to_string())?;
    if !result.status.success() {
        return Err("cannot hash local artifact".into());
    }
    let checksum = String::from_utf8_lossy(&result.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    if checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid artifact checksum response".into());
    }
    Ok(checksum)
}
fn scalar(text: &str) -> Result<Value, String> {
    if text == "true" {
        return Ok(Value::Bool(true));
    }
    if text == "false" {
        return Ok(Value::Bool(false));
    }
    if let Some(x) = text.strip_suffix("i32") {
        return x
            .parse()
            .map(Value::I32)
            .map_err(|_| "invalid i32 argument".into());
    }
    if let Some(x) = text.strip_suffix("f32") {
        return x
            .parse()
            .map(Value::F32)
            .map_err(|_| "invalid f32 argument".into());
    }
    if let Some(x) = text.strip_suffix("f64") {
        return x
            .parse()
            .map(Value::F64)
            .map_err(|_| "invalid f64 argument".into());
    }
    text.strip_suffix("i64")
        .unwrap_or(text)
        .parse()
        .map(Value::I64)
        .map_err(|_| {
            "invalid scalar argument; use integer, bool, or a typed f32/f64 literal".into()
        })
}
fn render(path: &str, source: &str, diagnostic: &Diagnostic) -> String {
    let mut at = diagnostic.span.start.min(source.len());
    while !source.is_char_boundary(at) {
        at -= 1;
    }
    let prefix = &source[..at];
    let line = prefix.bytes().filter(|b| *b == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!(
        "{path}:{line}:{column}: {}: {}",
        diagnostic.code, diagnostic.message
    )
}
fn protect_source(input: &Path, output: &Path) -> Result<(), String> {
    #[cfg(unix)]
    if let (Ok(source), Ok(destination)) = (fs::metadata(input), fs::metadata(output)) {
        use std::os::unix::fs::MetadataExt;
        if source.dev() == destination.dev() && source.ino() == destination.ino() {
            return Err("refusing to overwrite source or its hard-link alias".into());
        }
    }
    let input = fs::canonicalize(input).map_err(|e| e.to_string())?;
    let output = if output.exists() {
        fs::canonicalize(output).map_err(|e| e.to_string())?
    } else {
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::canonicalize(parent)
            .map_err(|e| e.to_string())?
            .join(output.file_name().ok_or("invalid output path")?)
    };
    if input == output {
        return Err("refusing to overwrite source with build output".into());
    }
    Ok(())
}
fn write_output_atomically(output: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work =
        BuildDirectory::create(parent.join(format!(".khan-output-{}-{nonce}", process::id())))?;
    let temporary = work.0.join("output");
    fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    fs::rename(&temporary, output).map_err(|e| format!("cannot install {}: {e}", output.display()))
}
fn native_debug_basename(input: &Path) -> Result<String, String> {
    let basename = input
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("native debug source requires a UTF-8 basename")?;
    let safe = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
    let bytes = basename
        .bytes()
        .map(|byte| if safe(byte) { 1 } else { 3 })
        .sum::<usize>();
    if bytes == 0 || bytes > 255 || matches!(basename, "." | "..") {
        return Err("native debug sanitized source basename exceeds its 255-byte budget".into());
    }
    let mut result = String::with_capacity(bytes);
    for byte in basename.bytes() {
        if safe(byte) {
            result.push(byte as char);
        } else {
            use std::fmt::Write;
            write!(result, "_{byte:02X}").unwrap();
        }
    }
    Ok(result)
}
fn verify_native_debug_source(input: &Path, source: &str) -> Result<(), String> {
    if read_text(input, Limits::default().max_source_bytes)?.as_bytes() != source.as_bytes() {
        return Err(
            "ND001: native debug source changed during compilation; output not installed".into(),
        );
    }
    Ok(())
}
fn write_private_debug_output(output: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let work = BuildDirectory::create_private(
        parent.join(format!(".khan-debug-{}-{nonce}", process::id())),
    )?;
    let temporary = work.0.join("output.ll");
    fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    private_permissions(&temporary, 0o600)?;
    // Same-filesystem exclusive installation; an existing file or symlink is
    // never replaced, including one created after initial validation.
    fs::hard_link(&temporary, output)
        .map_err(|e| format!("cannot install new private debug output: {e}"))
}
#[cfg(unix)]
fn private_permissions(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())
}
#[cfg(not(unix))]
fn private_permissions(_path: &Path, _mode: u32) -> Result<(), String> {
    Err("private native debug output requires Unix permission semantics".into())
}
struct BuildDirectory(PathBuf);
impl BuildDirectory {
    #[cfg(unix)]
    fn create_private(path: PathBuf) -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        // Permissions apply in mkdir itself, never after a public staging window.
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
    #[cfg(not(unix))]
    fn create_private(_path: PathBuf) -> Result<Self, String> {
        Err("private native debug output requires Unix permission semantics".into())
    }
    fn create(path: PathBuf) -> Result<Self, String> {
        // Cleanup authority exists only after exclusive creation succeeds.
        fs::create_dir(&path).map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
}
impl Drop for BuildDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn native_build(
    ir: &str,
    output: &Path,
    c_sources: &[(PathBuf, String)],
    imports: &str,
    debug_source: Option<(&Path, &str)>,
    cross: Option<cross_target::CrossTarget>,
) -> Result<(), String> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let staging = parent.join(format!(".khan-build-{}-{nonce}", process::id()));
    let work = if debug_source.is_some() {
        BuildDirectory::create_private(staging)?
    } else {
        BuildDirectory::create(staging)?
    };
    let ll = work.0.join("program.ll");
    let runtime = work.0.join("runtime.rs");
    let archive = work.0.join("libkhan_runtime.a");
    let executable = work.0.join("program");
    // Source sharing has a separate private target ABI. Every producer/runtime
    // object must agree before linking; old target contracts remain unchanged.
    let shared_target = native_shared_target(ir, &work, c_sources, imports)?;
    let foreign_objects = compile_native_foreign_sources(&work, c_sources, imports)?;
    fs::write(&ll, ir).map_err(|e| e.to_string())?;
    stage_native_runtime(&work, &runtime)?;
    link_native_executable(
        &NativeLinkFiles {
            ll: &ll,
            runtime: &runtime,
            archive: &archive,
            executable: &executable,
        },
        &foreign_objects,
        shared_target.as_ref(),
        debug_source.is_some(),
        cross,
    )?;
    let cross_record = match cross {
        Some(target) => {
            let sysroot = cross_target::resolve_sysroot(target, "rustc")?;
            let digest = |path: &Path| {
                fs::read(path)
                    .map(|bytes| khan::digest::sha256_hex(&bytes))
                    .map_err(|e| format!("cross record: cannot read {}: {e}", path.display()))
            };
            Some(cross_target::record(
                target,
                &sysroot,
                "clang",
                "rustc",
                &digest(&executable)?,
                &digest(&ll)?,
                &digest(&archive)?,
            )?)
        }
        None => None,
    };
    for (original, text) in c_sources {
        if read_text(original, Limits::default().max_source_bytes)? != *text {
            return Err(
                "B004: C source changed during local compilation; output not installed".into(),
            );
        }
    }
    if let Some((input, source)) = debug_source {
        verify_native_debug_source(input, source)?;
        private_permissions(&executable, 0o700)?;
        fs::hard_link(&executable, output)
            .map_err(|e| format!("cannot install new private native debug executable: {e}"))?;
    } else {
        fs::rename(&executable, output).map_err(|e| format!("cannot install local output: {e}"))?;
    }
    if let Some(record) = cross_record {
        let mut record_path = output.as_os_str().to_owned();
        record_path.push(".target.json");
        write_output_atomically(Path::new(&record_path), record.as_bytes())?;
    }
    Ok(())
}
fn native_target_directive(text: &str, name: &str) -> Result<String, String> {
    let prefix = format!("{name} = \"");
    let mut values = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix(&prefix))
        .filter_map(|line| line.strip_suffix('"'));
    let value = values
        .next()
        .filter(|value| !value.is_empty() && value.len() <= 4096)
        .ok_or_else(|| format!("B008: shared target is missing exact {name}"))?;
    if values.next().is_some()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
    {
        return Err(format!("B008: invalid shared {name}"));
    }
    Ok(value.to_owned())
}
fn native_shared_target(
    ir: &str,
    work: &BuildDirectory,
    c_sources: &[(PathBuf, String)],
    imports: &str,
) -> Result<Option<(String, String)>, String> {
    if !ir.contains("@khan_shared_invocation_open_v1") {
        return Ok(None);
    }
    if !c_sources.is_empty() || !imports.is_empty() {
        return Err("B008: shared source has no foreign C ABI contract".into());
    }
    let triple = native_target_directive(ir, "target triple")?;
    let layout = native_target_directive(ir, "target datalayout")?;
    // Ask the actual Rust target producer, rather than assuming host cfg or
    // accepting Clang's module-override warning as target agreement.
    let probe_source = work.0.join("shared-target-probe.rs");
    let probe_llvm = work.0.join("shared-target-probe.ll");
    fs::write(
        &probe_source,
        "#![no_std]\n#[unsafe(no_mangle)] pub extern \"C\" fn khan_shared_target_probe(value: usize) -> usize { value }\n",
    )
    .map_err(|error| format!("shared target probe staging failed: {error}"))?;
    tool(
        Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg(&probe_source)
            .args([
                "--crate-name",
                "khan_shared_target_probe",
                "--crate-type=lib",
                "--edition=2024",
                "--emit=llvm-ir",
                "-C",
                "panic=abort",
                "--target",
            ])
            .arg(&triple)
            .arg("-o")
            .arg(&probe_llvm),
        "shared Rust target agreement",
    )?;
    let probe = read_text(&probe_llvm, 1_048_576)?;
    if native_target_directive(&probe, "target triple")? != triple
        || native_target_directive(&probe, "target datalayout")? != layout
    {
        return Err("B008: shared LLVM and Rust runtime target triple/DataLayout disagree".into());
    }
    Ok(Some((triple, layout)))
}
fn compile_native_foreign_sources(
    work: &BuildDirectory,
    c_sources: &[(PathBuf, String)],
    imports: &str,
) -> Result<Vec<PathBuf>, String> {
    let imports_header = work.0.join("khan-imports.h");
    fs::write(&imports_header, imports).map_err(|e| e.to_string())?;
    let mut foreign_objects = Vec::new();
    for (index, (_, text)) in c_sources.iter().enumerate() {
        let source = work.0.join(format!("foreign-{index}.c"));
        let object = work.0.join(format!("foreign-{index}.o"));
        fs::write(&source, text).map_err(|e| e.to_string())?;
        tool(
            Command::new("clang")
                .args([
                    "-std=c11",
                    "-O2",
                    "-Werror=implicit-function-declaration",
                    "-include",
                ])
                .arg(&imports_header)
                .arg("-c")
                .arg(&source)
                .arg("-o")
                .arg(&object),
            "C import prototype/compile",
        )?;
        foreign_objects.push(object);
    }
    Ok(foreign_objects)
}
fn stage_native_runtime(work: &BuildDirectory, runtime: &Path) -> Result<(), String> {
    fs::write(runtime, include_str!("../runtime/native.rs")).map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("buffers.rs"),
        include_str!("../runtime/buffers.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("buffer_heap.rs"),
        include_str!("../runtime/buffer_heap.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("octet_heap.rs"),
        include_str!("../runtime/octet_heap.rs"),
    )
    .map_err(|e| format!("native octet runtime staging failed: {e}"))?;
    fs::write(
        work.0.join("octet_views.rs"),
        include_str!("../runtime/octet_views.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("partial_runtime.rs"),
        include_str!("../runtime/partial_runtime.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("returned_record_storage.rs"),
        include_str!("../runtime/returned_record_storage.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("returned_views.rs"),
        include_str!("../runtime/returned_views.rs"),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        work.0.join("shared_native.rs"),
        include_str!("../runtime/shared_native.rs"),
    )
    .map_err(|e| format!("native shared runtime staging failed: {e}"))?;
    fs::write(
        work.0.join("shared_kernel.rs"),
        include_str!("../runtime/shared_kernel.rs"),
    )
    .map_err(|e| format!("shared kernel staging failed: {e}"))?;
    Ok(())
}
struct NativeLinkFiles<'a> {
    ll: &'a Path,
    runtime: &'a Path,
    archive: &'a Path,
    executable: &'a Path,
}
fn link_native_executable(
    files: &NativeLinkFiles<'_>,
    foreign_objects: &[PathBuf],
    shared_target: Option<&(String, String)>,
    debug: bool,
    cross: Option<cross_target::CrossTarget>,
) -> Result<(), String> {
    let NativeLinkFiles {
        ll,
        runtime,
        archive,
        executable,
    } = *files;
    let shared = shared_target.is_some();
    let mut rustc = Command::new(if shared {
        std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into())
    } else {
        "rustc".into()
    });
    rustc.arg(runtime).args([
        "--crate-type=staticlib",
        "--edition=2024",
        "-C",
        "panic=abort",
        "-O",
        "-o",
    ]);
    rustc.arg(archive);
    if let Some(target) = cross {
        // The staging directory name carries a per-build nonce: remap it so the runtime archive
        // (and the executable) are a function of the inputs, not of where they were built.
        let staging = runtime.parent().unwrap_or(Path::new("."));
        rustc.arg("--target").arg(target.triple()).arg(format!(
            "--remap-path-prefix={}=/khan-build",
            staging.display()
        ));
    }
    if let Some((triple, layout)) = shared_target {
        rustc
            .arg("--target")
            .arg(triple)
            .env("KHAN_SHARED_TARGET_TRIPLE", triple)
            .env("KHAN_SHARED_TARGET_DATALAYOUT", layout);
    }
    tool(&mut rustc, "native runtime")?;
    if debug {
        // Rust's precompiled standard-library archive carries unrelated DWARF.
        // This contract debugs Khan only. Remove runtime debug sections BEFORE
        // linking, retaining all code/symbols/unwind data and all Khan metadata.
        // Never strip the final executable or its separately compiled Khan IR.
        tool(
            Command::new("llvm-objcopy")
                .arg("--strip-debug")
                .arg(archive),
            "native debug runtime archive debuginfo isolation",
        )?;
    }
    if let Some(target) = cross {
        // Clang driving LLD against an explicit, digested sysroot: nothing from the host's
        // libc, loader or linker search path is consulted.
        let sysroot = cross_target::resolve_sysroot(target, "rustc")?;
        return tool(
            &mut cross_target::link_command(target, &sysroot, "clang", ll, archive, executable),
            "cross native link",
        );
    }
    let mut clang = Command::new(if shared {
        std::env::var_os("KHAN_CLANG").unwrap_or_else(|| "clang".into())
    } else {
        "clang".into()
    });
    if debug {
        clang.args(["-O0", "-g"]);
    } else {
        clang.arg("-O2");
    }
    // The baseline CPU is named, not inherited from the driver's default.
    if shared_target.is_none() && cfg!(target_arch = "x86_64") {
        clang.arg("-march=x86-64");
    }
    if let Some((triple, _)) = shared_target {
        clang.arg(format!("--target={triple}"));
        clang.arg("-Werror=override-module");
    } else {
        clang.arg("-Wno-override-module");
    }
    tool(
        clang
            .arg(ll)
            .arg(archive)
            .args(foreign_objects)
            .args(["-ldl", "-lpthread", "-lm", "-o"])
            .arg(executable),
        "native link",
    )?;
    Ok(())
}
fn tool(command: &mut Command, stage: &str) -> Result<(), String> {
    let result = command
        .output()
        .map_err(|e| format!("{stage}: cannot start tool: {e}"))?;
    if result.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{stage} failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ))
    }
}

#[cfg(test)]
mod wasm_abi_tests {
    use super::WasmAbiText;

    #[test]
    fn record_abi_serialized_byte_bound_charges_before_append() {
        let mut out = WasmAbiText(String::new());
        out.push(&"x".repeat(super::WASM_RECORD_ABI_BYTES)).unwrap();
        let retained = out.0.len();
        assert!(out.push("y").unwrap_err().contains("B003"));
        assert_eq!(out.0.len(), retained);
        assert!(out.0.bytes().all(|b| b == b'x'));
        let mut escaped = WasmAbiText("x".repeat(super::WASM_RECORD_ABI_BYTES - 4));
        escaped.quoted("é").unwrap();
        assert_eq!(escaped.0.len(), super::WASM_RECORD_ABI_BYTES);
        let mut overflow = WasmAbiText("x".repeat(super::WASM_RECORD_ABI_BYTES - 3));
        assert!(overflow.quoted("\n").unwrap_err().contains("B003"));
        assert_eq!(overflow.0.len(), super::WASM_RECORD_ABI_BYTES - 2);
        let mut quoting = WasmAbiText(String::new());
        quoting.quoted("\"\\\n").unwrap();
        assert_eq!(
            serde_json::from_str::<String>(&quoting.0).unwrap(),
            "\"\\\n"
        );
    }

    #[test]
    fn record_manifest_envelope_reservation_covers_maximum_filename() {
        let prefix = "{\"schema_version\":2,\"kind\":\"khan-wasm-abi\",\"note\":\"";
        let suffix = "\"}";
        let contract = format!(
            "{prefix}{}{suffix}",
            "x".repeat(super::WASM_RECORD_ABI_BYTES - prefix.len() - suffix.len())
        );
        let manifest =
            super::wasm_manifest_text(&"x".repeat(255), &"0".repeat(64), &contract).unwrap();
        assert!(manifest.len() <= 1_048_576);
        assert!(serde_json::from_str::<serde_json::Value>(&manifest).is_ok());
        let oversized = format!(
            "{prefix}{}{suffix}",
            "x".repeat(1_048_576 - prefix.len() - suffix.len())
        );
        assert!(
            super::wasm_manifest_text(&"x".repeat(255), &"0".repeat(64), &oversized)
                .unwrap_err()
                .contains("B003")
        );
    }
}
