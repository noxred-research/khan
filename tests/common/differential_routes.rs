//! Execution routes for the differential corpus.
//!
//! Every route consumes the same source text. The reference evaluator is the
//! baseline; each other route either admits the program and must agree on
//! stdout, trap code and resource cleanup, or refuses it with a recorded code.
//! Nothing here decides well-typedness: the real checker runs first.
#![allow(dead_code)]

use super::differential_gen::{Body, Expr, Family, Program, Rendered, Site, Stmt, Ty};
use khan::{
    check::LanguageProfile,
    eval::{RunLimits, Value},
    source::{Limits, Span},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Route {
    NativeLlvm,
    TextMlir,
    OrcJit,
    Wasm,
}
impl Route {
    pub const ALL: [Route; 4] = [
        Route::NativeLlvm,
        Route::TextMlir,
        Route::OrcJit,
        Route::Wasm,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Route::NativeLlvm => "native-llvm-aot",
            Route::TextMlir => "text-mlir-aot",
            Route::OrcJit => "orc-checked-jit",
            Route::Wasm => "wasm32-web",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ran {
        stdout: String,
        /// `Rxxx` trap/diagnostic code when execution stopped abnormally.
        trap: Option<String>,
        /// Live resources observed after the program ended.
        leaked: bool,
    },
    Refused {
        code: String,
        message: String,
    },
}
impl Outcome {
    pub fn is_refused(&self) -> bool {
        matches!(self, Outcome::Refused { .. })
    }
    pub fn summary(&self) -> String {
        match self {
            Outcome::Ran {
                stdout,
                trap,
                leaked,
            } => format!(
                "ran:{}:{}{}",
                &khan::digest::sha256_hex(stdout.as_bytes())[..16],
                trap.as_deref().unwrap_or("ok"),
                if *leaked { ":LEAK" } else { "" }
            ),
            Outcome::Refused { code, .. } => format!("refused:{code}"),
        }
    }
}

// ------------------------------------------------------------------ workspace

pub struct Workspace {
    base: PathBuf,
    runtime: PathBuf,
    cli: PathBuf,
}
fn base_directory() -> PathBuf {
    std::env::temp_dir().join(format!("khan-differential-{}", std::process::id()))
}
extern "C" fn remove_base_directory() {
    let _ = fs::remove_dir_all(base_directory());
}
static WORKSPACE: LazyLock<Workspace> = LazyLock::new(|| {
    let base = base_directory();
    fs::create_dir_all(&base).unwrap();
    // The test harness leaves through exit(), which runs this handler.
    assert_eq!(unsafe { libc::atexit(remove_base_directory) }, 0);
    let runtime = base.join("runtime.a");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let built = Command::new("rustc")
        .arg(root.join("runtime/native.rs"))
        .args([
            "--crate-type=staticlib",
            "--edition=2024",
            "-C",
            "panic=abort",
            "-O",
            "-o",
        ])
        .arg(&runtime)
        .output()
        .unwrap();
    assert!(built.status.success(), "runtime build failed: {built:?}");
    fs::write(
            base.join("observe.c"),
            "#include <stdint.h>\n#include <stdlib.h>\nextern uint64_t khan_runtime_live_buffer_bytes(void);\nextern uint64_t khan_runtime_live_buffer_handles(void);\nstatic void observe(void){if(khan_runtime_live_buffer_bytes()||khan_runtime_live_buffer_handles())_Exit(90);}\n__attribute__((constructor)) static void start(void){if(atexit(observe))_Exit(91);}\n",
        )
        .unwrap();
    Workspace {
        base,
        runtime,
        cli: PathBuf::from(env!("CARGO_BIN_EXE_khan")),
    }
});
static NEXT: AtomicUsize = AtomicUsize::new(0);

pub fn workspace() -> &'static Workspace {
    &WORKSPACE
}
impl Workspace {
    fn case_dir(&self) -> PathBuf {
        let dir = self
            .base
            .join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
        fs::create_dir(&dir).unwrap();
        dir
    }
}

pub fn profile_of(family: Family) -> LanguageProfile {
    match family {
        Family::Scalar | Family::Buffer => LanguageProfile::Legacy,
        Family::Record => LanguageProfile::DataTypesExperiment0,
    }
}
pub fn compile(source: &str, family: Family) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    match family {
        Family::Record => {
            khan::compile_with_profile(source, &Limits::default(), profile_of(family))
        }
        _ => khan::compile(source),
    }
}

// ------------------------------------------------------------------ the routes

fn generous_limits() -> RunLimits {
    RunLimits {
        max_steps: 100_000_000,
        max_call_depth: 128,
        max_output_bytes: 8 * 1024 * 1024,
        ..RunLimits::default()
    }
}

pub struct Reference {
    pub outcome: Outcome,
    /// Reference diagnostic when execution trapped; this is the source-map anchor.
    pub diagnostic: Option<khan::Diagnostic>,
}
pub fn run_reference(checked: &khan::CheckedProgram) -> Reference {
    let mut out = Vec::new();
    let result =
        khan::eval::execute_with_writer(checked, "main", vec![], &generous_limits(), &mut out);
    let stdout = String::from_utf8(out).expect("reference output is UTF-8");
    match result {
        Ok(_) => Reference {
            outcome: Outcome::Ran {
                stdout,
                trap: None,
                leaked: false,
            },
            diagnostic: None,
        },
        Err(d) => Reference {
            outcome: Outcome::Ran {
                stdout,
                trap: Some(d.code.to_string()),
                leaked: false,
            },
            diagnostic: Some(d),
        },
    }
}

fn link_and_run(llvm: &str) -> Outcome {
    let ws = workspace();
    let dir = ws.case_dir();
    let ll = dir.join("main.ll");
    let exe = dir.join("main");
    fs::write(&ll, llvm).unwrap();
    let assembled = Command::new("llvm-as")
        .arg(&ll)
        .arg("-o")
        .arg(dir.join("main.bc"))
        .output()
        .unwrap();
    if !assembled.status.success() {
        let outcome = Outcome::Ran {
            stdout: String::new(),
            trap: Some(format!(
                "llvm-as-rejected:{}",
                String::from_utf8_lossy(&assembled.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
            )),
            leaked: false,
        };
        let _ = fs::remove_dir_all(&dir);
        return outcome;
    }
    let built = Command::new("clang")
        .args(["-O2", "-Wno-override-module"])
        .arg(&ll)
        .arg(ws.base.join("observe.c"))
        .arg(&ws.runtime)
        .args(["-ldl", "-lpthread", "-lm", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "clang failed: {built:?}");
    let run = Command::new(&exe).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&run.stderr).into_owned();
    let (trap, leaked) = match run.status.code() {
        Some(0) => (None, false),
        Some(90) => (None, true),
        Some(1) => match stderr.split(':').next() {
            Some(code) if code.len() == 4 && code.starts_with('R') => {
                (Some(code.to_string()), false)
            }
            _ => (
                Some(format!("exit1:{}", stderr.lines().next().unwrap_or(""))),
                false,
            ),
        },
        other => (Some(format!("abnormal-exit:{other:?}")), false),
    };
    Outcome::Ran {
        stdout,
        trap,
        leaked,
    }
}

pub fn run_native_llvm(checked: &khan::CheckedProgram) -> Outcome {
    match khan::native::emit_llvm(checked, Some("main")) {
        Ok(llvm) => link_and_run(&llvm),
        Err(d) => Outcome::Refused {
            code: d.code.to_string(),
            message: d.message,
        },
    }
}

pub fn run_text_mlir(checked: &khan::CheckedProgram) -> Outcome {
    let refuse = |d: khan::Diagnostic| Outcome::Refused {
        code: d.code.to_string(),
        message: d.message,
    };
    let ir = match khan::kir::lower(checked) {
        Ok(ir) => ir,
        Err(d) => return refuse(d),
    };
    let text = match khan::mlir::emit_with_entry(&ir, Some("main")) {
        Ok(t) => t,
        Err(d) => return refuse(d),
    };
    match khan::mlir::Driver::local().validate_and_translate(&text) {
        Ok(llvm) => link_and_run(&llvm),
        Err(d) => refuse(d),
    }
}

thread_local! {
    static JIT: khan::jit::ScalarJit = khan::jit::ScalarJit::load_pinned_local_llvm().expect("pinned local LLVM for ORC");
}
pub struct JitRun {
    pub outcome: Outcome,
    pub span: Option<Span>,
}
pub fn run_jit(checked: &khan::CheckedProgram) -> JitRun {
    JIT.with(|jit| {
        let function = match jit.compile(checked, "main") {
            Ok(f) => f,
            Err(d) => {
                return JitRun {
                    outcome: Outcome::Refused {
                        code: d.code.to_string(),
                        message: d.message,
                    },
                    span: None,
                };
            }
        };
        let mut out = Vec::new();
        let result = function.run_with_writer(&[] as &[Value], &generous_limits(), &mut out);
        match result {
            Ok(r) => JitRun {
                outcome: Outcome::Ran {
                    stdout: String::from_utf8(out).unwrap(),
                    trap: None,
                    leaked: r.live_buffer_bytes != 0 || r.live_buffer_handles != 0,
                },
                span: None,
            },
            Err(e) => JitRun {
                outcome: Outcome::Ran {
                    stdout: String::from_utf8(out).unwrap(),
                    trap: Some(e.diagnostic.code.to_string()),
                    leaked: e.live_buffer_bytes != 0 || e.live_buffer_handles != 0,
                },
                span: Some(e.diagnostic.span),
            },
        }
    })
}

const WASM_HOST: &str = "import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';\
const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));\
const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));const bytes=await readFile(process.argv[2]);\
let output='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>output+=t});\
let code=null;try{runtime.call('main')}catch(e){code=e.code??('js:'+e.message)}\
let leaked=false;if(typeof runtime.snapshot==='function'){const s=runtime.snapshot();leaked=Boolean(s.resource_bytes||s.resource_handles)}\
process.stdout.write(JSON.stringify({output,code,leaked}));if(typeof runtime.dispose==='function')runtime.dispose();";

pub fn run_wasm(source: &str, family: Family) -> Outcome {
    let ws = workspace();
    let dir = ws.case_dir();
    let input = dir.join("program.kh");
    let wasm = dir.join("program.wasm");
    fs::write(&input, source).unwrap();
    let mut build = Command::new(&ws.cli);
    build.arg("build").arg(&input);
    if profile_of(family) != LanguageProfile::Legacy {
        build.args(["--language-profile", family.profile()]);
    }
    let built = build
        .args(["--target", "wasm32-web", "-o"])
        .arg(&wasm)
        .output()
        .unwrap();
    if !built.status.success() {
        let stderr = String::from_utf8_lossy(&built.stderr);
        let code = stderr
            .split_whitespace()
            .find(|w| {
                w.len() >= 4
                    && w.ends_with(':')
                    && w[..w.len() - 1].chars().all(|c| c.is_ascii_alphanumeric())
            })
            .map(|w| w.trim_end_matches(':').to_string())
            .unwrap_or_else(|| stderr.lines().next().unwrap_or("").to_string());
        let _ = fs::remove_dir_all(&dir);
        return Outcome::Refused {
            code,
            message: stderr.lines().next().unwrap_or("").to_string(),
        };
    }
    let loader = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
    let run = Command::new("node")
        .args(["--input-type=module", "-e", WASM_HOST])
        .arg(loader)
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(run.status.success(), "wasm host failed: {run:?}");
    let value: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    Outcome::Ran {
        stdout: value["output"].as_str().unwrap().to_string(),
        trap: value["code"].as_str().map(str::to_string),
        leaked: value["leaked"].as_bool().unwrap(),
    }
}

// ------------------------------------------------------------------- source map

/// `khan_fail` call sites in the debug LLVM, as (abi code, line, column).
pub fn debug_trap_locations(llvm: &str) -> Vec<(u32, usize, usize)> {
    let mut locations = BTreeMap::new();
    for line in llvm.lines() {
        if let Some(rest) = line.strip_prefix('!')
            && let Some((id, body)) = rest.split_once(" = !DILocation(line: ")
        {
            let (l, tail) = body.split_once(", column: ").unwrap();
            let c = tail.split(',').next().unwrap();
            locations.insert(id.to_string(), (l.parse().unwrap(), c.parse().unwrap()));
        }
    }
    let mut out = Vec::new();
    for line in llvm.lines() {
        if let Some(i) = line.find("call void @khan_fail(i32 ")
            && let Some(d) = line.find(", !dbg !")
        {
            let code: u32 = line[i + 25..d - 1].trim_end_matches(')').parse().unwrap();
            let (l, c) = locations[&line[d + 8..].trim().to_string()];
            out.push((code, l, c));
        }
    }
    out
}
pub fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = offset - before.rfind('\n').map_or(0, |i| i + 1) + 1;
    (line, column)
}

/// Assertions that tie every observed trap and every KIR source location back
/// to a span in the original text. Returns (checks run, failures).
pub fn source_map_checks(
    rendered: &Rendered,
    checked: &khan::CheckedProgram,
    reference: &Reference,
    jit_span: Option<Span>,
    family: Family,
) -> (usize, Vec<String>) {
    let source = &rendered.source;
    let mut failures = Vec::new();
    let mut checks = 0usize;
    let mut check = |ok: bool, message: String| {
        checks += 1;
        if !ok {
            failures.push(message);
        }
    };
    let sites: &[Site] = &rendered.sites;
    // 1. Reference trap span is exactly a recorded trap-capable operation token.
    let trap_site = reference.diagnostic.as_ref().and_then(|d| {
        if d.code == "R012" {
            return None;
        }
        Some((
            d,
            sites
                .iter()
                .find(|s| (s.start, s.end) == (d.span.start, d.span.end)),
        ))
    });
    if let Some((d, site)) = trap_site {
        check(
            site.is_some_and(|s| {
                s.codes.contains(&d.code) && source[d.span.start..d.span.end] == *s.token
            }),
            format!(
                "reference {} span {:?} is not a recorded trap token",
                d.code, d.span
            ),
        );
    }
    // 2. The checked JIT reports the same original span.
    if let (Some(span), Some(d)) = (jit_span, reference.diagnostic.as_ref()) {
        check(
            span == d.span,
            format!("JIT span {span:?} differs from reference {:?}", d.span),
        );
    }
    // 3. Every KIR instruction/trap location is a real token-bounded original span,
    //    and the trap operation is present in KIR at exactly the reference span.
    if let Ok(ir) = khan::kir::lower(checked) {
        let tokens = khan::lexer::lex(source, &Limits::default()).unwrap();
        let starts: std::collections::BTreeSet<_> = tokens.iter().map(|t| t.span.start).collect();
        let ends: std::collections::BTreeSet<_> = tokens.iter().map(|t| t.span.end).collect();
        let mut spans = Vec::new();
        let mut kinds_at_trap = Vec::new();
        for f in &ir.program().functions {
            for b in &f.blocks {
                for i in &b.instructions {
                    spans.push(i.span);
                    if let Some((d, _)) = &trap_site
                        && i.span == d.span
                    {
                        kinds_at_trap.push(format!("{:?}", i.kind));
                    }
                }
                if let khan::kir::Terminator::Trap { span } = &b.terminator {
                    spans.push(*span);
                }
            }
        }
        let bad: Vec<_> = spans
            .iter()
            .filter(|s| {
                !(s.start <= s.end
                    && s.end <= source.len()
                    && starts.contains(&s.start)
                    && ends.contains(&s.end))
            })
            .collect();
        check(
            bad.is_empty(),
            format!(
                "{} KIR locations are not token-bounded original spans: {:?}",
                bad.len(),
                bad.iter().take(3).collect::<Vec<_>>()
            ),
        );
        if let Some((d, _)) = &trap_site {
            let want = match d.code {
                "R001" | "R002" | "R003" => "Binary",
                "R004" => "Cast",
                "R005" => "Buffer",
                _ => "",
            };
            check(
                !want.is_empty() && kinds_at_trap.iter().any(|k| k.starts_with(want)),
                format!(
                    "no KIR {want} instruction at the reference {} span {:?}: {kinds_at_trap:?}",
                    d.code, d.span
                ),
            );
        }
    }
    // 4. Native debug LLVM: every khan_fail call is attributed to a recorded
    //    trap token (line, column), and the reference trap is among them.
    if family != Family::Record
        && let Ok(llvm) = khan::native::emit_debug_llvm(checked, "main", source, "differential.kh")
    {
        let recorded: Vec<_> = sites.iter().map(|s| line_column(source, s.start)).collect();
        let located = debug_trap_locations(&llvm);
        let strays: Vec<_> = located
            .iter()
            .filter(|(_, l, c)| !recorded.contains(&(*l, *c)))
            .collect();
        check(
            strays.is_empty(),
            format!("debug khan_fail locations not on recorded trap tokens: {strays:?}"),
        );
        if let Some((d, _)) = &trap_site {
            let at = line_column(source, d.span.start);
            check(
                located.iter().any(|(_, l, c)| (*l, *c) == at),
                format!("debug LLVM has no khan_fail at {at:?} for {}", d.code),
            );
        }
    }
    (checks, failures)
}

// ------------------------------------------------------------------- evaluation

pub struct Evaluation {
    pub rendered: Rendered,
    pub reference: Outcome,
    pub reference_span: Option<Span>,
    pub routes: BTreeMap<Route, Outcome>,
    pub source_map_checks: usize,
    pub source_map_failures: Vec<String>,
    pub divergences: Vec<String>,
}

/// Reference and every admitting route on raw source text.
pub fn observe_source(
    source: &str,
    family: Family,
) -> Result<(Outcome, BTreeMap<Route, Outcome>), khan::Diagnostic> {
    let checked = compile(source, family)?;
    let reference = run_reference(&checked).outcome;
    let mut routes = BTreeMap::new();
    for route in Route::ALL {
        let outcome = match route {
            Route::NativeLlvm => run_native_llvm(&checked),
            Route::TextMlir => run_text_mlir(&checked),
            Route::OrcJit => run_jit(&checked).outcome,
            Route::Wasm => run_wasm(source, family),
        };
        routes.insert(route, outcome);
    }
    Ok((reference, routes))
}

pub fn evaluate(
    program: &Program,
    only: Option<&[Route]>,
    with_source_map: bool,
) -> Result<Evaluation, khan::Diagnostic> {
    let rendered = program.render();
    let checked = compile(&rendered.source, program.family)?;
    let reference = run_reference(&checked);
    let mut routes = BTreeMap::new();
    let mut jit_span = None;
    for route in Route::ALL {
        if only.is_some_and(|o| !o.contains(&route)) {
            continue;
        }
        let outcome = match route {
            Route::NativeLlvm => run_native_llvm(&checked),
            Route::TextMlir => run_text_mlir(&checked),
            Route::OrcJit => {
                let run = run_jit(&checked);
                jit_span = run.span;
                run.outcome
            }
            Route::Wasm => run_wasm(&rendered.source, program.family),
        };
        routes.insert(route, outcome);
    }
    let (checks, failures) = if with_source_map {
        source_map_checks(&rendered, &checked, &reference, jit_span, program.family)
    } else {
        (0, Vec::new())
    };
    let mut divergences = Vec::new();
    if let Outcome::Ran {
        trap: Some(code), ..
    } = &reference.outcome
        && matches!(code.as_str(), "R100" | "R101" | "R102" | "R103" | "R104")
    {
        divergences.push(format!(
            "reference exhausted a runtime budget ({code}); generator defect"
        ));
    }
    for (route, outcome) in &routes {
        if let Outcome::Ran { .. } = outcome
            && *outcome != reference.outcome
        {
            divergences.push(format!(
                "{} disagrees: reference {} vs {}",
                route.name(),
                reference.outcome.summary(),
                outcome.summary()
            ));
        }
    }
    Ok(Evaluation {
        rendered,
        reference_span: reference.diagnostic.as_ref().map(|d| d.span),
        reference: reference.outcome,
        routes,
        source_map_checks: checks,
        source_map_failures: failures,
        divergences,
    })
}

/// Run `f` over `items` on a small fixed worker pool, preserving order.
pub fn par_map<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<Option<R>>> =
        std::sync::Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers.max(1).min(items.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let r = f(&items[i]);
                    results.lock().unwrap()[i] = Some(r);
                }
            });
        }
    });
    results
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|r| r.unwrap())
        .collect()
}
pub fn worker_count() -> usize {
    std::env::var("KHAN_DIFFERENTIAL_WORKERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(2, |n| n.get())
                .min(4)
        })
}

// --------------------------------------------------------------------- reducer

fn ty_of(e: &Expr, p: &Program) -> Ty {
    match e {
        Expr::Lit(t, _) | Expr::Local(_, t) => *t,
        Expr::Bin { result, .. } | Expr::SelfBin { result, .. } => *result,
        Expr::Un { ty, .. } | Expr::If { ty, .. } => *ty,
        Expr::Cast { to, .. } => *to,
        Expr::Call { func, keep, .. } => p.funcs[*func].results[*keep],
        Expr::Let { body, .. } => ty_of(body, p),
        Expr::Loop { acc, .. } => *acc,
        Expr::RecNew { rec, .. } => Ty::Rec(*rec),
        Expr::Field { rec, field, .. } => p.records[*rec].fields[*field].1,
        Expr::BufGet { .. } | Expr::BufLen { .. } => Ty::I64,
        Expr::BufName(_) => Ty::Buf,
    }
}
fn children_mut(e: &mut Expr) -> Vec<&mut Expr> {
    match e {
        Expr::Lit(..) | Expr::Local(..) | Expr::BufLen { .. } | Expr::BufName(_) => vec![],
        Expr::Bin { a, b, spare, .. } => {
            let mut v: Vec<&mut Expr> = vec![a, b];
            if let Some(s) = spare {
                v.push(s);
            }
            v
        }
        Expr::SelfBin { a, .. } | Expr::Un { a, .. } | Expr::Cast { a, .. } => vec![a],
        Expr::Call { args, .. } => args.iter_mut().collect(),
        Expr::If {
            cond, then, els, ..
        } => vec![cond, then, els],
        Expr::Let { value, body, .. } => vec![value, body],
        Expr::Loop { init, step, .. } => vec![init, step],
        Expr::RecNew { fields, .. } => fields.iter_mut().collect(),
        Expr::Field { value, .. } => vec![value],
        Expr::BufGet { index, .. } => vec![index],
    }
}
fn roots_mut(p: &mut Program) -> Vec<&mut Expr> {
    fn stmt_roots<'a>(s: &'a mut Stmt, out: &mut Vec<&'a mut Expr>) {
        match s {
            Stmt::Let(_, e) | Stmt::Print(e) | Stmt::PrintNoNewline(e) | Stmt::Drop(e) => {
                out.push(e)
            }
            Stmt::BufSet { index, value, .. } => {
                out.push(index);
                out.push(value);
            }
            Stmt::Call { args, .. } => out.extend(args.iter_mut()),
            Stmt::BufNew { .. } | Stmt::BufDrop(_) => {}
        }
    }
    let mut out = Vec::new();
    for f in &mut p.funcs {
        if let Body::Structured { stmts, results } = &mut f.body {
            for s in stmts {
                stmt_roots(s, &mut out);
            }
            out.extend(results.iter_mut());
        }
    }
    for s in &mut p.main {
        stmt_roots(s, &mut out);
    }
    out
}
fn count_nodes(e: &mut Expr) -> usize {
    1 + children_mut(e).into_iter().map(count_nodes).sum::<usize>()
}
fn nth_node<'a>(e: &'a mut Expr, n: &mut usize) -> Option<&'a mut Expr> {
    if *n == 0 {
        return Some(e);
    }
    *n -= 1;
    for c in children_mut(e) {
        if let Some(found) = nth_node(c, n) {
            return Some(found);
        }
    }
    None
}
fn simple_literal(ty: Ty) -> Option<Expr> {
    let text = match ty {
        Ty::I64 => "0",
        Ty::I32 => "0i32",
        Ty::Bool => "false",
        Ty::F64 => "0.0",
        Ty::F32 => "0.0f32",
        _ => return None,
    };
    Some(Expr::Lit(ty, text.into()))
}

fn calls_in_range(program: &Program) -> bool {
    fn expr_ok(e: &mut Expr, funcs: usize) -> bool {
        if let Expr::Call { func, .. } = e
            && *func >= funcs
        {
            return false;
        }
        children_mut(e).into_iter().all(|c| expr_ok(c, funcs))
    }
    let mut p = program.clone();
    let funcs = p.funcs.len();
    let stmt_calls_ok = p
        .main
        .iter()
        .all(|s| !matches!(s, Stmt::Call { func, .. } if *func >= funcs))
        && p.funcs.iter().all(|f| match &f.body {
            Body::Structured { stmts, .. } => stmts
                .iter()
                .all(|s| !matches!(s, Stmt::Call { func, .. } if *func >= funcs)),
            Body::Raw(_) => true,
        });
    stmt_calls_ok && roots_mut(&mut p).into_iter().all(|e| expr_ok(e, funcs))
}

/// Greedy structural reduction. `keeps` must re-run the real checker and the
/// diverging routes; candidates it rejects (ill-typed or no divergence) are
/// discarded, so every kept step is still a checker-accepted diverging program.
pub fn reduce(
    mut program: Program,
    budget: usize,
    mut keeps: impl FnMut(&Program) -> bool,
) -> Program {
    let mut spent = 0usize;
    let mut try_candidate =
        |candidate: Program, program: &mut Program, spent: &mut usize| -> bool {
            if *spent >= budget {
                return false;
            }
            *spent += 1;
            if calls_in_range(&candidate) && keeps(&candidate) {
                *program = candidate;
                true
            } else {
                false
            }
        };
    loop {
        let mut progress = false;
        // 1. drop main statements, last first
        let mut i = program.main.len();
        while i > 0 {
            i -= 1;
            let mut c = program.clone();
            c.main.remove(i);
            progress |= try_candidate(c, &mut program, &mut spent);
        }
        // 2. drop functions (rejected when still referenced)
        let mut i = program.funcs.len();
        while i > 0 {
            i -= 1;
            let mut c = program.clone();
            c.funcs.remove(i);
            // calls hold indices; only unreferenced trailing removal keeps them valid
            if i + 1 == program.funcs.len() {
                progress |= try_candidate(c, &mut program, &mut spent);
            }
        }
        // 3. replace expression nodes by a literal or one of their children
        let roots = roots_mut(&mut program).len();
        for r in 0..roots {
            let mut size = count_nodes(roots_mut(&mut program)[r]);
            let mut n = 0;
            while n < size {
                let ty = {
                    let snapshot = program.clone();
                    let mut probe = snapshot.clone();
                    let mut k = n;
                    nth_node(roots_mut(&mut probe)[r], &mut k).map(|e| ty_of(e, &snapshot))
                };
                let Some(ty) = ty else { break };
                let mut candidates: Vec<Expr> = simple_literal(ty).into_iter().collect();
                {
                    let mut probe = program.clone();
                    let mut k = n;
                    if let Some(node) = nth_node(roots_mut(&mut probe)[r], &mut k) {
                        let snapshot = program.clone();
                        for child in children_mut(node) {
                            if ty_of(child, &snapshot) == ty {
                                candidates.push(child.clone());
                            }
                        }
                    }
                }
                let mut replaced = false;
                for repl in candidates {
                    let mut c = program.clone();
                    let mut k = n;
                    if let Some(node) = nth_node(roots_mut(&mut c)[r], &mut k) {
                        if matches!(node, Expr::Lit(..))
                            && matches!(&repl, Expr::Lit(_, t) if matches!(node, Expr::Lit(_, u) if u == t))
                        {
                            continue;
                        }
                        *node = repl;
                    }
                    if try_candidate(c, &mut program, &mut spent) {
                        replaced = true;
                        progress = true;
                        size = count_nodes(roots_mut(&mut program)[r]);
                        break;
                    }
                }
                if !replaced {
                    n += 1;
                }
            }
        }
        if !progress || spent >= budget {
            return program;
        }
    }
}
