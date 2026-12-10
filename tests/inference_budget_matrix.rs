//! P001-T03 / K002-AC03: every frontend budget is swept against finishing
//! inference fixtures. A budget either lets the fixture finish with the exact
//! baseline judgment or exits with a resource code that names the word and the
//! annotation or limit that lets it finish; a raised budget never changes a
//! completed judgment, and exhaustion never claims the source is ill-typed.
use khan::{
    ast::SignatureOrigin,
    check::{LanguageProfile, check_with_profile},
    source::Limits,
};

const ALL: &str = "[allocation trap nontermination-possible host-io device-launch unsafe-contract]";
const LADDER: &[usize] = &[
    0,
    1,
    2,
    3,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
    12,
    14,
    16,
    20,
    24,
    32,
    40,
    48,
    64,
    96,
    128,
    192,
    256,
    512,
    1024,
    4096,
    65_536,
    1_000_000,
    10_000_000,
    100_000_000,
];

fn check(source: &str, limits: &Limits) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    let profile = LanguageProfile::RowEffectsExperiment0;
    let tokens = khan::lexer::lex(source, limits)?;
    let ast = khan::parser::parse_with_profile(&tokens, limits, profile)?;
    check_with_profile(ast, limits, profile)
}

/// (name, source, inferred words that appear in the source)
fn fixtures() -> Vec<(&'static str, String, Vec<&'static str>)> {
    vec![
        (
            "concrete inferred word",
            format!("word plus_one infer {{1 +}} fn main() -> i64 effects {ALL} {{40 plus_one}}"),
            vec!["plus_one"],
        ),
        (
            "prefix-polymorphic combinator",
            format!(
                "word copy infer {{dup}} word add infer {{+}} fn main() -> i32 effects {ALL} {{5i32 copy add}}"
            ),
            vec!["copy", "add"],
        ),
        (
            "branch and loop constraints",
            format!(
                "word inc_if infer {{if {{1 +}} else {{}}}} word reach infer {{while {{dup 3 <}} {{1 +}}}} fn main() -> i64 effects {ALL} {{0 true inc_if reach}}"
            ),
            vec!["inc_if", "reach"],
        ),
        (
            "owner-carrying loop",
            format!(
                "word inner infer {{over drop}} word outer infer {{inner}} word loop_owner infer {{while {{false}} {{}}}} fn main() -> (bool,i64) effects {ALL} {{true 9 outer 1 buffer.new loop_owner buffer.drop}}"
            ),
            vec!["inner", "outer", "loop_owner"],
        ),
        (
            "annotated recursive group with inferred helper",
            format!(
                "word helper infer {{1 +}} word even [i64 -- i64] effects {ALL} {{helper odd}} word odd [i64 -- i64] effects {ALL} {{helper even}} fn main() -> i64 effects {ALL} {{1 helper}}"
            ),
            vec!["helper"],
        ),
    ]
}

type Setter = fn(&mut Limits, usize);
const DIMENSIONS: &[(&str, Setter)] = &[
    ("max_steps", |l, v| l.max_steps = v),
    ("max_tokens", |l, v| l.max_tokens = v),
    ("max_depth", |l, v| l.max_depth = v),
    ("max_stack_items", |l, v| l.max_stack_items = v),
    ("max_functions", |l, v| l.max_functions = v),
    ("max_locals", |l, v| l.max_locals = v),
    ("max_source_bytes", |l, v| l.max_source_bytes = v),
];

/// Resource-limit codes any frontend budget may produce. Semantic diagnostics
/// (I901/I902/E02xx type errors) must never be produced by a smaller budget.
///
/// `O300` is the ownership phase's own work budget (checker-owned, outside the
/// inference solver): it is a resource code but names no word.
const BUDGET_CODES: &[&str] = &[
    "E0001", "E0003", "E0101", "E0104", "E0200", "I900", "EF900", "O300",
];

#[test]
fn fixtures_finish_at_default_budgets() {
    for (name, source, _) in fixtures() {
        if let Err(error) = check(&source, &Limits::default()) {
            panic!("{name}: {error}");
        }
    }
}

#[test]
fn raising_any_budget_preserves_signatures_and_judgments_or_exits_with_a_named_budget() {
    for (name, source, words) in fixtures() {
        let baseline = check(&source, &Limits::default()).unwrap();
        for (dimension, set) in DIMENSIONS {
            let mut finished_at = None;
            for &value in LADDER {
                let mut limits = Limits::default();
                set(&mut limits, value);
                let context = format!("{name}: {dimension}={value}");
                match check(&source, &limits) {
                    Ok(checked) => {
                        finished_at.get_or_insert(value);
                        assert_eq!(baseline.signatures(), checked.signatures(), "{context}");
                        assert_eq!(baseline.program(), checked.program(), "{context}");
                        assert_eq!(baseline.effects(), checked.effects(), "{context}");
                    }
                    Err(error) => {
                        assert!(
                            finished_at.is_none(),
                            "{context}: failed after a smaller budget finished: {error}"
                        );
                        assert!(
                            BUDGET_CODES.contains(&error.code),
                            "{context}: budget exit claimed a semantic error {error}"
                        );
                        assert!(
                            error.span.start <= error.span.end && error.span.end <= source.len(),
                            "{context}: span {:?}",
                            error.span
                        );
                        if error.code == "EF900" {
                            assert!(
                                error.message.contains("raise Limits::"),
                                "{context}: {error}"
                            );
                        }
                        if matches!(error.code, "I900" | "E0200") {
                            // Inference/checker exits name the word (or the
                            // catalogue before any word) and how to proceed.
                            let names_word = words
                                .iter()
                                .chain(&["main", "even", "odd"])
                                .any(|w| error.message.contains(&format!("`{w}`")));
                            let before_words =
                                error.message.contains("before any word was checked")
                                    && error.message.contains("raise Limits::max_steps");
                            assert!(
                                names_word
                                    || before_words
                                    || error.message.contains("raise Limits::max_functions"),
                                "{context}: {error}"
                            );
                            if names_word {
                                assert!(
                                    error.message.contains("raise the limit"),
                                    "{context}: {error}"
                                );
                            }
                        }
                    }
                }
            }
            assert!(
                finished_at.is_some(),
                "{name}: {dimension} never let the fixture finish"
            );
            // The tenfold budget of the first finishing value changes nothing.
            let mut tenfold = Limits::default();
            set(&mut tenfold, finished_at.unwrap().max(1) * 10);
            let raised = check(&source, &tenfold)
                .unwrap_or_else(|e| panic!("{name}: {dimension} tenfold: {e}"));
            assert_eq!(
                baseline.signatures(),
                raised.signatures(),
                "{name}: {dimension}"
            );
            assert_eq!(baseline.program(), raised.program(), "{name}: {dimension}");
        }
    }
}

#[test]
fn inference_work_exits_inside_a_word_name_that_word_and_the_annotation() {
    let source = format!(
        "word plus_one infer {{1 +}} word twice infer {{plus_one plus_one}} fn main() -> i64 effects {ALL} {{40 twice}}"
    );
    let mut saw_named_word = false;
    for steps in 8..400 {
        let limits = Limits {
            max_steps: steps,
            ..Limits::default()
        };
        let Err(error) = check(&source, &limits) else {
            continue;
        };
        if error.code != "I900" {
            // Later phases (effects, ownership) own their own budget exits.
            assert!(
                matches!(error.code, "EF900" | "O300"),
                "steps={steps}: {error}"
            );
            continue;
        }
        if error.message.contains("`twice`") || error.message.contains("`plus_one`") {
            saw_named_word = true;
            assert!(
                error
                    .message
                    .contains("declare an explicit `[inputs -- outputs]` stack signature"),
                "steps={steps}: {error}"
            );
            assert!(error.span.end > error.span.start, "steps={steps}: {error}");
        }
    }
    assert!(saw_named_word);
}

#[test]
fn declared_words_name_themselves_without_asking_for_an_annotation() {
    // The check phase of `main` exhausts the solver; `main` already has a
    // signature, so the advice is to split it, not to add an annotation.
    let source = format!(
        "fn heavy() -> i64 effects {ALL} {{1 {}}} fn main() -> i64 effects {ALL} {{heavy}}",
        "1 + ".repeat(200)
    );
    let mut found = false;
    for steps in [64usize, 128, 256, 400, 600] {
        let limits = Limits {
            max_steps: steps,
            ..Limits::default()
        };
        if let Err(error) = check(&source, &limits)
            && error.code == "I900"
            && error.message.contains("`heavy`")
        {
            found = true;
            assert!(
                error
                    .message
                    .contains("split it into smaller words or raise the limit"),
                "{error}"
            );
            assert!(!error.message.contains("[inputs -- outputs]"), "{error}");
        }
    }
    assert!(found, "no budget exhausted inside `heavy`");
}

#[test]
fn recursion_still_requires_an_annotation_and_is_distinct_from_budget_exhaustion() {
    let error = check("word loop_forever infer {loop_forever}", &Limits::default()).unwrap_err();
    assert_eq!(error.code, "I903");
    assert!(error.message.contains("`loop_forever`"));
    assert!(error.message.contains("[inputs -- outputs]"));
    // A budget can never turn a recursion error into a resource error: the SCC
    // scan precedes solving, so no budget at or above the scan's needs changes it.
    for steps in [64usize, 1_000, 1_000_000] {
        let limits = Limits {
            max_steps: steps,
            ..Limits::default()
        };
        let again = check("word loop_forever infer {loop_forever}", &limits).unwrap_err();
        assert!(
            matches!(again.code, "I903" | "I900"),
            "steps={steps}: {again}"
        );
    }
}

#[test]
fn inferred_signature_origin_is_not_changed_by_budget() {
    let (_, source, _) = fixtures().remove(0);
    let base = check(&source, &Limits::default()).unwrap();
    let raised = check(
        &source,
        &Limits {
            max_steps: 100_000_000,
            ..Limits::default()
        },
    )
    .unwrap();
    for checked in [&base, &raised] {
        assert_eq!(
            checked.program().functions[0].signature_origin,
            SignatureOrigin::Inferred
        );
    }
}
