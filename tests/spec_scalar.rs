//! Executable assertions for `docs/spec/scalar-semantics.md` rules that earlier
//! audits found implemented but unasserted. Every expectation below is stated by
//! the spec text (stack effects, truncating division, fixed-width bitwise words,
//! float conversion limits, host float arithmetic, and the shortest round-trip
//! printing contract on the reference runner and the Wasm host).

use khan::{
    compile,
    eval::{RunLimits, execute},
};
use std::path::PathBuf;
use std::process::Command;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("khan-spec-scalar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Scratch {
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(source: &str) -> Result<String, khan::source::Diagnostic> {
    Ok(execute(&compile(source)?, "main", vec![], &RunLimits::default())?.output)
}

fn output(source: &str) -> String {
    run(source).unwrap_or_else(|error| panic!("{source}: {error}"))
}

fn error_code(source: &str) -> &'static str {
    run(source).expect_err(source).code
}

/// scalar-semantics.md Builtins: `dup`/`drop`, `swap`, `over` and `rot` stack
/// effects. `println` pops the top, so printed order reads top-of-stack first.
#[test]
fn stack_shuffle_words_produce_the_documented_orders() {
    // a b c -> b c a : top-first print is a, c, b.
    assert_eq!(
        output("fn main() { 1 2 3 rot println println println }"),
        "1\n3\n2\n"
    );
    // a b -> b a : top-first print is a, b.
    assert_eq!(output("fn main() { 1 2 swap println println }"), "1\n2\n");
    // a b -> a b a : top-first print is a, b, a.
    assert_eq!(
        output("fn main() { 1 2 over println println println }"),
        "1\n2\n1\n"
    );
    // a -> a a, then a -> (drop leaves the earlier element).
    assert_eq!(output("fn main() { 5 dup println println }"), "5\n5\n");
    assert_eq!(output("fn main() { 4 5 drop println }"), "4\n");
    // Three rotations restore the original stack.
    assert_eq!(
        output("fn main() { 1 2 3 rot rot rot println println println }"),
        "3\n2\n1\n"
    );
}

/// scalar-semantics.md: division truncates toward zero and the remainder
/// follows the dividend's sign, for both integer widths.
#[test]
fn division_truncates_toward_zero_and_remainder_follows_the_dividend() {
    let cases: [(i64, i64, i64, i64); 6] = [
        (-7, 2, -3, -1),
        (7, -2, -3, 1),
        (-7, -2, 3, -1),
        (7, 2, 3, 1),
        (-1, 5, 0, -1),
        (1, -5, 0, 1),
    ];
    for (a, b, q, r) in cases {
        let wide = format!("fn main() {{ {a} {b} / println {a} {b} % println }}");
        assert_eq!(output(&wide), format!("{q}\n{r}\n"), "{wide}");
        let narrow = format!(
            "fn main() {{ {a} i32.cast {b} i32.cast / println {a} i32.cast {b} i32.cast % println }}"
        );
        assert_eq!(output(&narrow), format!("{q}\n{r}\n"), "{narrow}");
    }
    // MIN % -1 traps (R002), division by zero traps (R001), for both words.
    assert_eq!(
        error_code("fn main() { -9223372036854775808 -1 % drop }"),
        "R002"
    );
    assert_eq!(error_code("fn main() { 5 0 % drop }"), "R001");
}

/// scalar-semantics.md: bitwise words operate on the fixed-width representation.
#[test]
fn bitwise_words_use_the_fixed_width_two_complement_representation() {
    assert_eq!(
        output("fn main() { 6 3 & println 6 3 | println 6 3 ^ println }"),
        "2\n7\n5\n"
    );
    // i32: sign bits stay inside 32 bits.
    assert_eq!(
        output(
            "fn main() { -1 i32.cast 15 i32.cast ^ println -1 i32.cast 255 i32.cast & println }"
        ),
        "-16\n255\n"
    );
    // Left shift discards high bits at the operand width: 1 << 31 is i32::MIN,
    // 0x40000000 << 1 wraps to i32::MIN, and 1 << 62 / 1 << 63 follow i64.
    assert_eq!(
        output(
            "fn main() { 1 i32.cast 31 i32.cast << println 1073741824 i32.cast 1 i32.cast << println }"
        ),
        "-2147483648\n-2147483648\n"
    );
    assert_eq!(
        output("fn main() { 1 62 << println 1 63 << println }"),
        "4611686018427387904\n-9223372036854775808\n"
    );
    // Right shift sign-extends within the width.
    assert_eq!(
        output(
            "fn main() { -8 i32.cast 1 i32.cast >> println -1 63 >> println -1 i32.cast 31 i32.cast >> println }"
        ),
        "-4\n-1\n-1\n"
    );
    // The shift count is checked against the operand width: i32 rejects 32,
    // i64 accepts 32 but rejects 64; negative counts trap too.
    assert_eq!(
        error_code("fn main() { 1 i32.cast 32 i32.cast << drop }"),
        "R003"
    );
    assert_eq!(error_code("fn main() { 1 64 >> drop }"), "R003");
    assert_eq!(error_code("fn main() { 1 -1 << drop }"), "R003");
    assert_eq!(output("fn main() { 1 32 << println }"), "4294967296\n");
}

/// scalar-semantics.md: integer to float conversions may round (ties to even),
/// finite `f64` larger in magnitude than `f32::MAX` trap with R004 when
/// narrowed, and runtime NaN/infinity stay floating values.
#[test]
fn float_conversions_round_trap_and_preserve_nonfinite_values() {
    // 2^24 + 1 is not representable in binary32: ties-to-even gives 2^24.
    // 2^24 + 3 rounds to 2^24 + 4.
    assert_eq!(
        output("fn main() { 16777217 f32.cast println 16777219 f32.cast println }"),
        "16777216\n16777220\n"
    );
    assert_eq!(
        output("fn main() { 2147483647 i32.cast f32.cast println }"),
        "2147483600\n"
    );
    assert_eq!(
        output("fn main() { 9223372036854775807 f32.cast println }"),
        "9223372000000000000\n"
    );
    assert_eq!(
        output("fn main() { 9223372036854775807 f64.cast println }"),
        "9223372036854776000\n"
    );
    // f32::MAX as an exact f64 still narrows; the next f64 above it traps, and
    // so does the f64 spelling `3.4028235e38`, which is above f32::MAX.
    assert_eq!(
        output("fn main() { 3.4028234663852886e38f64 f32.cast println }"),
        "340282350000000000000000000000000000000\n"
    );
    assert_eq!(
        error_code("fn main() { 3.4028235e38f64 f32.cast drop }"),
        "R004"
    );
    assert_eq!(error_code("fn main() { 1.0e39f64 f32.cast drop }"), "R004");
    assert_eq!(error_code("fn main() { -1.0e39f64 f32.cast drop }"), "R004");
    // Floating NaN/infinity generated during execution stay floating.
    assert_eq!(
        output(
            "fn main() { 1.0f64 0.0f64 / f32.cast println -1.0f64 0.0f64 / f32.cast println 0.0f64 0.0f64 / f32.cast println }"
        ),
        "inf\n-inf\nNaN\n"
    );
    // Float-to-integer conversion truncates then range checks; NaN/inf trap.
    assert_eq!(
        output("fn main() { -2.9f64 i64.cast println 2.9f32 i32.cast println }"),
        "-2\n2\n"
    );
    assert_eq!(
        error_code("fn main() { 1.0f64 0.0f64 / i64.cast drop }"),
        "R004"
    );
    assert_eq!(
        error_code("fn main() { 0.0f64 0.0f64 / i32.cast drop }"),
        "R004"
    );
}

/// scalar-semantics.md: floating operations use the host's `f32`/`f64`
/// operations including division by zero and NaN comparisons.
#[test]
fn floating_operations_follow_host_ieee_behavior() {
    assert_eq!(
        output(
            "fn main() { 1.0f64 0.0f64 / println -1.0f64 0.0f64 / println 0.0f64 0.0f64 / println 1.0f32 0.0f32 / println 0.0f64 neg println }"
        ),
        "inf\n-inf\nNaN\ninf\n-0\n"
    );
    // A NaN is unequal to everything, itself included; all orderings are false.
    for ty in ["f32", "f64"] {
        let nan = format!("0.0{ty} 0.0{ty} /");
        let one = format!("1.0{ty}");
        let source = format!(
            "fn main() {{ {nan} {nan} == println {nan} {nan} != println {nan} {one} < println {nan} {one} <= println {nan} {one} > println {nan} {one} >= println {one} {nan} == println {one} {nan} != println }}"
        );
        assert_eq!(
            output(&source),
            "false\ntrue\nfalse\nfalse\nfalse\nfalse\nfalse\ntrue\n",
            "{source}"
        );
    }
    // -0 == 0, and inf arithmetic follows IEEE.
    assert_eq!(
        output(
            "fn main() { 0.0f64 neg 0.0f64 == println 1.0f64 0.0f64 / 1.0f64 0.0f64 / - println 1.0f64 0.0f64 / 1.0f64 0.0f64 / + println }"
        ),
        "true\nNaN\ninf\n"
    );
}

// ---- printing contract (SCALAR-019, SCALAR-020) ------------------------------

/// Deterministic xorshift so the oracle sample is identical on every run.
struct Seeded(u64);
impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Builds one Khan program that prints a seeded sample of finite f32/f64 values
/// plus the spec's hand-picked cases, and the exact expected text produced by
/// Rust's `Display` (the spec's stated contract).
fn print_corpus() -> (String, String) {
    let mut rng = Seeded(0x9E37_79B9_7F4A_7C15);
    let mut body = String::new();
    let mut expected = String::new();
    // Hand-picked: ties use the larger magnitude, exponent forms expand, signed
    // zero and nonfinite forms are named, extremes expand fully.
    let fixed64: [f64; 12] = [
        // 1e15 + 0.25 is exactly representable; spelled as a sum because the
        // decimal literal trips clippy::excessive_precision.
        1.0e15 + 0.25,
        -(1.0e15 + 0.25),
        1.0e21,
        1.0e-7,
        0.3,
        100.0,
        5.0e-324,
        f64::MAX,
        f64::MIN_POSITIVE,
        123456789.125,
        -0.0,
        0.0,
    ];
    for v in fixed64 {
        body.push_str(&format!("{:e}f64 println ", v));
        expected.push_str(&format!("{v}\n"));
    }
    let fixed32: [f32; 8] = [
        0.1,
        16777216.0,
        f32::MAX,
        1.0e-45,
        f32::MIN_POSITIVE,
        1.5e10,
        -0.0,
        0.0,
    ];
    for v in fixed32 {
        body.push_str(&format!("{:e}f32 println ", v));
        expected.push_str(&format!("{v}\n"));
    }
    let mut taken = 0;
    while taken < 80 {
        let bits = rng.next();
        let v = f64::from_bits(bits);
        if v.is_finite() {
            body.push_str(&format!("{:e}f64 println ", v));
            expected.push_str(&format!("{v}\n"));
            taken += 1;
        }
    }
    taken = 0;
    while taken < 80 {
        let v = f32::from_bits((rng.next() >> 32) as u32);
        if v.is_finite() {
            body.push_str(&format!("{:e}f32 println ", v));
            expected.push_str(&format!("{v}\n"));
            taken += 1;
        }
    }
    // Computed nonfinite values.
    body.push_str(
        "1.0f64 0.0f64 / println -1.0f64 0.0f64 / println 0.0f64 0.0f64 / println 1.0f32 0.0f32 / println -1.0f32 0.0f32 / println 0.0f32 0.0f32 / println ",
    );
    expected.push_str("inf\n-inf\nNaN\ninf\n-inf\nNaN\n");
    (format!("fn main() {{ {body} }}"), expected)
}

#[test]
fn reference_runner_prints_floats_like_rust_display() {
    let (source, expected) = print_corpus();
    assert_eq!(output(&source), expected);
    // The spec's explicit tie example, spelled out independently of the corpus.
    assert_eq!(
        output("fn main() { 1000000000000000.25f64 println 1000000000000000.25f64 neg println }"),
        "1000000000000000.3\n-1000000000000000.3\n"
    );
    // Signed ints decimal, bools true/false.
    assert_eq!(
        output(
            "fn main() { -9223372036854775808 println -2147483648 i32.cast println true println false println }"
        ),
        "-9223372036854775808\n-2147483648\ntrue\nfalse\n"
    );
}

/// scalar-semantics.md: the Wasm host formats binary32 separately from JS
/// binary64, expands exponent notation, keeps signed zero and checks binary64
/// decimal midpoints. The emitted module is built by the real CLI and executed
/// through the real `web/wasm-runtime.mjs` loader under Node.
#[test]
fn wasm_host_prints_the_same_float_text_as_the_reference_oracle() {
    let scratch = Scratch::new("wasm-floats");
    let (source, expected) = print_corpus();
    let kh = scratch.0.join("floats.kh");
    let wasm = scratch.0.join("floats.wasm");
    std::fs::write(&kh, &source).unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_khan"))
        .arg("build")
        .arg(&kh)
        .args(["--target", "wasm32-web", "-o"])
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let loader = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web/wasm-runtime.mjs");
    let node = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            "import {readFile} from 'node:fs/promises';import {pathToFileURL} from 'node:url';const {instantiatePackage}=await import(pathToFileURL(process.argv[1]));const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));const bytes=await readFile(process.argv[2]);let stdout='';const runtime=await instantiatePackage(manifest,bytes,{output:t=>stdout+=t});runtime.call('main');process.stdout.write(stdout);runtime.dispose();",
        ])
        .arg(&loader)
        .arg(&wasm)
        .arg(wasm.with_extension("web.json"))
        .output()
        .expect("node must be on PATH to execute the emitted Wasm");
    assert!(node.status.success(), "{node:?}");
    assert_eq!(String::from_utf8(node.stdout).unwrap(), expected);
}

// ---- ADR-K001 AC01: grammar/parser agreement per production ------------------

fn parse_then_check(
    source: &str,
) -> (
    Result<(), khan::source::Diagnostic>,
    Result<(), khan::source::Diagnostic>,
) {
    let limits = khan::source::Limits::default();
    let parsed =
        khan::lexer::lex(source, &limits).and_then(|tokens| khan::parser::parse(&tokens, &limits));
    match parsed {
        Err(error) => (Err(error.clone()), Err(error)),
        Ok(program) => (Ok(()), khan::check::check(program, &limits).map(|_| ())),
    }
}

/// grammar.md EBNF: one accepting and one rejecting fixture for every
/// production (program, function, parameters, parameter, results, word, type,
/// block, literal, operand_word, let, if, if/else, while), with exact diagnostic
/// codes. Ill-typed programs parse (syntactic acceptance) but fail checking.
#[test]
fn every_grammar_production_has_agreeing_accepting_and_rejecting_fixtures() {
    let accepted = [
        // program = { function | word }: empty, functions and words mixed.
        "",
        "fn main() {} word w [--] {}",
        // function / parameters / parameter, including a trailing comma.
        "fn f() {} fn main() {}",
        "fn f(a i64, b bool,) {} fn main() {}",
        // results: bare type, tuple, empty tuple, tuple with trailing comma.
        "fn f() -> i64 { 1 } fn main() {}",
        "fn f() -> (i64, bool) { 1 true } fn main() {}",
        "fn f() -> () {} fn main() {}",
        "fn f() -> (i64,) { 1 } fn main() {}",
        // word with `--`, populated and empty sides.
        "word w [i64 -- i64] { dup + } fn main() {}",
        "word e [--] {} fn main() {}",
        // type: all five scalar types.
        "fn f(a i32, b i64, c bool, d f32, e f64) {} fn main() {}",
        // literals: underscores, suffixes, float forms, signs.
        "fn main() { 1_000 println 7i32 println 1. println 1.25 println 1e-3 println 1f32 println 1_024.5f64 println 1E3 println -5 println +5 println }",
        // let, if, if/else, while, nested blocks, comments.
        "fn main() { 1 let x x drop }",
        "fn main() { true if { 1 drop } }",
        "fn main() { true if { 1 } else { 2 } drop }",
        "fn main() { 0 while { dup 3 < } { 1 + } drop }",
        "fn main() { # a comment through the end of the line\n }",
        "fn main() { true if { true if { } } }",
    ];
    for source in accepted {
        let (parsed, checked) = parse_then_check(source);
        assert!(parsed.is_ok(), "parser must accept {source:?}: {parsed:?}");
        assert!(
            checked.is_ok(),
            "checker must accept {source:?}: {checked:?}"
        );
    }
    let syntax_errors = [
        ("fn main( {}", "E0102"), // parameter list / identifier position
        ("word w i64 -- i64 { } fn main() {}", "E0100"), // word signature needs brackets
        ("word w [i64 i64] { } fn main() {}", "E0103"), // `--` is not a type: word signature needs it
        ("fn f(a i64 b bool) {} fn main() {}", "E0100"), // parameters need commas
        ("fn f(a u8) {} fn main() {}", "E0103"),        // type production
        ("fn main() { let }", "E0102"),                 // let needs an identifier
        ("fn main() { let 5 }", "E0102"),
        ("fn main() { true if 1 }", "E0100"), // if needs a block
        ("fn main() { while { true } }", "E0100"), // while needs two blocks
        ("fn main() { 1 ; }", "E0100"),       // semicolons are not terminators
        ("fn main() { 1 2+ }", "E0105"),      // `2+` is one invalid atom
        ("fn main() { 99999999999999999999 }", "E0105"), // literal overflow
        ("fn main() { 1e999 }", "E0105"),     // nonfinite float literal
        ("fn main() { 0x10 }", "E0105"),      // no hexadecimal literals
    ];
    for (source, code) in syntax_errors {
        let (parsed, _) = parse_then_check(source);
        assert_eq!(parsed.expect_err(source).code, code, "{source}");
    }
    // Syntactically valid but ill-typed or ill-formed: parse succeeds, the
    // checker rejects with the semantic code.
    let semantic_errors = [
        ("fn main() { 1 true + }", "E0205"),
        ("fn main() { true if { 1 } else { } }", "E0207"),
        ("fn main() { 1 let x 2 let x }", "E0202"),
        ("fn main() {} fn main() {}", "E0201"),
        ("fn main() -> i64 { }", "E0206"),
        ("fn main() { .5 drop }", "E0203"), // `.5` is not a literal
        ("fn main() { 1 2 nosuchword }", "E0203"),
        ("fn main() { + }", "E0204"),
    ];
    for (source, code) in semantic_errors {
        let (parsed, checked) = parse_then_check(source);
        assert!(parsed.is_ok(), "{source} must parse: {parsed:?}");
        assert_eq!(checked.expect_err(source).code, code, "{source}");
    }
}

// ---- ADR-K002: typed stack effects -------------------------------------------

/// ADR-K002 K002-AC01: diagnostics show the source name of the failing
/// operation plus the before/after stack view (innermost failing operation,
/// top-of-stack last).
#[test]
fn diagnostics_name_the_operation_and_show_before_and_after_stacks() {
    let cases = [
        // empty-stack arithmetic
        (
            "fn main() { + }",
            "E0204",
            "operation: +\nbefore: []\nafter: []",
        ),
        // mixed incompatible operand types
        (
            "fn main() { 1 2.0f64 + }",
            "E0205",
            "operation: +\nbefore: [i64, f64]\nafter: []",
        ),
        // a user word named at the call site
        (
            "fn square(x i64) -> i64 { x x * } fn main() { true square }",
            "E0205",
            "operation: square\nbefore: [bool]\nafter: []",
        ),
        // branch result shapes
        (
            "fn main() { true if { 1 } else { 2.0f64 } }",
            "E0207",
            "operation: if\nbefore: [bool]\nafter: []",
        ),
        // unknown names are reported with the spelled name
        (
            "fn main() { y }",
            "E0203",
            "operation: y\nbefore: []\nafter: []",
        ),
    ];
    for (source, code, view) in cases {
        let error = compile(source)
            .err()
            .unwrap_or_else(|| panic!("{source} must fail"));
        assert_eq!(error.code, code, "{source}");
        assert!(
            error.message.ends_with(view),
            "{source}: {:?}",
            error.message
        );
    }
}

/// ADR-K002 K002-AC02: dup on a Copy scalar passes; dup on an owned buffer fails.
#[test]
fn dup_requires_a_copy_value() {
    assert_eq!(output("fn main() { 5 dup println println }"), "5\n5\n");
    let error = compile("fn f(take b Buffer<i64>) { b dup drop drop } fn main() {}")
        .err()
        .unwrap();
    assert_eq!(error.code, "E0205");
    assert!(
        error.message.starts_with("dup requires a Copy value"),
        "{}",
        error.message
    );
}

/// ADR-K002 obligations: runtime effect assertions are rejected, the only effect
/// syntax is the static closed `effects [...]` upper bound (row-effects profile),
/// and an unsafe annotation cannot stand in for missing checks.
#[test]
fn runtime_effect_assertions_do_not_exist_and_effect_labels_are_closed() {
    let limits = khan::source::Limits::default();
    let row = |source: &str| {
        khan::lexer::lex(source, &limits).and_then(|tokens| {
            khan::parser::parse_with_profile(
                &tokens,
                &limits,
                khan::check::LanguageProfile::RowEffectsExperiment0,
            )
            .and_then(|ast| {
                khan::check::check_with_profile(
                    ast,
                    &limits,
                    khan::check::LanguageProfile::RowEffectsExperiment0,
                )
            })
        })
    };
    for word in [
        "effects.assert",
        "assert.effects",
        "effect.assert",
        "unsafe.effects",
        "unsafe.assert",
        "unsafe.cast",
        "dyn.call",
        "call.dynamic",
    ] {
        let source = format!("fn main() effects [trap] {{ 1 {word} }}");
        assert_eq!(row(&source).expect_err(&source).code, "E0203", "{source}");
    }
    assert_eq!(
        row("fn main() effects [unknown-label] { }")
            .err()
            .unwrap()
            .code,
        "EF001"
    );
    assert_eq!(
        row("fn main() effects [trap trap] { }").err().unwrap().code,
        "EF001"
    );
}

/// ADR-K002 K002-AC03 (tail): no HIR dump contains a dynamic or `any` type node.
/// Every type that appears in a dump of the scalar, buffer, inferred-word and
/// generic profiles is one of the closed ground types.
#[test]
fn hir_dumps_contain_only_closed_ground_types() {
    let scratch = Scratch::new("hir");
    let corpus: [(&str, &[&str]); 5] = [
        (
            "fn sq(x i64)->i64{x x *} fn main(){ 3 sq println 1.5f32 2.0f32 + println 7i32 i64.cast println true if { 1 } else { 2 } drop }",
            &[],
        ),
        (
            "fn len(in b Buffer<i64>)->i64{b buffer.len} fn main(){ 4 buffer.new let b b len println b buffer.drop }",
            &[],
        ),
        (
            "word plus_one infer {1 +} word dup2 infer {dup dup} fn main() effects [trap host-io] { 41 plus_one println 1 dup2 drop drop drop }",
            &["--language-profile", "row-effects-experiment-0"],
        ),
        (
            "word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup } fn main() effects [] { 1 generic.call duplicate [i64] drop drop true generic.call duplicate [bool] drop drop }",
            &["--language-profile", "annotated-generics-experiment-0"],
        ),
        (
            "record Box generic [T] where [T Copy] { value T } word box generic [T] where [T Copy] [T -- Box[T]] effects [] { record.new Box[T] } fn main() effects [] { 1 generic.call box [i64] drop }",
            &["--language-profile", "data-types-experiment-0"],
        ),
    ];
    let closed = ["I64", "I32", "Bool", "F32", "F64", "BufferI64", "Defined"];
    for (index, (source, flags)) in corpus.iter().enumerate() {
        let path = scratch.file(&format!("p{index}.kh"), source);
        let mut command = Command::new(env!("CARGO_BIN_EXE_khan"));
        command.arg("inspect").arg(&path).arg("--hir").args(*flags);
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{source}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let dump = String::from_utf8(out.stdout).unwrap();
        let words: Vec<&str> = dump
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
            .collect();
        for forbidden in [
            "Any", "any", "Dynamic", "dynamic", "Unknown", "Opaque", "Erased", "TypeVar",
            "Variable",
        ] {
            assert!(
                !words.contains(&forbidden),
                "{source}: HIR dump names `{forbidden}`"
            );
        }
        // Every `Data(<type>)` / `Primitive(<type>)` payload is a closed ground type.
        let mut checked_types = 0;
        for window in words.windows(2) {
            if window[0] == "Data" || window[0] == "Primitive" {
                assert!(
                    closed.contains(&window[1]),
                    "{source}: unexpected type node {}",
                    window[1]
                );
                checked_types += 1;
            }
        }
        assert!(
            checked_types >= 6,
            "{source}: the dump lists its type table"
        );
    }
}

/// ADR-K002 browser extension: the same stack/type rules run before any lowering.
/// An ill-typed source is rejected with the checker diagnostic by every build
/// route (Wasm, LLVM and the WGSL kernel route) and no artifact is installed.
#[test]
fn ill_typed_sources_are_rejected_before_wasm_llvm_and_wgsl_lowering() {
    let scratch = Scratch::new("pre-lowering");
    let scalar = scratch.file("bad.kh", "fn main() { 1 true + }");
    let kernel = scratch.file(
        "bad_kernel.kh",
        "kernel bad(in x Buffer<f32>, inout y Buffer<f32>) {\n y gpu.index x gpu.index gpu.load 1u32 + gpu.store\n}\n",
    );
    let build = |input: &PathBuf, args: &[&str], output: &str| {
        let out_path = scratch.0.join(output);
        let result = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(input)
            .args(args)
            .arg("-o")
            .arg(&out_path)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{args:?}");
        assert!(
            !out_path.exists(),
            "{args:?}: rejected input must not install {output}"
        );
        assert!(!out_path.with_extension("web.json").exists());
        String::from_utf8_lossy(&result.stderr).into_owned()
    };
    for (args, output) in [
        (vec!["--target", "wasm32-web"], "bad.wasm"),
        (vec!["--emit", "llvm"], "bad.ll"),
        (vec!["--experimental-llvm"], "bad.native"),
    ] {
        let stderr = build(&scalar, &args, output);
        assert!(
            stderr.contains("E0205: nominal/ground types differ: i64 and bool"),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("operation: +\nbefore: [i64, bool]\nafter: []"),
            "{args:?}: {stderr}"
        );
    }
    let stderr = build(&kernel, &["--target", "webgpu-wgsl"], "bad.wgsl");
    assert!(
        stderr.contains("E0501: GPU binary operand types differ"),
        "{stderr}"
    );
}

/// ADR-K003 identifier rule: a Copy operand is read repeatedly; a non-Copy
/// operand passed to `in` is only loaned (twice in sequence is fine) and
/// `take` moves it, after which any further use fails; `inout` is a loan too.
#[test]
fn identifier_reads_loans_and_moves_follow_the_parameter_mode() {
    let helpers = "fn peek(in b Buffer<i64>) -> i64 { b buffer.len } fn eat(take b Buffer<i64>) { b buffer.drop } fn touch(inout b Buffer<i64>) { b 0 7 buffer.set }";
    let accepted = [
        // Copy scalars may be read any number of times.
        "fn main() { 5 let x x x + x * println }",
        // in, in, then take.
        "fn main() { 4 buffer.new let b b peek drop b peek drop b eat }",
        // inout then in then take.
        "fn main() { 4 buffer.new let b b touch b peek drop b eat }",
        // two sequential in loans without a final take.
        "fn main() { 4 buffer.new let b b peek drop b peek drop b buffer.drop }",
    ];
    for body in accepted {
        let source = format!("{helpers} {body}");
        assert!(
            compile(&source).is_ok(),
            "{body}: {:?}",
            compile(&source).err()
        );
    }
    let moved = [
        // use after take
        "fn main() { 4 buffer.new let b b eat b peek drop }",
        // take twice
        "fn main() { 4 buffer.new let b b eat b eat }",
        // loan after take, via inout
        "fn main() { 4 buffer.new let b b eat b touch }",
    ];
    for body in moved {
        let source = format!("{helpers} {body}");
        let error = compile(&source).err().unwrap_or_else(|| panic!("{body}"));
        assert_eq!(error.code, "E0300", "{body}");
        assert!(
            error.message.starts_with("O100 in main:"),
            "{body}: {}",
            error.message
        );
        assert!(
            error.message.contains("uninitialized, moved or dropped"),
            "{body}: {}",
            error.message
        );
    }
    // A non-Copy operand cannot be silently duplicated or implicitly consumed.
    let error = compile(&format!(
        "{helpers} fn main() {{ 4 buffer.new let b b dup eat eat }}"
    ))
    .err()
    .unwrap();
    assert_eq!(error.code, "E0205");
    assert!(
        error.message.starts_with("dup requires a Copy value"),
        "{}",
        error.message
    );
    let error = compile(&format!(
        "{helpers} fn main() {{ 4 buffer.new let b b b eat }}"
    ))
    .err()
    .unwrap();
    assert_eq!(
        error.code, "E0206",
        "an unconsumed extra owner is a result mismatch: {}",
        error.message
    );
}

/// ADR-K003 initial subset: no closures, quotations or implicit partial
/// application. Block values, binding a block and calling with too few operands are
/// all rejected with exact codes.
#[test]
fn closures_quotations_and_partial_application_do_not_exist() {
    let cases = [
        ("fn main() { { 1 } }", "E0100"), // a block is not an expression
        ("fn main() { 1 let f { f } }", "E0100"), // cannot bind a block
        ("fn main() { quote }", "E0203"), // no quotation word
        ("fn main() { 1 [ dup ] call }", "E0100"), // no bracketed quotation syntax
        (
            "fn add(a i64, b i64) -> i64 { a b + } fn main() { 1 add }",
            "E0204",
        ), // no partial application
        (
            "fn add(a i64, b i64) -> i64 { a b + } fn main() { add }",
            "E0204",
        ),
    ];
    for (source, code) in cases {
        assert_eq!(compile(source).expect_err(source).code, code, "{source}");
    }
}
