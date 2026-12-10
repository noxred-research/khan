//! P001-G03: seeded source coverage, not a compiler or language qualification.
//! The generator and Rust oracles never query the compiler to choose expectations.
#[path = "common/grammar_coverage.rs"]
mod grammar_coverage;

use khan::{
    Limits,
    check::LanguageProfile,
    eval::{RunLimits, Value, execute},
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const SEED: u64 = 0x5040_0103_2026_1010;
const PER_FAMILY: usize = 100;
const COMMAND: &str = "cargo test --offline --locked --manifest-path khan/Cargo.toml --test foundation_corpus -- --nocapture";

#[derive(Debug)]
enum Oracle {
    Values(Vec<Value>, String),
    Reject(&'static str, Option<&'static str>),
}

struct Case {
    family: &'static str,
    index: usize,
    profile: LanguageProfile,
    source: String,
    oracle: Oracle,
    heap: usize,
}

fn next(state: &mut u64) -> u64 {
    // Fully specified xorshift64: no platform-dependent RNG or library version.
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn tree(state: &mut u64, depth: usize) -> (String, i64) {
    if depth == 0 {
        let value = (next(state) % 41) as i64 - 20;
        return (value.to_string(), value);
    }
    let (left, a) = tree(state, depth - 1);
    let (right, b) = tree(state, depth - 1);
    let (op, result) = match next(state) % 3 {
        0 => ("+", a.wrapping_add(b)),
        1 => ("-", a.wrapping_sub(b)),
        _ => ("*", a.wrapping_mul(b)),
    };
    (format!("{left} {right} {op}"), result)
}

fn expression(family: usize, index: usize) -> (String, i64) {
    let mut state = SEED ^ ((family as u64 + 1) << 32) ^ (index as u64 + 1);
    let (suffix, value) = tree(&mut state, index % 4);
    let input = index as i64 - 50;
    (format!("{input} {suffix} +"), input.wrapping_add(value))
}

fn narrow_expression(source: &str) -> String {
    source
        .split_whitespace()
        .map(|atom| {
            if atom.parse::<i64>().is_ok() {
                format!("{atom}i32")
            } else {
                atom.into()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn case(family: usize, index: usize) -> Case {
    let (e, value) = expression(family, index);
    let n = index as i64 + 1;
    let size = n % 7 + 1;
    let count = n % 9 + 1;
    let flag = index.is_multiple_of(2);
    let mut profile = LanguageProfile::Legacy;
    let mut heap = 4096;
    let pass = |v| Oracle::Values(vec![Value::I64(v)], String::new());
    let fail = |code| Oracle::Reject(code, None);
    let own = |subcode| Oracle::Reject("E0300", Some(subcode));
    let (name, source, oracle) = match family {
        0 => (
            "i64-expression",
            format!("fn main()->i64{{{e}}}"),
            pass(value),
        ),
        1 => (
            "i32-expression",
            format!("fn main()->i32{{{}}}", narrow_expression(&e)),
            Oracle::Values(vec![Value::I32(value as i32)], String::new()),
        ),
        2 => (
            "f32-dyadic",
            format!("fn main()->f32{{{n}.5f32 0.5f32 *}}"),
            Oracle::Values(vec![Value::F32((n as f32 + 0.5) * 0.5)], String::new()),
        ),
        3 => (
            "f64-dyadic",
            format!("fn main()->f64{{-{n}.25f64 0.5f64 +}}"),
            Oracle::Values(vec![Value::F64(-(n as f64 + 0.25) + 0.5)], String::new()),
        ),
        4 => (
            "wrapping-edge",
            format!("fn main()->i64{{9223372036854775807 {n} +}}"),
            pass(i64::MAX.wrapping_add(n)),
        ),
        5 => (
            "comparison",
            format!("fn main()->bool{{{e} {n} <}}"),
            Oracle::Values(vec![Value::Bool(value < n)], String::new()),
        ),
        6 => (
            "declared-word-row",
            format!("word helper[i64--i64]{{dup +}} fn main()->(bool,i64){{true {e} helper}}"),
            Oracle::Values(
                vec![Value::Bool(true), Value::I64(value.wrapping_mul(2))],
                String::new(),
            ),
        ),
        7 => (
            "tuple-results",
            format!("fn main()->(i64,bool,){{{e} {flag}}}"),
            Oracle::Values(vec![Value::I64(value), Value::Bool(flag)], String::new()),
        ),
        8 => (
            "lexical-binding",
            format!("fn main()->i64{{{e} let x x x *}}"),
            pass(value.wrapping_mul(value)),
        ),
        9 => (
            "forward-named-call",
            format!("fn main()->i64{{{e} helper}} fn helper(x i64)->i64{{x {n} -}}"),
            pass(value.wrapping_sub(n)),
        ),
        10 => (
            "continuing-branches",
            format!("fn main()->i64{{{e} {flag} if{{{n} +}}else{{{n} -}}}}"),
            pass(if flag {
                value.wrapping_add(n)
            } else {
                value.wrapping_sub(n)
            }),
        ),
        11 => (
            "carried-loop",
            format!("fn main()->i64{{{e} {count} while{{dup 0 >}}{{1 -}} drop}}"),
            pass(value),
        ),
        12 => (
            "ordered-output",
            format!("fn main(){{{e} dup println {n} + println}}"),
            Oracle::Values(vec![], format!("{value}\n{}\n", value.wrapping_add(n))),
        ),
        13 => (
            "initialized-buffer",
            format!(
                "fn main()->(i64,i64){{{n} buffer.new let b b buffer.len b {} buffer.get}}",
                n - 1
            ),
            Oracle::Values(vec![Value::I64(n), Value::I64(0)], String::new()),
        ),
        14 => (
            "shared-mode-alias",
            format!(
                "fn helper(in a Buffer<i64>,in b Buffer<i64>)->i64{{a buffer.len b buffer.len +}} fn main()->i64{{{n} buffer.new let b b b helper}}"
            ),
            pass(2 * n),
        ),
        15 => (
            "inout-mode",
            format!(
                "fn helper(inout b Buffer<i64>,x i64){{b 0 x buffer.set}} fn main()->i64{{1 buffer.new let b b {e} helper b 0 buffer.get}}"
            ),
            pass(value),
        ),
        16 => (
            "take-return-transfer",
            format!(
                "fn helper(take b Buffer<i64>)->Buffer<i64>{{b}} fn main()->i64{{{size} buffer.new let b b 0 {e} buffer.set b helper 0 buffer.get}}"
            ),
            pass(value),
        ),
        17 => (
            "nested-reborrow",
            format!(
                "fn write(inout b Buffer<i64>,x i64){{b 0 x buffer.set}} fn helper(inout b Buffer<i64>,x i64){{b x write}} fn main()->i64{{1 buffer.new let b b {e} helper b 0 buffer.get}}"
            ),
            pass(value),
        ),
        18 => {
            heap = 8;
            (
                "loop-local-cleanup",
                format!(
                    "fn main()->i64{{{e} {count} while{{dup 0 >}}{{1 buffer.new let b b 0 {n} buffer.set 1 -}} drop}}"
                ),
                pass(value),
            )
        }
        19 => {
            profile = LanguageProfile::RowEffectsExperiment0;
            (
                "inferred-arithmetic",
                format!("word helper infer{{{n} +}} fn main()->i64 effects []{{{e} helper}}"),
                pass(value.wrapping_add(n)),
            )
        }
        20 => {
            profile = LanguageProfile::RowEffectsExperiment0;
            (
                "inferred-row-prefix",
                format!(
                    "word helper infer{{dup}} fn main()->(bool,i64,i64) effects []{{{flag} {e} helper}}"
                ),
                Oracle::Values(
                    vec![Value::Bool(flag), Value::I64(value), Value::I64(value)],
                    String::new(),
                ),
            )
        }
        21 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-copy",
                format!(
                    "word helper generic[T] where[T Copy][T--T T] effects []{{dup}} fn main()->i64 effects []{{{e} generic.call helper[i64] +}}"
                ),
                pass(value.wrapping_mul(2)),
            )
        }
        22 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-numeric",
                format!(
                    "word helper generic[T] where[T Numeric][T T--T] effects []{{*}} fn main()->i64 effects []{{{e} {n} generic.call helper[i64]}}"
                ),
                pass(value.wrapping_mul(n)),
            )
        }
        23 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-forwarded-integer",
                format!(
                    "word helper generic[T] where[T Integer][T--i64] effects []{{i64.cast}} word forward generic[U] where[U Integer][U--i64] effects []{{generic.call helper[U]}} fn main()->i64 effects []{{{} generic.call forward[i32]}}",
                    narrow_expression(&e)
                ),
                pass(value as i32 as i64),
            )
        }
        24 => {
            profile = LanguageProfile::RowEffectsExperiment0;
            (
                "bottom-continuing-arm",
                format!(
                    "fn helper(x bool)->i64 effects [trap]{{x if{{trap}}else{{{e}}}}} fn main()->i64 effects [trap]{{false helper}}"
                ),
                pass(value),
            )
        }
        25 => (
            "i64-literal-overflow",
            format!("fn main()->i64{{{} {e} +}}", i64::MAX as u128 + n as u128),
            fail("E0105"),
        ),
        26 => (
            "i32-literal-overflow",
            format!(
                "fn main()->i32{{{}i32 {} +}}",
                i32::MAX as i64 + n,
                narrow_expression(&e)
            ),
            fail("E0105"),
        ),
        27 => (
            "nonfinite-float-literal",
            format!("fn main()->f64{{{n}e{}f64}}", 400 + index),
            fail("E0105"),
        ),
        28 => (
            "malformed-numeric-atom",
            format!("fn main()->i64{{{n}__{} {e} +}}", index + 2),
            fail("E0105"),
        ),
        29 => (
            "mixed-integer-types",
            format!("fn main()->i64{{{e} {n}i32 +}}"),
            fail("E0205"),
        ),
        30 => (
            "boolean-arithmetic",
            format!("fn main()->i64{{{e} {flag} +}}"),
            fail("E0205"),
        ),
        31 => (
            "operand-underflow",
            format!("fn main()->i64{{{e} +}}"),
            fail("E0204"),
        ),
        32 => (
            "return-type-mismatch",
            format!("fn main()->bool{{{e}}}"),
            fail("E0206"),
        ),
        33 => (
            "extra-return-row",
            format!("fn main()->i64{{{e} {n}}}"),
            fail("E0206"),
        ),
        34 => (
            "branch-row-mismatch",
            format!("fn main()->i64{{{flag} if{{{e}}}else{{}}}}"),
            fail("E0207"),
        ),
        35 => (
            "branch-condition-type",
            format!("fn main()->i64{{{e} if{{{n}}}else{{0}}}}"),
            fail("E0205"),
        ),
        36 => (
            "loop-growing-backedge",
            format!("fn main(){{while{{{flag}}}{{{e}}}}}"),
            fail("E0208"),
        ),
        37 => (
            "loop-growing-condition",
            format!("fn main(){{while{{{e} {flag}}}{{}}}}"),
            fail("E0208"),
        ),
        38 => (
            "live-binding-shadow",
            format!("fn main()->i64{{{e} let x {n} let x x}}"),
            fail("E0202"),
        ),
        39 => (
            "block-binding-escape",
            format!("fn main()->i64{{{flag} if{{{e} let x}} x}}"),
            fail("E0203"),
        ),
        40 => (
            "affine-duplication",
            format!("fn main(){{{e} buffer.new dup drop drop}}"),
            fail("E0205"),
        ),
        41 => (
            "moved-binding-use",
            format!(
                "fn main()->i64{{{size} buffer.new let b b let c c 0 {e} buffer.set b buffer.len}}"
            ),
            own("O100"),
        ),
        42 => (
            "exclusive-alias",
            format!(
                "fn helper(inout a Buffer<i64>,inout b Buffer<i64>,x i64){{a 0 x buffer.set}} fn main(){{{size} buffer.new let b b b {e} helper}}"
            ),
            own("O101"),
        ),
        43 => (
            "shared-input-write",
            format!(
                "fn helper(in b Buffer<i64>){{b 0 {e} buffer.set}} fn main(){{{size} buffer.new helper}}"
            ),
            own("O101"),
        ),
        44 => (
            "borrowed-owner-return",
            format!(
                "fn helper(in b Buffer<i64>)->Buffer<i64>{{b {} buffer.get drop b}} fn main(){{{n} buffer.new helper drop}}",
                n - 1
            ),
            own("O107"),
        ),
        45 => {
            profile = LanguageProfile::RowEffectsExperiment0;
            (
                "effect-understatement",
                format!("fn main() effects []{{{e} println}}"),
                fail("EF002"),
            )
        }
        46 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-rigid-literal",
                format!(
                    "word helper generic[T] where[T Numeric][T--T] effects []{{{e} +}} fn main()->i64 effects []{{{n} generic.call helper[i64]}}"
                ),
                fail("G002"),
            )
        }
        47 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-domain-rejection",
                format!(
                    "word helper generic[T] where[T Integer][T--i64] effects []{{i64.cast}} fn main()->i64 effects []{{{n}.5f32 generic.call helper[f32]}}"
                ),
                fail("G002"),
            )
        }
        48 => {
            profile = LanguageProfile::AnnotatedGenericsExperiment0;
            (
                "generic-resource-operation",
                format!(
                    "word helper generic[T] where[T Copy][T--T] effects [allocation trap]{{{e} buffer.new buffer.drop}} fn main()->i64 effects [allocation trap]{{{n} generic.call helper[i64]}}"
                ),
                fail("G004"),
            )
        }
        49 => {
            profile = LanguageProfile::RowEffectsExperiment0;
            (
                "bottom-known-type-conflict",
                format!("fn main() effects [trap]{{trap {e} {flag} +}}"),
                fail("E0205"),
            )
        }
        _ => unreachable!(),
    };
    Case {
        family: name,
        index,
        profile,
        source,
        oracle,
        heap,
    }
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Independent source normalization: comments and whitespace are erased, grammar
// punctuation is split, valid equivalent scalar numeric spellings are canonical.
// Names are fixed throughout the generator; no alpha-renaming contributes cases.
fn normalize(source: &str) -> String {
    let stripped = source
        .lines()
        .map(|line| line.split('#').next().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    let mut atoms = Vec::new();
    let chars: Vec<char> = stripped.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        if "(){}[],;".contains(chars[i]) {
            atoms.push(chars[i].to_string());
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && chars[i] == '-' && "->".contains(chars[i + 1]) {
            atoms.push(format!("-{}", chars[i + 1]));
            i += 2;
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && !"(){}[],;".contains(chars[i]) {
            if i + 1 < chars.len() && chars[i] == '-' && "->".contains(chars[i + 1]) {
                break;
            }
            i += 1;
        }
        let atom: String = chars[start..i].iter().collect();
        atoms.push(canonical_number(&atom));
    }
    atoms.join("\u{1f}")
}

fn canonical_number(atom: &str) -> String {
    let (body, suffix) = ["i32", "i64", "f32", "f64"]
        .iter()
        .find_map(|suffix| atom.strip_suffix(suffix).map(|body| (body, *suffix)))
        .unwrap_or((atom, ""));
    // Preserve invalid separator placement; normalizing it must not turn a
    // malformed literal into the hash of a valid source case.
    let bytes = body.as_bytes();
    if bytes.iter().enumerate().any(|(i, c)| {
        *c == b'_'
            && (i == 0
                || i + 1 == bytes.len()
                || !bytes[i - 1].is_ascii_digit()
                || !bytes[i + 1].is_ascii_digit())
    }) {
        return atom.into();
    }
    let digits = body.replace('_', "");
    if suffix == "f32" {
        if let Ok(number) = digits.parse::<f32>()
            && number.is_finite()
        {
            return format!("f32:{:08x}", number.to_bits());
        }
    } else if suffix == "f64" || (suffix.is_empty() && digits.contains(['.', 'e', 'E'])) {
        if let Ok(number) = digits.parse::<f64>()
            && number.is_finite()
        {
            return format!("f64:{:016x}", number.to_bits());
        }
    } else if let Ok(number) = digits.parse::<i128>() {
        return format!("{}:{number}", if suffix == "i32" { "i32" } else { "i64" });
    }
    atom.into()
}

fn source_identity(root: &Path) -> String {
    fn visit(path: &Path, paths: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, paths);
            } else {
                paths.push(path);
            }
        }
    }
    let mut paths = vec![
        root.join("Cargo.toml"),
        root.join("Cargo.lock"),
        root.join("tests/foundation_corpus.rs"),
        root.join("tests/common/grammar_coverage.rs"),
        root.join(grammar_coverage::FIXTURES),
    ];
    visit(&root.join("src"), &mut paths);
    visit(&root.join("docs/spec"), &mut paths);
    paths.sort();
    let mut hash = Sha256::new();
    for path in paths {
        let name = path.strip_prefix(root).unwrap().to_string_lossy();
        let bytes = fs::read(&path).unwrap();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hex(&hash.finalize())
}

fn staged_compile(case: &Case) -> Result<khan::CheckedProgram, (&'static str, khan::Diagnostic)> {
    let limits = Limits::default();
    let tokens = khan::lexer::lex(&case.source, &limits).map_err(|e| ("lex", e))?;
    if case.profile == LanguageProfile::AnnotatedGenericsExperiment0 {
        let source =
            khan::parser::parse_source(&tokens, &limits, case.profile).map_err(|e| ("parse", e))?;
        khan::check::check_generic_templates(&source, &limits)
            .map_err(|e| ("template-check", e))?;
    } else {
        let source = khan::parser::parse_with_profile(&tokens, &limits, case.profile)
            .map_err(|e| ("parse", e))?;
        khan::check::check_with_profile(source, &limits, case.profile).map_err(|e| ("check", e))?;
    }
    khan::compile_with_profile(&case.source, &limits, case.profile).map_err(|e| ("compile", e))
}

#[test]
fn seeded_foundation_source_milestone() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let identity = source_identity(root);
    let mut hashes = BTreeSet::new();
    let mut families = BTreeMap::<String, Json>::new();
    let mut profiles = BTreeMap::<String, Json>::new();
    let mut stages = BTreeMap::<String, usize>::new();
    let mut manifest = Vec::new();
    let mut passing = 0;
    let mut failing = 0;
    let mut asserted_rejections = 0usize;
    let mut corpus = Sha256::new();
    for family in 0..50 {
        for index in 0..PER_FAMILY {
            let case = case(family, index);
            let hash = digest(normalize(&case.source).as_bytes());
            assert!(
                hashes.insert(hash.clone()),
                "normalized duplicate {}:{}",
                case.family,
                case.index
            );
            corpus.update(hash.as_bytes());
            let context = format!(
                "family={} index={} seed={SEED:016x}\n{}",
                case.family, case.index, case.source
            );
            let (polarity, expected, stage) = match &case.oracle {
                Oracle::Values(expected, output) => {
                    let checked = staged_compile(&case)
                        .unwrap_or_else(|(stage, error)| panic!("{context}\n{stage}: {error}"));
                    let limits = RunLimits {
                        max_steps: 20_000,
                        max_heap_bytes: case.heap,
                        max_output_bytes: 4096,
                        ..RunLimits::default()
                    };
                    let actual = execute(&checked, "main", vec![], &limits)
                        .unwrap_or_else(|error| panic!("{context}\nexecution: {error}"));
                    assert_eq!(&actual.values, expected, "{context}");
                    assert_eq!(&actual.output, output, "{context}");
                    passing += 1;
                    (
                        "compile-pass",
                        format!("values={expected:?}; output={output:?}"),
                        "eval",
                    )
                }
                Oracle::Reject(code, subcode) => {
                    let (stage, error) = match staged_compile(&case) {
                        Err(e) => e,
                        Ok(_) => panic!("unexpected compile success: {context}"),
                    };
                    assert_eq!(error.code, *code, "{context}\n{error}");
                    asserted_rejections += 1;
                    if let Some(subcode) = subcode {
                        assert!(
                            error.message.contains(subcode),
                            "{context}\nmissing {subcode}: {error}"
                        );
                    }
                    assert!(
                        error.span.start <= error.span.end && error.span.end <= case.source.len(),
                        "{context}\ninvalid diagnostic span"
                    );
                    failing += 1;
                    (
                        "compile-fail",
                        format!("{code}/{}", subcode.unwrap_or("")),
                        stage,
                    )
                }
            };
            let profile_entry = profiles
                .entry(format!("{:?}", case.profile))
                .or_insert_with(|| json!({"compile-pass":0,"compile-fail":0}));
            profile_entry[polarity] = json!(profile_entry[polarity].as_u64().unwrap() + 1);
            *stages.entry(stage.into()).or_default() += 1;
            let entry = families.entry(case.family.into()).or_insert_with(|| json!({"cases": 0, "polarity": polarity, "profile": format!("{:?}", case.profile)}));
            entry["cases"] = json!(entry["cases"].as_u64().unwrap() + 1);
            manifest.push(json!({"family":case.family,"index":index,"normalized_source_sha256":hash,"source":case.source,"oracle":expected,"observed_stage":stage}));
        }
    }
    assert_eq!(hashes.len(), 5000);
    assert_eq!((passing, failing), (2500, 2500));
    // P001-G03 denominator and asserted-rejection fraction: every rejection
    // above compared its diagnostic code with an independent oracle.
    assert_eq!(asserted_rejections, failing);
    assert!(hashes.len() >= 5000, "P001-G03 denominator not reached");
    assert!(
        asserted_rejections * 100 >= hashes.len() * 40,
        "P001-G03 asserted rejection fraction below 40%"
    );
    let grammar = grammar_coverage::evaluate(root).unwrap_or_else(|errors| {
        panic!("grammar production coverage failed:\n{}", errors.join("\n"))
    });
    let regressions = minimized_regressions();
    assert_eq!(
        identity,
        source_identity(root),
        "compiler/spec/fixture changed during corpus execution; rerun against a stable workspace"
    );
    let report = json!({
        "schema":"foundation-corpus-evidence-v1", "command":COMMAND,
        "seed":format!("{SEED:016x}"), "generator":"xorshift64; family/index derivation in fixture",
        "source_identity_sha256":identity,
        "source_identity_scope":"length-framed sorted Cargo.toml, Cargo.lock, src/**, docs/spec/**, tests/foundation_corpus.rs, tests/common/grammar_coverage.rs and tests/fixtures/grammar/coverage-v1.json",
        "normalization":"independent tokens; strip comments/whitespace; canonical scalar numeric values; fixed source identifiers",
        "distinct_normalized_cases":hashes.len(),"compile_pass":passing,"compile_fail":failing,
        "compile_fail_percent":asserted_rejections * 100 / hashes.len(),
        "p001_g03":{
            "required_distinct_cases":5000,"distinct_cases":hashes.len(),
            "denominator_met":hashes.len() >= 5000,
            "required_asserted_rejection_percent":40,
            "asserted_rejections":asserted_rejections,
            "asserted_rejection_percent":asserted_rejections as f64 * 100.0 / hashes.len() as f64,
            "fraction_met":asserted_rejections * 100 >= hashes.len() * 40,
            "scope":"coverage milestone for the supported scalar/resource/row/generic subset; not proof of correctness or whole-language coverage"
        },
        "grammar_production_coverage":grammar_coverage::report(&grammar),"families":families,"profiles":profiles,"terminal_stages":stages,
        "corpus_sha256":hex(&corpus.finalize()),"minimized_regressions":regressions,
        "limitations":"Local lexer/parser/checker and bounded reference execution of implemented scalar/resource/row/generic profiles. No proof, whole-language/task completion, backend/device execution, recovery completeness or performance qualification. Minimized representatives are separately executed and not added to the milestone count."
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if let Some(directory) = std::env::var_os("KHAN_FOUNDATION_CORPUS_REPORT_DIR") {
        let directory = PathBuf::from(directory);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("foundation-corpus-report.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        fs::write(
            directory.join("foundation-corpus-cases.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }
}

fn minimized_regressions() -> Vec<Json> {
    let mut report = Vec::new();
    for (profile, source, code, subcode) in [
        (LanguageProfile::Legacy, "fn main(){+}", "E0204", None),
        (
            LanguageProfile::Legacy,
            "fn main(){1 true +}",
            "E0205",
            None,
        ),
        (
            LanguageProfile::Legacy,
            "fn main(){true if{1}else{}}",
            "E0207",
            None,
        ),
        (
            LanguageProfile::Legacy,
            "fn main(){while{true}{1}}",
            "E0208",
            None,
        ),
        (
            LanguageProfile::Legacy,
            "fn main(){1 buffer.new dup}",
            "E0205",
            None,
        ),
        (
            LanguageProfile::Legacy,
            "fn main(){1 buffer.new let b b buffer.drop b buffer.drop}",
            "E0300",
            Some("O100"),
        ),
        (
            LanguageProfile::RowEffectsExperiment0,
            "fn main() effects []{1 println}",
            "EF002",
            None,
        ),
        (
            LanguageProfile::RowEffectsExperiment0,
            "fn main() effects [trap]{trap 1 true +}",
            "E0205",
            None,
        ),
        (
            LanguageProfile::AnnotatedGenericsExperiment0,
            "word helper generic[T] where[T Numeric][T--T] effects []{1 +}",
            "G002",
            None,
        ),
    ] {
        let c = Case {
            family: "minimized",
            index: 0,
            profile,
            source: source.into(),
            oracle: Oracle::Reject(code, subcode),
            heap: 4096,
        };
        let (stage, error) = staged_compile(&c).unwrap_err();
        assert_eq!(error.code, code, "minimized: {source}: {error}");
        if let Some(subcode) = subcode {
            assert!(error.message.contains(subcode));
        }
        report.push(json!({"source":source,"profile":format!("{profile:?}"),"code":code,"ownership_code":subcode,"stage":stage}));
    }
    // Numeric boundary and bottom regressions are successes, with independent
    // integer wrap and runtime trap oracles; they do not inflate the case count.
    for (source, expected) in [
        ("fn main()->i64{-9223372036854775808}", Value::I64(i64::MIN)),
        ("fn main()->i32{-2147483648i32}", Value::I32(i32::MIN)),
        (
            "fn main()->i64{9223372036854775807 1 +}",
            Value::I64(i64::MIN),
        ),
    ] {
        let checked = khan::compile(source).unwrap();
        assert_eq!(
            execute(&checked, "main", vec![], &RunLimits::default())
                .unwrap()
                .values,
            vec![expected.clone()]
        );
        report.push(json!({"source":source,"values":format!("{expected:?}")}));
    }
    let source = "fn main()->i64 effects [trap]{trap +}";
    let checked = khan::compile_with_profile(
        source,
        &Limits::default(),
        LanguageProfile::RowEffectsExperiment0,
    )
    .unwrap();
    assert_eq!(
        execute(&checked, "main", vec![], &RunLimits::default())
            .unwrap_err()
            .code,
        "R012"
    );
    report.push(json!({"source":source,"runtime_code":"R012"}));
    report
}

#[test]
fn normalization_erases_cosmetic_and_numeric_equivalence() {
    assert_eq!(
        normalize("fn main()->i64{+01_0i64} # comment"),
        normalize("fn main () -> i64 { 10 }")
    );
    assert_eq!(
        normalize("fn main()->f32{1.0f32}"),
        normalize("fn main()->f32{1e0f32}")
    );
    assert_ne!(normalize("fn main(){1__0}"), normalize("fn main(){10}"));
    assert_ne!(
        normalize("fn main(){1.0i32}"),
        normalize("fn main(){1.0f64}")
    );
    assert_ne!(
        normalize("fn main(){-0.0f32}"),
        normalize("fn main(){0.0f32}")
    );
}
