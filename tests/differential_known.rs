//! Open divergences found by the differential corpus, pinned exactly.
//! The reference evaluator follows the specification; every route listed in
//! `compiled_stdout` currently disagrees. Fixing the compiler makes this test
//! fail on purpose: delete the entry (and the generator workaround it names).
#[path = "common/differential_gen.rs"]
mod differential_gen;
#[path = "common/differential_routes.rs"]
mod differential_routes;
use differential_gen::Family;
use differential_routes::*;

#[test]
fn recorded_divergences_reproduce_exactly() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/differential/known-divergences.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let entries = doc["divergences"].as_array().unwrap();
    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        for case in entry["cases"].as_array().unwrap() {
            let source = case["source"].as_str().unwrap();
            let (reference, routes) =
                observe_source(source, Family::Scalar).unwrap_or_else(|d| panic!("{id}: {d}"));
            let stdout_of = |o: &Outcome| match o {
                Outcome::Ran {
                    stdout,
                    trap: None,
                    leaked: false,
                } => stdout.clone(),
                other => panic!("{id}: unexpected outcome {other:?} for {source}"),
            };
            assert_eq!(
                stdout_of(&reference),
                case["reference_stdout"].as_str().unwrap(),
                "{id}: reference changed for {source}"
            );
            for (route, outcome) in routes {
                assert_eq!(
                    stdout_of(&outcome),
                    case["compiled_stdout"].as_str().unwrap(),
                    "{id}: {} no longer shows the recorded divergence for {source}; if the compiler was fixed, delete the entry",
                    route.name()
                );
            }
        }
    }
}

/// Former `KIR-LOOP-BINDING-ALIAS` repros, fixed in `kir.rs`: a loop-carried stack
/// value that is the same SSA value as a Copy `let` binding must not rebind that
/// immutable binding to the loop parameter or the loop's exit value.
#[test]
fn loop_accumulator_aliasing_a_copy_binding_leaves_the_binding_unchanged() {
    let cases = [
        (
            "fn main() { 7 let l l 0 while { dup 3 < } { swap drop 100 swap 1 + } drop l + println }",
            "107\n",
        ),
        (
            "fn f(a i64) -> i64 { a let l l 0 while { dup 3 < } { swap 1 + swap 1 + } drop l + } fn main() { 7 f println }",
            "17\n",
        ),
        (
            "fn main() { true let l l 0 while { dup 3 < } { swap drop false swap 1 + } drop drop l println }",
            "true\n",
        ),
        // the binding is read again inside the loop body, and aliased by a nested loop
        (
            "fn main() { 7 let l l 0 while { dup 3 < } { swap drop l 1 + swap 1 + } drop l + println }",
            "15\n",
        ),
        (
            "fn main() { 7 let l l 0 while { dup 2 < } { swap drop 100 swap l 0 while { dup 2 < } { swap drop 50 swap 1 + } drop drop 1 + } drop l + println }",
            "107\n",
        ),
    ];
    for (source, expected) in cases {
        let (reference, routes) =
            observe_source(source, Family::Scalar).unwrap_or_else(|d| panic!("{d}: {source}"));
        let ran = |o: &Outcome| match o {
            Outcome::Ran {
                stdout,
                trap: None,
                leaked: false,
            } => stdout.clone(),
            other => panic!("unexpected outcome {other:?} for {source}"),
        };
        assert_eq!(ran(&reference), expected, "reference for {source}");
        for (route, outcome) in routes {
            assert_eq!(ran(&outcome), expected, "{} for {source}", route.name());
        }
    }
}
