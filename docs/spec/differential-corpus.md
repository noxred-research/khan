# Differential corpus (P002-T01)

A seeded generator produces well-typed Khan programs and runs each one through
every execution route that admits it. This is local test evidence for the
current scalar, buffer and Copy-record profiles; it does not qualify a target,
a toolchain or the language.

## What runs

| Route | Entry |
|---|---|
| reference evaluator | `eval::execute_with_writer` (baseline) |
| native LLVM AOT | `native::emit_llvm`, `llvm-as`, `clang -O2`, trusted Rust runtime |
| text-MLIR AOT | `kir::lower`, `mlir::emit_with_entry`, `mlir-opt`/`mlir-translate`, `clang -O2` |
| ORC checked JIT | `jit::ScalarJit::compile` / `run_with_writer` |
| Wasm | `khan build --target wasm32-web`, run by `web/wasm-runtime.mjs` under Node |

Families: `scalar` (legacy profile: five scalar types, words, multi-result
functions, `if`, counted loops, bounded recursion), `buffer` (legacy profile:
`Buffer<i64>` with `in`/`inout`/`take`, ownership transfer, explicit drop,
allocation across a call boundary) and `record` (`data-types-experiment-0`:
nested Copy records, record parameters/results/loop carries).

Each program has a mode: `guarded` (every trapping operator has a masked,
provably safe operand), `deliberate` (guarded cells plus one certain trap, then
dead code that must neither run nor leak) or `raw` (small unguarded operands;
the reference decides whether it traps).

## What must agree

The reference result is the baseline. A route that admits a program must match
it on stdout, on the trap code (`R001`..`R005`, `R012`) and on resource
cleanup (no live buffer bytes or handles afterwards: an `atexit` probe for
native executables, `live_buffer_*` for the JIT, `snapshot()` for Wasm). A route
that refuses records its code. The test names the allowed refusals per route and
feature; an unlisted refusal fails, so coverage cannot be lost silently.
Currently allowed: text-MLIR `B008` and ORC `J002` for programs with nominal
records.

Well-typedness is never assumed by the generator. Every program is checked by
the real parser/checker; a rejection is reported as a generator defect.

## Source-map assertions

The generator records the byte span of every operation token that can trap.
For each program the harness asserts:

1. the reference trap span is exactly one recorded token, whose text and
   possible codes match;
2. the checked JIT reports the same span;
3. every KIR instruction and trap terminator span is in bounds and starts and
   ends on lexer token boundaries, and a KIR instruction of the right kind
   (`Binary`, `Cast`, `Buffer*`) sits at exactly the trapping span;
4. for scalar and buffer programs the native debug LLVM
   (`scalar-dwarf-native-v1`) attributes every `khan_fail` call to a recorded
   trap token's line and column, and the reference trap is among them.

Text MLIR carries no `loc` information, and the Wasm host reports codes only;
both inherit the KIR span checks above and nothing stronger is claimed for them.

`tests/differential_diagnostics.rs` mutates generated sources (non-ASCII
character, overflowing literal, unknown word, deleted and duplicated atoms) and
asserts that each checker diagnostic is in bounds and stays inside the mutated
declaration, and that the first three mutation kinds report the exact mutated
token.

## Receipt, sweeps and reduction

`tests/fixtures/differential/corpus-receipt.json` pins, per case, the source
SHA-256, the mode, the reference and per-route outcome summaries
(output digest, trap code, leak flag or refusal code) and the number of
source-map checks. The test regenerates the corpus and compares exactly;
`KHAN_DIFFERENTIAL_BLESS=1` rewrites it. `KHAN_DIFFERENTIAL_SEEDS=A..B` sweeps
more seeds for every family. A divergence is reduced by a structural reducer
(drop statements and functions, replace expressions by literals or children)
that keeps only candidates the checker still accepts, and the minimised source
is printed.

The committed corpus is seeds 0..40 for each of the three families (120
programs; 61 guarded, 23 deliberate, 36 raw). Observed on this host with the
pinned LLVM/MLIR 22 tools: native LLVM and Wasm admit all 120, text MLIR and the
ORC JIT admit the 80 scalar and buffer programs and refuse the 40 record
programs (`B008`, `J002`); every admitting route matches the reference; the
reference traps 39 times (`R001` 10, `R002` 2, `R003` 5, `R004` 15, `R005` 7)
and 252 source-map assertions pass. Sweeps beyond the committed seeds
(20..220, then 220..700 with the final generator: 1440 programs, 960 admitted by
text MLIR and the JIT, 3136 source-map assertions) found one compiler
divergence, below, and one library race: text-MLIR work directories were named
from the clock alone, so two threads reading the same tick failed with `B101`
"File exists" (`mlir.rs` now adds a process-wide counter;
`concurrent_text_mlir_drivers_never_share_a_work_directory` covers it).
Negative controls: displacing the recorded trap spans or the JIT span makes the
source-map checks fail, and the former pinned divergence (below) was a real
positive control for the comparator before it was fixed.

## Known divergences

`tests/fixtures/differential/known-divergences.json` pins open compiler
divergences exactly; `tests/differential_known.rs` fails when any route
changes, so a fix must delete the entry and the generator workaround.

The list is currently empty. `KIR-LOOP-BINDING-ALIAS` (a loop accumulator that
is the same SSA value as a Copy `let` binding was rebound to the loop's exit
value: `7 let l l 0 while { dup 3 < } { swap drop 100 swap 1 + } drop l + println`
printed `200` on every compiled route instead of `107`) was fixed in `kir.rs`:
`prepare_loop`, `prepare_loop_body` and `finish_loop` remap a local to a loop
parameter only when its type is an owner (affine); Copy bindings are immutable
and dominate the loop, so they keep their pre-loop value. The repros are
regression-tested in `loop_accumulator_aliasing_a_copy_binding_leaves_the_binding_unchanged`
and the generator no longer routes accumulators through a fresh value.
