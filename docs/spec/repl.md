# Experimental REPL execution

`reference-repl-0` implements the basic source-generation REPL slice of P001-T02.
It retains declarations and an immutable checked witness for the current source
generation. Reference remains the default execution backend. Explicit
`experimental-llvm-orc` selects the [checked native JIT](checked-jit.md), with
recoverable scalar calls and fresh invocation resources. Neither backend creates
a persistent guest operand stack, asynchronous job or language-level closure.
Reference reset drops compiler data; native reset detaches the current generation
while retained library handles can still own its code. Neither implies physical
memory zeroization.

Native sessions can explicitly select the [private object cache](jit-cache.md)
with `--jit-cache <absolute-private-directory>` alongside experimental native
execution. Reference execution and LSP refuse this option. Actual cache
rejections report J004 through bounded output; successfully rebuilt native code
can continue. Library constructors expose the same explicit cache capability.

## Explicit session profile

`Repl::new(limits)` and `serve(reader, writer, limits)` retain Legacy defaults.
`Repl::with_profile(limits, profile)` and
`serve_with_profile(reader, writer, limits, profile)` select one immutable
LanguageProfile for the session: Legacy, RowEffectsExperiment0 or
AnnotatedGenericsExperiment0. `profile()` exposes the selection. Replacement,
reset and source commands cannot change it.

Execution selection is independently fixed for the session.
`Repl::with_backend(limits, profile, ExecutionBackend::ExperimentalLlvmOrc)` and
`serve_with_backend(reader, writer, limits, profile, backend)` load the explicitly
pinned native backend before session input. Existing constructors and
`serve_with_profile` select `ExecutionBackend::Reference`. `backend()` exposes
the choice; load failure is explicit and never falls back to reference execution.

The CLI accepts `--language-profile legacy|row-effects-experiment-0|annotated-generics-experiment-0`.
It can appear before or after `--steps`; unknown/duplicate profile or steps
options fail before reading session input. For example, from the repository
root:

```sh
khan/target/debug/khan repl --steps 1000 --language-profile annotated-generics-experiment-0 <<'KHAN'
word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup }
fn answer() -> i64 effects [] {21 generic.call duplicate [i64] +}
:commit
:run answer
:quit
KHAN
```

This commits generation 1 and returns `=> 42i64`. It executes the actual fresh
reference evaluator because no execution override was supplied. The row/effect
profile likewise accepts its explicit inference/effects syntax; default Legacy
input retains its old syntax.

CLI `--execution reference|experimental-llvm-orc` can be combined with profile and
steps in any order; unknown/duplicate selections fail before input. This actual
native recipe returns from division by zero and accepts a later call:

```sh
khan/target/debug/khan repl --execution experimental-llvm-orc <<'KHAN'
fn divide(a i64,b i64)->i64{a b /}
:commit
:run divide 7 0
:run divide 84 2
:quit
KHAN
```

The session reports R001, then `=> 42i64`. The same backend accepts the selected
row/effect and annotated-generics profiles; it does not change source syntax or
profile authority.

## Transactional definitions

Input consists of complete `fn`, `word` or `extern c fn` declarations admitted
by the selected profile, including explicit scalar generic words when selected.
There is no new expression grammar, package loader or implicit import authority.
The production lexer/parser determines declaration boundaries. A submitted chunk
may contain multiple declarations and forward references. Duplicate names
within one chunk fail. Across successful commits, a declaration with an existing
name replaces that declaration at its previous position; other declarations
remain, and new names append in source order.

Original generic declarations are retained and replaced as source declarations,
including unused templates. They are not replaced by an earlier generated
instance. The entire proposed generation passes the production selected-profile
compiler, including universal template checks and concrete type/effect/ownership
gates, before it replaces the previous generation. A changed signature must still
type-check every retained caller. Parse/type/ownership failures leave the last
good generation intact.
Native candidates additionally pass whole-source/certificate metadata admission,
checked LLVM emission and actual materialization of every admitted source entry
before commit. Cold compilation uses one private batch; subsequent candidates
reuse exact unchanged bodies and rebuild changed functions plus dependent
callers. Recursive groups rebuild together. Healthy older batches remain owned
by reused entries and new callers. Compiler, backend, quota or materialization
failures retain both previous source and native code. Source-only templates
without concrete functions need no batch; concrete resource helpers materialize
even when they have no scalar entry. See [checked JIT](checked-jit.md) for batch
history, compaction, compatibility and whole-generation rollback.
Successful generations have monotonically increasing IDs; reset never permits
an old ID or spent quota to be reused. The CLI exposes source, scalar results
and diagnostics. Library callers may retain an opaque NativeFunction through
`native_handle(name)`; that handle keeps its original immutable code, dependency
owners and source-name/span mapping across replacement/reset. Reset also clears
the loader's current incremental cache. Detached calls use separate RunLimits outside session
accounting, while still occupying the loader's retained-engine quota.

Source slices preserve declaration text, body comments and adjacent comments.
Recomposition adds newline separators, so `:show` is the current compilation
source rather than a verbatim transcript of all prior input. Diagnostic spans
map back to the submitted source name and original line/column, including errors
in a retained declaration affected by a replacement elsewhere.

## Interactive protocol

`serve(Read, Write, limits)` provides these commands; leading whitespace before
a command is allowed. Ordinary lines accumulate a pending declaration chunk:

- `:commit` checks and atomically merges the pending chunk. Success clears it;
  failure also discards that proposed chunk so a corrected chunk can be entered.
- `:run function [scalar ...]` executes the current committed generation. Pending
  source is not implicitly committed. Arguments use the production literal
  grammar: typed i32/i64/f32/f64 literals or booleans; ordinary integer literals
  retain their existing type. No argument is evaluated as a function or effect.
- `:show` writes the committed source, subject to the same output budget.
- `:reset` discards committed and pending source without resetting session quotas.
- `:quit` ends the session. EOF also ends it; a pending uncommitted chunk produces
  a diagnostic and is discarded, never silently committed.

Unknown commands and invalid declarations produce diagnostics and allow recovery
while budgets permit. Empty commits fail. Commands other than `:run` take no
arguments. The supplied streams are the only interactive I/O interface; no
shell, network, filesystem or clock command is exposed.

## Execution and limits

`tests/recovery_mutation.rs` is the REPL-versus-direct-interpreter differential: on the 125 accepted programs of the frozen
corpus subset, and on the 12,000 token-level mutants derived from it, a single committed chunk accepts or rejects exactly as
`compile_with_profile` does with the same code, span and line/column; an accepted `main` returns the same scalar values, ordered output
bytes and step count through `Repl::run`, and the same trap code and span; and the `serve` stream prints the direct results.

Every invocation uses the selected real reference evaluator or checked ORC code
with a fresh heap and invocation counters. The selected function's parameters
and results must all be scalars, checked before execution; internal owned buffers
and ordinary ownership checking remain available. Buffer results, borrowed inputs and opaque
resource tokens cannot cross a REPL request. Reference execution retains its
foreign transitive preflight; native compilation rejects every foreign
declaration/call, including unused declarations, before committing code.

`:run` must name an original concrete source declaration. A raw template or a
generated specialization symbol cannot become an invocation entry. Explicit
concrete wrappers can call instances through the normal compiler route.
Compilation and invocations retain the selected profile's effects and ownership
rules, including static omitted-resource validation.

Reference output streams through `execute_with_writer`; native output uses the
checked JIT's parent-writer chunk/acknowledgement relay. Output printed before a
trap remains printed. A writer failure stops execution and the interactive
session; it does not roll back prior bytes or replace the checked generation.
Scalar return values are displayed separately as typed `=>` results.

Limits bound line bytes, pending chunks, current generation bytes, total input
and output, physical input lines, request/commit counts, invocation attempts,
frontend work, runtime frames/stack/heap and steps. Failed edits, invalid commands
and resets consume quotas. Execution reserves its available step allowance before
starting: successful calls charge their actual reported steps, while a trapped
call conservatively retains the reservation because the evaluator does not
return its consumed-step counter on failure. This is a quota accounting rule,
not a fabricated execution measurement.

Native ticks count KIR instructions/terminators, not reference AST steps.
Successful native calls charge their reported ticks; failed native calls retain
their reserved allowance under the same session policy, even when the boxed
NativeRunError has an invocation counter. Native call depth is additionally
capped at 16 and at the requested control-frame limit. Its max_stack_values gate
counts the module's largest static SSA frame, not reference operand-stack height.
The [checked JIT limits](checked-jit.md) also bound metadata, codegen expansion,
output, heap/tokens and release trace; these distinct metric domains do not imply
exact fuel or stack parity between backends.

Complete proposed source generations also consume a separate cumulative
`max_session_generation_bytes` allowance: default 16 MiB, hard ceiling 256 MiB.
The prospective source size, including separators and retained declarations,
is charged before cloning candidate declaration/source text. A subsequent failed
compiler check does not return that reservation, and reset does not replenish
it. `SessionStats.charged_generation_bytes` exposes the charge; it differs from
current-generation bytes and submitted-input bytes. This is a logical candidate
source budget, not physical heap/RSS or native-code memory accounting.

Input framing retains at most one bounded line and pending chunk; invalid UTF-8
is diagnosed instead of lossily interpreted. All output, including status,
diagnostics, `:show` and scalar results, shares the session output quota. These
are logical work/storage limits, not wall-clock guarantees for a blocking host
reader/writer or a process-wide sandbox. The selected native lane uses a scoped
8 MiB worker stack and keeps arbitrary non-Send writers on the parent thread.
Writer errors stop the guest before later effects; physical partial writes are
retained, while runtime output history records complete acknowledged chunks.
No backend selection grants Wasm/GPU execution or broader P001/P002/P007/target
qualification.

`tests/repl.rs` and `tests/repl_profiles.rs` exercise the production stream and
library front doors, profile-preserving reset, original template replacement,
failed-candidate rollback, cumulative reservations, diagnostic origins and real
scalar/reference execution. `tests/repl_jit.rs` and `checked_jit_cli.rs` exercise
actual native calls, all profiles, complete-generation commit/rollback,
retained code, recovery, budgets, buffers and writer failures.

The narrow finite LeafJit contract remains separate. Checked scalar/resource
execution and native REPL integration are implemented as this explicit direct
LLVM experiment. The broader design is
the ORC JIT design note (internal design record); actual MLIR pipeline execution,
general aggregates, persistent resources, async closures, complete incremental
qualification, package/persistent cache qualification and other architectures remain required work. These
checks do not complete or qualify P002-T05/K012 or the full goal.
