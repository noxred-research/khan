---
normative: true
language_profile: scalar-experiment-0
date: 2026-10-10
---

# Implemented scalar grammar

This is the legacy scalar profile. Explicitly selected [stack-row inference](inference.md)
adds `word ... infer` and declared effects; these clauses remain rejected here.

This document specifies the local executable scalar experiment. It does not accept the broader language ADRs or claim completion of PLAN-P001. The implementation is the Rust frontend under `src/`; the conformance cases are `tests/frontend.rs` and the production-to-fixture gate described under [Production coverage](#production-coverage). The additional synchronous buffer grammar and modes are specified separately in [resources](resources.md).

Source is UTF-8. Identifiers and tokens use ASCII; Unicode whitespace is accepted between tokens. `#` begins a comment through the end of the line. There are no strings, escaped identifiers or block comments. Scalar blocks have no semicolon statement terminators; the separate unsafe C extension uses a semicolon to terminate foreign declarations. Spans are half-open byte offsets into the original source.

Parentheses, braces, square brackets, commas, semicolons, `->` and `--` delimit tokens without surrounding spaces. Other consecutive non-whitespace characters form one atom: `1 2 +` is an expression, while `1 2+` is an invalid numeric atom. Identifier spelling is `[A-Za-z_][A-Za-z0-9_.]*`. Dots have no module-resolution meaning in this slice.

```ebnf
(* Syntactic grammar. Tokens are separated by whitespace and comments. *)
program           = { declaration } ;
declaration       = function | word ;
function          = "fn", identifier, "(", [ parameters ], ")",
                    [ "->", results ], block ;
parameters        = parameter, { ",", parameter }, [ "," ] ;
parameter         = identifier, type ;
results           = type | "(", [ type, { ",", type }, [ "," ] ], ")" ;
word              = "word", identifier, "[", { type }, "--", { type }, "]", block ;
type              = "i64" | "i32" | "bool" | "f32" | "f64" ;
block             = "{", { instruction }, "}" ;
instruction       = literal | let_binding | if_instruction | while_instruction
                  | operand_word ;
let_binding       = "let", identifier ;
if_instruction    = "if", block, [ "else", block ] ;
while_instruction = "while", block, block ;
operand_word      = ? any atom that is not a literal, "let", "if" or "while" ? ;

(* Literals. An atom whose first character is a digit, or a sign followed by a
   digit, is a numeric atom and must be a complete literal. *)
literal           = "true" | "false" | float_literal | integer_literal ;
integer_literal   = [ sign ], decimal_digits, [ int_suffix ] ;
float_literal     = [ sign ], decimal_digits, float_tail ;
float_tail        = fraction, [ exponent ], [ float_suffix ]
                  | exponent, [ float_suffix ]
                  | float_suffix ;
fraction          = ".", [ decimal_digits ] ;
exponent          = exponent_marker, [ sign ], decimal_digits ;
exponent_marker   = "e" | "E" ;
decimal_digits    = digit, { [ "_" ], digit } ;
digit             = ? an ASCII decimal digit ? ;
sign              = "+" | "-" ;
int_suffix        = "i32" | "i64" ;
float_suffix      = "f32" | "f64" ;

(* Lexical grammar. *)
identifier        = ? an atom matching [A-Za-z_][A-Za-z0-9_.]* ? ;
comment           = "#", { ? any character except line feed ? } ;
whitespace        = ? one Unicode White_Space character ? ;
```

`operand_word` denotes a local binding, a declared function/word, or a builtin. There is no overload resolution. Function names cannot collide with another declaration, scalar type, control keyword or builtin. Parameters and `let` bindings cannot shadow any live binding or declaration. Every function has an explicit signature; missing `->` means zero results. `word` signatures always contain `--` even when either side is empty.

Integer literals use signed decimal digits, optionally separated by underscores between digits. The default type is `i64`; suffixes `i32` and `i64` select the exact type. Floating literals have a decimal point, decimal exponent, or an explicit `f32`/`f64` suffix. An exponent uses `e` or `E` with an optional sign followed by digits. Floating atoms must begin with a decimal digit, optionally preceded by `+` or `-`; `.5` is not a literal. Decimal examples include `1.`, `1.25`, `1e-3`, `1f32`, and `1_024.5f64`. A leading sign is part of the numeric atom, so binary subtraction is a separate `-` atom. Literal overflow and nonfinite floating literal results are rejected. Hexadecimal/binary literals and NaN/infinity names are not implemented.

```khan
fn square(x i64) -> i64 {
    x x *
}

word square_stack [i64 -- i64] {
    dup *
}

fn choose(flag bool) -> i64 {
    flag if { 42 } else { 0 }
}

word countdown [i64 -- i64] {
    while { dup 0 > } { 1 - }
}

fn main() {
    12 square println
}
```

```output
144
```

Strict compilation fails with the first diagnostic. The separate [bounded reporting API](diagnostics.md) collects multiple lexical/syntax errors and conservative EOF fix-its; it exposes no partial executable certificate. Unknown types, words and unsupported constructs are errors, never dynamic `any` values. Source-limit, token-limit, nesting-limit and checker-budget errors are distinguished from ordinary type failures. Syntax success and recovery do not imply type correctness, termination or successful execution.

Constructs outside this grammar are listed one by one in [Excluded and profile-gated constructs](#excluded-and-profile-gated-constructs). The separate [resource extension](resources.md) supplies synchronous `Buffer<i64>` ownership/modes. `let` is the only binding form: arrows do not bind locals. [Constant evaluation](constant-evaluation.md) inspects the verified call graph and runs pure bounded functions without adding declaration syntax. [C exports](c-abi.md) wrap existing scalar interfaces. The separately versioned [unsafe C import extension](c-imports.md) adds contextual `extern c fn ...;` declarations and explicit `unsafe.call` without enabling foreign calls in reference, constant or browser execution. The [elementwise kernel profile](gpu.md) uses a separate explicit parser/target and does not silently reinterpret this grammar.

The separately selected [module profile](modules.md) and [private package profile](packages.md) add declared sources, explicit import routes and visibility. They preserve this single-source grammar and do not confer module authority on legacy v1 sources.

The separate [Text/Bytes profile](text-bytes.md) admits owned UTF-8 and byte
literals and operations through the same frontend/reference machinery. It does
not reserve new names or enable those types in this legacy scalar grammar.

## Production coverage

The `ebnf` fence above is the only list of productions; no other document or test copies it. `tests/grammar_coverage.rs` parses this fence programmatically and fails unless

- every referenced production is defined and no alternation is nested inside a group, option or repetition (nested choices are hoisted into named productions so each choice is countable);
- every production has at least one positive fixture and at least one negative fixture in `tests/fixtures/grammar/coverage-v1.json`;
- every top-level alternative of every production is exercised by at least one positive fixture, which must contain the alternative's top-level terminals;
- every negative fixture names the rejecting stage (`lex` or `parse`) and the exact diagnostic code, and the real lexer and parser reproduce both, with the diagnostic span inside the source.

Positive fixtures are executed through `lexer::lex` and `parser::parse_with_profile` under the legacy profile; acceptance means syntax only. Ill-typed programs parse and are rejected later by the checker. Numeric atoms are syntactically checked by the parser, so literal range and separator rules are negative parse fixtures. A fixture file entry that names a production absent from this document, or a document production without fixtures, fails the gate. Expected results are written from this document, never chosen by querying the compiler.

The P001-G03 coverage milestone (at least 5,000 distinct normalized cases, at least 40% rejections with an asserted diagnostic code) is measured separately by `tests/foundation_corpus.rs`; that corpus is seeded source coverage, not a substitute for the per-production gate above.

## Excluded and profile-gated constructs

The RFC rows named by C-GRAMMAR (exact surface grammar, data types and layout, text and bytes, error model, modules/visibility/packages, generics and constraints) are all still **open**. None is decided by this document. Each construct below is therefore either excluded from the scalar grammar, admitted only by a separately selected profile or API, or an explicitly separate extension that the legacy parser accepts under its own specification. The `Decision` column is `open` for every row; the gate rejects any other value. Each row is backed by compiler fixtures in the same fixture file: excluded rows by exact-code rejections under the legacy profile, profile-gated rows by a legacy rejection plus an acceptance under the named profile or API, extension rows by one accepted and one rejected case. Nothing here is a promise to implement the construct.

| Id | Construct | Status | RFC row | Decision | Specification |
|---|---|---|---|---|---|
| `B01` | `module` header, `use` routes, imports, visibility | `profile-gated` | Modules, visibility, packages | `open` | [modules](modules.md) |
| `B02` | `record` declarations and field operations | `profile-gated` | Data types and layout | `open` | [data types](data-types.md) |
| `B03` | `enum` tagged unions and `enum.match` | `profile-gated` | Data types and layout | `open` | [active variants](active-variants.md) |
| `B04` | `word ... generic[...]` and `generic.call` | `profile-gated` | Generics and constraints | `open` | [generics](generics.md) |
| `B05` | Text and byte literals | `profile-gated` | Text and bytes | `open` | [text and bytes](text-bytes.md) |
| `B06` | `effects [...]` clauses and `word ... infer` | `profile-gated` | Exact surface grammar | `open` | [inference](inference.md) |
| `B07` | `Buffer<i64>` and `in`/`inout`/`take` parameter modes | `extension` | none | `open` | [resources](resources.md) |
| `B08` | `extern c fn ...;` declarations and `unsafe.call` | `extension` | none | `open` | [C imports](c-imports.md) |
| `B09` | Exceptions, `try`/`catch`/`throw`, recoverable errors | `excluded` | Error model | `open` | none |
| `B10` | Early `return` | `excluded` | Exact surface grammar | `open` | none |
| `B11` | Arrays and slices | `excluded` | Data types and layout | `open` | none |
| `B12` | Mutable variables and place stores | `excluded` | Exact surface grammar | `open` | none |
| `B13` | `->` as a binding or store token inside blocks | `excluded` | Exact surface grammar | `open` | none |
| `B14` | Closures and quotations | `excluded` | Exact surface grammar | `open` | none |
| `B15` | Macros as scalar-source syntax | `excluded` | none | `open` | none |
| `B16` | GPU operations as scalar-source syntax | `excluded` | none | `open` | none |
| `B17` | Semicolon or colon statement terminators | `excluded` | Exact surface grammar | `open` | none |
| `B18` | Hexadecimal and binary literals, NaN and infinity names, `.5` | `excluded` | Exact surface grammar | `open` | none |
| `B19` | Block comments | `excluded` | Exact surface grammar | `open` | none |
| `B20` | Non-ASCII identifiers and escaped identifiers | `excluded` | Text and bytes | `open` | none |
| `B21` | Overloading and shadowing | `excluded` | Generics and constraints | `open` | none |

Row `B13` keeps return type, local binding and place store as distinct tokens until the surface-grammar RFC chooses spellings; `let` remains the only binding form. Rows whose status is `profile-gated` are not available to legacy sources: the legacy lexer, parser or checker rejects them with the code recorded in the fixture file. The `extension` rows (`B07`, `B08`) are accepted by the legacy parser under their own specifications and stay outside the productions above.
