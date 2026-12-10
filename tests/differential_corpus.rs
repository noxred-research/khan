//! Seeded differential corpus (P002-T01).
//!
//! Generated well-typed programs run through the reference evaluator and every
//! compiled route that admits them: direct native LLVM AOT, text-MLIR AOT,
//! the checked ORC JIT and the Wasm host. A route that admits a program must
//! agree with the reference on stdout, trap code and resource cleanup. A route
//! that refuses is recorded with its code and must appear in the allowance
//! table below, so a silent loss of coverage fails. Every trap is also tied to
//! an original span (see `source_map_checks`).
//!
//! `KHAN_DIFFERENTIAL_SEEDS=START..END` sweeps extra seeds for every family
//! (no receipt comparison; divergences are minimised and printed).
//! `KHAN_DIFFERENTIAL_BLESS=1` rewrites the committed receipt.
#[path = "common/differential_gen.rs"]
mod differential_gen;
#[path = "common/differential_routes.rs"]
mod differential_routes;
use differential_gen::*;
use differential_routes::*;
use std::{collections::BTreeMap, path::PathBuf};

const RECEIPT: &str = "tests/fixtures/differential/corpus-receipt.json";
const CORPUS_SEEDS: std::ops::Range<u64> = 0..40;
const FAMILIES: [Family; 3] = [Family::Scalar, Family::Buffer, Family::Record];

/// Refusals the current implementation is documented to make, per route and
/// program feature. Anything else is an unexplained loss of coverage.
fn allowed_refusals(route: Route, features: &[&str]) -> &'static [&'static str] {
    let record = features.contains(&"record");
    match route {
        // Nominal data descriptors have no text-MLIR lowering yet.
        Route::TextMlir if record => &["B008"],
        // Nominal data descriptors are not admitted by the checked JIT either.
        Route::OrcJit if record => &["J002"],
        _ => &[],
    }
}

fn evaluate_case(family: Family, seed: u64) -> (Program, Result<Evaluation, khan::Diagnostic>) {
    let program = generate(family, seed);
    let evaluation = evaluate(&program, None, true);
    (program, evaluation)
}

fn minimise(program: &Program, routes: Vec<Route>) -> String {
    let reduced = reduce(program.clone(), 150, |candidate| {
        evaluate(candidate, Some(&routes), false).is_ok_and(|e| !e.divergences.is_empty())
    });
    let evaluation = evaluate(&reduced, Some(&routes), false).unwrap();
    format!(
        "minimised repro ({} bytes):\n{}\nreference: {}\n{}",
        reduced.size(),
        evaluation.rendered.source,
        evaluation.reference.summary(),
        evaluation
            .routes
            .iter()
            .map(|(r, o)| format!("{}: {}", r.name(), o.summary()))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

struct Report {
    problems: Vec<String>,
    cases: Vec<serde_json::Value>,
    refusals: BTreeMap<String, usize>,
    messages: BTreeMap<String, String>,
    admitted: BTreeMap<String, usize>,
    traps: BTreeMap<String, usize>,
    source_map_checks: usize,
}

fn run_corpus(seeds: impl Iterator<Item = u64> + Clone) -> Report {
    let jobs: Vec<(Family, u64)> = FAMILIES
        .iter()
        .flat_map(|f| seeds.clone().map(move |s| (*f, s)))
        .collect();
    let results = par_map(&jobs, worker_count(), |(family, seed)| {
        evaluate_case(*family, *seed)
    });
    let mut report = Report {
        problems: Vec::new(),
        cases: Vec::new(),
        refusals: BTreeMap::new(),
        messages: BTreeMap::new(),
        admitted: BTreeMap::new(),
        traps: BTreeMap::new(),
        source_map_checks: 0,
    };
    for ((family, seed), (program, evaluation)) in jobs.iter().zip(results) {
        let label = format!("{} seed {seed}", family.name());
        let evaluation = match evaluation {
            Ok(e) => e,
            Err(d) => {
                report.problems.push(format!(
                    "{label}: generator emitted a program the checker rejects: {d}\n{}",
                    program.render().source
                ));
                continue;
            }
        };
        let features = program.features();
        let mut routes = serde_json::Map::new();
        for (route, outcome) in &evaluation.routes {
            let key = |what: &str| format!("{}/{what}", route.name());
            match outcome {
                Outcome::Refused { code, message } => {
                    report
                        .messages
                        .entry(format!("{}:{code}", route.name()))
                        .or_insert_with(|| message.clone());
                    *report
                        .refusals
                        .entry(format!("{}:{code}", route.name()))
                        .or_default() += 1;
                    if !allowed_refusals(*route, &features).contains(&code.as_str()) {
                        report.problems.push(format!(
                            "{label}: {} refused with unexpected {code} (features {features:?})\n{}",
                            route.name(),
                            evaluation.rendered.source
                        ));
                    }
                }
                Outcome::Ran { .. } => *report.admitted.entry(key("admitted")).or_default() += 1,
            }
            routes.insert(route.name().into(), outcome.summary().into());
        }
        if let Outcome::Ran {
            trap: Some(code), ..
        } = &evaluation.reference
        {
            *report.traps.entry(code.clone()).or_default() += 1;
        }
        report.source_map_checks += evaluation.source_map_checks;
        if !evaluation.divergences.is_empty() {
            let diverging: Vec<Route> = evaluation
                .routes
                .iter()
                .filter(|(_, o)| !o.is_refused() && **o != evaluation.reference)
                .map(|(r, _)| *r)
                .collect();
            let repro = if diverging.is_empty() {
                String::new()
            } else {
                minimise(&program, diverging)
            };
            report.problems.push(format!(
                "{label}: DIVERGENCE {:?}\n--- original source\n{}\n--- {repro}",
                evaluation.divergences, evaluation.rendered.source
            ));
        }
        for failure in &evaluation.source_map_failures {
            report.problems.push(format!(
                "{label}: SOURCE MAP {failure}\n{}",
                evaluation.rendered.source
            ));
        }
        report.cases.push(serde_json::json!({
            "family": family.name(),
            "seed": seed,
            "mode": program.mode.name(),
            "features": features,
            "source_sha256": khan::digest::sha256_hex(evaluation.rendered.source.as_bytes()),
            "trap_sites": evaluation.rendered.sites.len(),
            "reference": evaluation.reference.summary(),
            "reference_span": evaluation.reference_span.map(|s| [s.start, s.end]),
            "routes": routes,
            "source_map_checks": evaluation.source_map_checks,
        }));
    }
    report
}

fn receipt_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(RECEIPT)
}

#[test]
fn committed_corpus_agrees_across_routes_and_matches_its_receipt() {
    let report = run_corpus(CORPUS_SEEDS);
    assert!(
        report.problems.is_empty(),
        "{}",
        report.problems.join("\n=====\n")
    );
    // Coverage floors: the corpus must exercise every route and trap class.
    for route in Route::ALL {
        let admitted = report
            .admitted
            .get(&format!("{}/admitted", route.name()))
            .copied()
            .unwrap_or(0);
        assert!(
            admitted >= 40,
            "{} admitted only {admitted} programs",
            route.name()
        );
    }
    for code in ["R001", "R002", "R003", "R004", "R005"] {
        assert!(
            report.traps.get(code).copied().unwrap_or(0) >= 1,
            "no reference {code} trap in corpus: {:?}",
            report.traps
        );
    }
    assert!(
        report.source_map_checks >= 200,
        "{}",
        report.source_map_checks
    );
    let receipt = serde_json::json!({
        "generator": GENERATOR_VERSION,
        "seeds": [CORPUS_SEEDS.start, CORPUS_SEEDS.end],
        "families": FAMILIES.iter().map(|f| f.name()).collect::<Vec<_>>(),
        "routes": Route::ALL.iter().map(|r| r.name()).collect::<Vec<_>>(),
        "summary": {
            "cases": report.cases.len(),
            "admitted": report.admitted,
            "refusals": report.refusals,
            "reference_traps": report.traps,
            "source_map_checks": report.source_map_checks,
        },
        "cases": report.cases,
    });
    let text = serde_json::to_string_pretty(&receipt).unwrap() + "\n";
    if std::env::var_os("KHAN_DIFFERENTIAL_BLESS").is_some() {
        std::fs::create_dir_all(receipt_path().parent().unwrap()).unwrap();
        std::fs::write(receipt_path(), &text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(receipt_path()).expect("corpus receipt is committed");
    assert!(
        committed == text,
        "corpus receipt drifted; inspect the diff and re-run with KHAN_DIFFERENTIAL_BLESS=1 only if the change is understood"
    );
}

#[test]
fn seed_sweep_for_new_divergences() {
    let Some(range) = std::env::var("KHAN_DIFFERENTIAL_SEEDS").ok() else {
        return;
    };
    let (a, b) = range
        .split_once("..")
        .expect("KHAN_DIFFERENTIAL_SEEDS=START..END");
    let report = run_corpus(a.parse::<u64>().unwrap()..b.parse::<u64>().unwrap());
    eprintln!(
        "sweep {range}: {} cases, admitted {:?}, refusals {:?} ({:?}), traps {:?}, source-map checks {}",
        report.cases.len(),
        report.admitted,
        report.refusals,
        report.messages,
        report.traps,
        report.source_map_checks
    );
    assert!(
        report.problems.is_empty(),
        "{}",
        report.problems.join("\n=====\n")
    );
}

#[test]
fn concurrent_text_mlir_drivers_never_share_a_work_directory() {
    // Regression: work directories were named from the clock alone, so threads
    // reading the same tick failed with B101 "File exists".
    let checked = khan::compile("fn main() { 42 println }").unwrap();
    let ir = khan::kir::lower(&checked).unwrap();
    let text = khan::mlir::emit_with_entry(&ir, Some("main")).unwrap();
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let driver = khan::mlir::Driver::local();
                    (0..12)
                        .map(|_| {
                            barrier.wait();
                            driver
                                .validate_and_translate(&text)
                                .map(drop)
                                .map_err(|d| d.to_string())
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            for result in handle.join().unwrap() {
                result.unwrap();
            }
        }
    });
}
