//! P001-T01: every production of `docs/spec/grammar.md` has at least one
//! positive and one negative fixture executed through the real lexer/parser with
//! exact diagnostic codes; every top-level alternative has a positive fixture;
//! every excluded/profile-gated construct row is backed by compiler probes.
//! Missing coverage fails the gate. Not a proof that grammar and parser agree.
#[path = "common/grammar_coverage.rs"]
mod grammar_coverage;

use grammar_coverage::*;
use serde_json::{Value, json};
use std::{fs, path::Path};

const COMMAND: &str = "cargo test --offline --locked --manifest-path khan/Cargo.toml --test grammar_coverage -- --nocapture";

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn every_advertised_production_has_executed_positive_and_negative_fixtures() {
    let coverage = evaluate(root())
        .unwrap_or_else(|errors| panic!("grammar coverage gate failed:\n{}", errors.join("\n")));
    let mut report = report(&coverage);
    report["command"] = json!(COMMAND);
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if let Some(directory) = std::env::var_os("KHAN_GRAMMAR_COVERAGE_REPORT_DIR") {
        let directory = std::path::PathBuf::from(directory);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("grammar-coverage-report.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
    }
    // The advertised surface is not allowed to shrink silently.
    assert!(coverage.productions >= 29, "{coverage:?}");
    assert_eq!(coverage.reject_with_exact_code, coverage.reject);
}

fn real() -> (String, Value) {
    load(root())
}

fn structure(grammar: &str, fixtures: &Value) -> Result<Coverage, Vec<String>> {
    check_structure(root(), grammar, fixtures)
}

fn fixtures_without(fixtures: &Value, keep: impl Fn(&Value) -> bool) -> Value {
    let mut copy = fixtures.clone();
    let kept: Vec<Value> = copy["fixtures"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| keep(f))
        .cloned()
        .collect();
    copy["fixtures"] = json!(kept);
    copy
}

fn assert_fails_with(result: Result<Coverage, Vec<String>>, needle: &str) {
    let errors = result.expect_err("gate must reject the mutated input");
    assert!(
        errors.iter().any(|e| e.contains(needle)),
        "expected an error containing {needle:?}, got {errors:#?}"
    );
}

#[test]
fn gate_fails_when_a_production_loses_its_negative_fixtures() {
    let (grammar, fixtures) = real();
    let mutated = fixtures_without(&fixtures, |f| {
        !(f["production"] == "type" && f["polarity"] == "reject")
    });
    assert_fails_with(
        structure(&grammar, &mutated),
        "production type has no negative fixture",
    );
}

#[test]
fn gate_fails_when_a_production_loses_its_positive_fixtures() {
    let (grammar, fixtures) = real();
    let mutated = fixtures_without(&fixtures, |f| {
        !(f["production"] == "while_instruction" && f["polarity"] == "accept")
    });
    assert_fails_with(
        structure(&grammar, &mutated),
        "production while_instruction has no positive fixture",
    );
}

#[test]
fn gate_fails_when_an_alternative_is_never_exercised() {
    let (grammar, fixtures) = real();
    let mutated = fixtures_without(&fixtures, |f| {
        !(f["production"] == "type"
            && f["polarity"] == "accept"
            && f["alts"].as_array().is_some_and(|a| a.contains(&json!(4))))
    });
    assert_fails_with(
        structure(&grammar, &mutated),
        "production type alternative 4 has no positive fixture",
    );
}

#[test]
fn gate_fails_for_a_production_added_to_the_grammar_without_fixtures() {
    let (grammar, fixtures) = real();
    let grammar = grammar.replacen(
        "float_suffix      = \"f32\" | \"f64\" ;",
        "float_suffix      = \"f32\" | \"f64\" ;\nhex_literal       = \"0x\", decimal_digits ;",
        1,
    );
    assert_fails_with(
        structure(&grammar, &fixtures),
        "production hex_literal has no positive fixture",
    );
}

#[test]
fn gate_fails_for_undefined_references_and_nested_alternation() {
    let (grammar, fixtures) = real();
    let undefined = grammar.replacen(
        "let_binding       = \"let\", identifier ;",
        "let_binding       = \"let\", binder ;",
        1,
    );
    assert_fails_with(
        structure(&undefined, &fixtures),
        "references undefined production binder",
    );
    let nested = grammar.replacen(
        "exponent_marker   = \"e\" | \"E\" ;",
        "exponent_marker   = ( \"e\" | \"E\" ) ;",
        1,
    );
    assert_fails_with(structure(&nested, &fixtures), "nested inside ( )");
}

#[test]
fn gate_fails_for_fixtures_naming_unknown_productions_or_missing_terminals() {
    let (grammar, mut fixtures) = real();
    fixtures["fixtures"].as_array_mut().unwrap().push(json!({
        "id": "bogus-1", "production": "no_such_production", "polarity": "accept",
        "source": "fn main(){}"
    }));
    assert_fails_with(
        structure(&grammar, &fixtures),
        "production no_such_production is not defined",
    );
    let (grammar, mut fixtures) = real();
    fixtures["fixtures"].as_array_mut().unwrap().push(json!({
        "id": "bogus-2", "production": "type", "polarity": "accept", "alts": [4],
        "source": "fn main(i64){}"
    }));
    assert_fails_with(
        structure(&grammar, &fixtures),
        "source lacks terminal \"f32\"",
    );
    let (grammar, mut fixtures) = real();
    fixtures["fixtures"].as_array_mut().unwrap().push(json!({
        "id": "bogus-3", "production": "type", "polarity": "reject",
        "stage": "parse", "source": "fn f(x u8){}"
    }));
    assert_fails_with(
        structure(&grammar, &fixtures),
        "reject fixture needs stage lex|parse and an exact diagnostic code",
    );
}

#[test]
fn gate_fails_when_a_boundary_row_loses_its_fixtures_or_the_table_is_missing() {
    let (grammar, mut fixtures) = real();
    let rows = parse_boundary_table(&grammar).unwrap();
    let gated = rows
        .iter()
        .find(|row| row.status == "profile-gated")
        .expect("at least one profile-gated row");
    let kept: Vec<Value> = fixtures["boundaries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| !(f["row"] == gated.id.as_str() && f["polarity"] == "accept"))
        .cloned()
        .collect();
    fixtures["boundaries"] = json!(kept);
    assert_fails_with(
        structure(&grammar, &fixtures),
        &format!("{}: profile-gated construct needs", gated.id),
    );
    let (grammar, fixtures) = real();
    let stripped = grammar.replacen(BOUNDARY_HEADING, "## Something else", 1);
    assert_fails_with(structure(&stripped, &fixtures), "missing section");
}

#[test]
fn gate_rejects_decided_or_unknown_rfc_rows() {
    let (grammar, fixtures) = real();
    let first = parse_boundary_table(&grammar).unwrap().remove(0);
    let line = grammar
        .lines()
        .find(|l| l.starts_with(&format!("| `{}`", first.id)))
        .unwrap();
    let decided = grammar.replacen(line, &line.replacen("`open`", "`decided`", 1), 1);
    assert_fails_with(structure(&decided, &fixtures), "decision must be `open`");
}

#[test]
fn execution_fails_on_wrong_codes_wrong_polarity_and_wrong_stage() {
    let wrong_code = json!({"fixtures":[{
        "id":"x1","production":"type","polarity":"reject","stage":"parse","code":"E0100",
        "source":"fn f(a u8){}"}],"boundaries":[]});
    let errors = execute(&wrong_code);
    assert!(errors.iter().any(|e| e.contains("x1")), "{errors:?}");
    let wrong_polarity = json!({"fixtures":[{
        "id":"x2","production":"type","polarity":"accept","alts":[1],
        "source":"fn f(a u8){}"}],"boundaries":[]});
    assert!(execute(&wrong_polarity).iter().any(|e| e.contains("x2")));
    let wrong_stage = json!({"fixtures":[{
        "id":"x3","production":"type","polarity":"reject","stage":"lex","code":"E0103",
        "source":"fn f(a u8){}"}],"boundaries":[]});
    assert!(execute(&wrong_stage).iter().any(|e| e.contains("x3")));
    let accepted_boundary = json!({"fixtures":[],"boundaries":[{
        "id":"x4","row":"B00","profile":"legacy","polarity":"reject","code":"E0203",
        "source":"fn main(){}"}]});
    assert!(execute(&accepted_boundary).iter().any(|e| e.contains("x4")));
}

#[test]
fn ebnf_reader_handles_the_notation_it_advertises() {
    let doc = "```ebnf\n(* c *)\na = \"x\" | b, [ \"y\" ], { c } ;\nb = ? any ? ;\nc = ( \"z\" ) ;\n```\n";
    let productions = parse_productions(doc).unwrap();
    assert_eq!(productions.len(), 3);
    assert_eq!(productions[0].alternatives.len(), 2);
    assert!(parse_productions("```ebnf\na = \"x\"\n```").is_err());
    assert!(parse_productions("```ebnf\na = \"x\" ;\na = \"y\" ;\n```").is_err());
}
