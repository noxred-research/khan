---
normative: true
language_profile: row-effects-experiment-0
date: 2026-10-10
---

# Experimental stack-row inference

The separate [data profile](data-types.md) carries exact nominal ground types
through inferred rows using the same context-owned solver. Flexible and rigid
constraints retain distinct identities; primitive candidate masks serve overload
restrictions rather than enumerating records. General constructor applications
remain required. The original row-effects profile below keeps its six-type
source contract.

The explicitly selected `row-effects-experiment-0` profile implements bounded
stack-row inference and the separate [six execution effects](effects.md). The
existing `compile`, `compile_with_limits`, parser and checker entry points retain
the legacy [scalar grammar](grammar.md). New clauses fail through those legacy
entry points, including directly supplied ASTs.

Select the profile with `compile_with_profile(source, limits, profile)`, or with
`--language-profile row-effects-experiment-0` on a standalone source command.
Unknown or duplicate profile options fail. The flag does not select a GPU kernel
profile, grant host/device authority, or bind a package dependency graph.

```text
word plus_one infer { 1 + }
fn main() effects [host-io trap] { 41 plus_one println }
```

For that source, `plus_one` has the inferred suffix `[i64 -- i64]` and preserves
any untouched caller prefix: conceptually `forall row. row i64 -> row i64`.
`CheckedProgram.signatures()` exposes its concrete suffix; the AST retains
`SignatureOrigin::Inferred`. The actual reference and LLVM paths test different
caller prefixes, loops and buffer cleanup. Actual Wasm executes a declared
wrapper and checks the physical export list.

## Syntax and inference boundary

Only a `word` may replace its complete written bracket signature with `infer`.
Named `fn` parameters and results remain concrete; an omitted `->` still means
zero results. Main, public module interfaces and every recursive call SCC member
require explicit signatures. Main and public module interfaces also require an
explicit `effects [...]` upper bound; an empty clause differs from omission.
Private functions/words can infer effects without a clause.

There are no implicit user generics. The separate explicitly selected
[annotated-generics-experiment-0 profile](generics.md) adds rigid scalar word
templates with written type arguments. Intrinsic element variables are monomorphic
across a word's calls. `word copy infer {dup}` can resolve from an i32 caller;
using the same definition with both i32 and bool is a type conflict. An unused
unresolved definition fails `I901`, names the word and asks for an explicit
stack signature. No numeric type is guessed and no unresolved type reaches KIR.

The same solver-backed block and primitive engine checks explicit and inferred
bodies. Open inferred input rows acquire a required suffix; explicitly closed
functions cannot borrow operands from an unknown caller prefix to hide underflow.
Calls preserve independently instantiated prefix rows while sharing the inferred
word's element variables. Branches unify result rows; loop conditions must
preserve the input row plus bool and loop bodies must preserve the invariant row.
Occurs checks reject an infinite stack equation rather than growing a row until
allocation fails. Call SCC traversal and occurs checks are iterative and bounded.

Explicit [terminal trap paths](bottom.md) do not fabricate results. Omitted
scalar source stays type checked; concrete Buffer source additionally passes
mandatory ownership validation from actual verified pre-cleanup prefix states.
Missing dead operands remain scalar-only. The source-only validator emits no
executable operations/effects and grants no generic resource-template support;
see the bottom specification for source/IR binding, alternatives and loop rules.

Copy is a language capability: the five scalar types are Copy, owned buffers are
not. `dup`/`over` impose that constraint even before an unknown type resolves.
Affine moves, loans, initialization and cleanup are still independently derived
from actual [KIR resource operations](kir.md); equal type rows cannot certify
ownership. The source-effect visitor reuses a concrete suffix adapter over the
same primitive rules, rather than creating another type checker.

## Deterministic budgets

The existing `Limits` governs lexing, source size, source instructions, function
and binding counts. Additional solver ceilings are separate from runtime fuel:

| Work/storage | Effective limit |
| --- | --- |
| Constraint work | `min(max_steps, 10_000_000)` |
| Persistent row nodes | `clamp(max_steps, 1, 2_000_000)`; default 1,000,000 |
| Element-type nodes | `min(max_tokens, 262_144)`, with six canonical type nodes |
| Stack suffix length | `min(max_stack_items, 65_536)` |
| Source checker nesting | `min(max_depth, 256)` |
| Recursive SCC size | 128 |
| Frontend effect work | `min(max_steps, 10_000_000)` |
| Frontend effect nesting | `min(max_depth, 128)` |

Row storage is not incorrectly capped by lexical-token count: shuffles may create
several row nodes per token. A legacy 70,010-token, stack-size-three shuffle
program passes default and raised-work limits with identical judgments. Shallow
profile programs likewise keep their signatures/effects when the caller raises
depth limits. Effect work charges binding-name bytes before branch/loop copies.
These are deterministic logical budgets, not a wall-clock or process sandbox.

`I900` identifies inference exhaustion; the legacy front door retains `E0200`
for its checker resource failures. `I901` requests a concrete annotation; other
inference diagnostics distinguish shape constraints and unsupported profile
boundaries. Ordinary concrete primitive errors retain their existing diagnostics.
Effect analysis uses `EF900` for its independent work exhaustion. Raising a
budget can permit an exhausted program, but cannot change a completed judgment.

Every inference or checker budget exit (`I900`, `E0200`) raised while a word is
checked keeps its code and its first message clause and appends the word and the way
to finish: an inferred word is told to declare an explicit `[inputs -- outputs]` stack
signature or raise the limit; a word that already has a signature is told to split it
or raise the limit. A zero span is replaced by the word's span. `EF900` names the word
whose source span holds the failing node and the effect limits to raise, or says it was
raised outside any single word. Exhaustion while building the type catalogue (before any word
is checked) names `Limits::max_steps`/`max_tokens`, since no word exists yet; the ownership
phase's own budget (`O300`) belongs to the ownership specification and does not name a word.
`tests/inference_budget_matrix.rs` sweeps `max_steps`, `max_tokens`, `max_depth`,
`max_stack_items`, `max_functions`, `max_locals` and `max_source_bytes` over five finishing
fixtures (concrete word, prefix-polymorphic combinator, branch/loop constraints, owner-carrying
loop, annotated recursive group with an inferred helper). Each sweep requires: once a budget
finishes, every larger budget (and ten times it) yields identical signatures, program and
effects; every smaller budget fails only with a resource code (never a semantic code); and
every `I900`/`E0200`/`EF900` exit carries the word or limit text above. These are local
fixtures, not a proof for all programs.

## Export, transformation and package contracts

Verified KIR carries the language profile and a complete source-interface table:
signature origin, optional declared effects and export policy. The verifier
charges that metadata, derives actual effects and rechecks declared upper bounds.
Consuming and rechecking raw IR preserves these fields unless a producer
explicitly edits them. This records trusted compiler policy; it does not prove
source authorship or authenticate an arbitrary producer.

C exports through either checked source or verified KIR require both a declared
stack interface and declared effects; otherwise `F006` rejects the selection.
Standalone Wasm uses exactly that eligible set for its semantic ABI record and
linker export allowlist. Inferred words and unannotated helpers remain internal.
Module compilation additionally narrows ABI exports to the root public surface
and main; private/imported symbols cannot acquire exports through name mangling.
Native normalization clones and rechecks the same provenance. Optimization must
retain the profile/upper bounds and reverify the transformed instructions.

The in-memory module API selects the profile through `ModuleLimits`. V1/v2
package manifests retain Legacy semantics and reject an experimental override
with `P104`. [Package schema v3](packages.md) explicitly selects a semantic
profile and binds uniform transitive profiles, lock bytes and cache identity.
Its immutable snapshot captures the root manifest selection; compilation must
receive matching ModuleLimits. An optional package CLI profile flag only asserts
equality with that selection. This implements local package use, with
distribution and platform qualification still separate.

Constant evaluation respects declared interface effects, even when a body happens
to be pure. Host-I/O, device-launch and unsafe-contract effects reject evaluation;
allocation, possible trap and possible nontermination remain subject to the
existing exhaustive IR policy, fresh resources and runtime fuel.

## Verification and remaining work

`tests/inference.rs`, `tests/effects.rs`, `tests/profile_exports.rs` and actual CLI
tests exercise production source/IR checking and real reference/native/Wasm
execution. The tests include recursive interfaces, unresolved/conflicting
monomorphic types, prefix preservation, growing branch/loop rows, affine misuse,
effect understatement, conservative declarations, metadata loss and quotas.
Local observations do not qualify the full language, an ABI or a device profile.

Explicit trap, concrete omitted-source validation and current
reference/native/Wasm cleanup are implemented. Complete bottom/ownership
contracts and broader backend qualification remain required. The separate [annotated generic
profile](generics.md) implements explicit binder identity, closed scalar
constraints, bounded instantiation and explicit [module](modules.md)/package
routing. Generic resource/aggregate contracts remain required. Quotations, higher-order
calls, polymorphic recursion, aggregate/loan generics, native JIT generations and
editor profile integration remain required separate work. No full plan
or acceptance criterion is closed by this experimental implementation.
