---
normative: true
language_profile: scalar-experiment-0
date: 2026-10-10
---

# Implemented scalar semantics

This is the contract for the current private scalar experiment, not the proposed full safe systems language. This document covers Copy scalars. The [resource extension](resources.md) adds synchronous buffers and ownership verification to the same compiler; full regions/concurrency and general aggregate ownership remain open.

Programs execute postfix instructions from left to right. In a stack diagram the rightmost element is the top. A call consumes its declared input suffix and preserves the caller's earlier stack prefix. Named `fn` parameters bind the consumed arguments in declaration order and start execution with an empty local operand stack. `word` starts with its inputs on the operand stack. Returning from either form must leave exactly its declared result types. Explicit signatures allow forward and mutually recursive calls; recursion has a runtime budget in the reference runner. Trusted experimental native AOT binaries do not inherit that instruction/call budget.

Reading a binding pushes a copy of its scalar value. `let name` pops one value into an immutable local. The binding becomes visible to subsequent instructions in that block and nested blocks. Bindings introduced in a branch, loop condition or loop body do not escape it. Each loop iteration gets fresh nested bindings. Shadowing/rebinding is rejected.

`if` pops a `bool`. Both branches must leave the same stack type sequence; an omitted `else` is an empty block. `while {condition} {body}` evaluates the condition before each iteration. For an incoming stack S, its condition must transform S into S followed by `bool`, and its body must transform S into S. A false condition exits with S. Stack types are invariant; carried scalar values may change.

## Builtins

| Words | Stack effect and constraints |
|---|---|
| `dup`, `drop` | `a -> a a`; `a ->` |
| `swap`, `over`, `rot` | `a b -> b a`; `a b -> a b a`; `a b c -> b c a` |
| `+ - * /` | Two equal numeric types produce that type; the lower operand is the left operand |
| `% << >> & \| ^` | Two equal integer types produce that type |
| `== !=` | Two equal scalar types produce `bool` |
| `< <= > >=` | Two equal numeric types produce `bool` |
| `and or`, `not` | Two bools to one bool; one bool to one bool |
| `neg` | One numeric value to its negation of the same type |
| `i32.cast i64.cast f32.cast f64.cast` | One numeric value to the named numeric type; no implicit conversions |
| `print`, `println` | Consume one scalar; the latter appends a newline |

Signed integer addition, subtraction, multiplication and negation wrap modulo the bit width. Division truncates toward zero; remainder follows the dividend's sign. Integer zero divisors trap (`R001`). Both division and remainder of MIN by -1 trap (`R002`). A negative shift count or count at least the operand width traps (`R003`); right shift sign-extends and left shift discards high bits. Bitwise words operate on the fixed-width representation.

Narrowing integer casts check the destination range. Floating-to-integer casts truncate toward zero and then check that finite result against the target range. NaN/infinity or an out-of-range result traps (`R004`). Integer-to-float conversions may round. Finite `f64` values larger in magnitude than the largest finite `f32` trap when narrowed; floating NaN/infinity generated during execution may remain floating values. The experiment uses the executing host's Rust `f32`/`f64` operations, including floating division by zero and NaN comparisons. It does not establish a portable bitwise strict floating-point profile, canonical NaN payloads or GPU numerical equivalence.

Printing uses decimal signed integers and `true`/`false`. The floating contract matches the local Rust reference's default `Display`: shortest round-trip decimal digits for the actual binary32/binary64 value, expanded into fixed decimal notation without an exponent. Signed zero prints `-0` or `0`; computed nonfinite values print `NaN`, `inf` or `-inf`. The shortest decimal candidate may differ from the exact real value. Equal-distance shortest candidates use the larger magnitude in this experimental reference: exact `1000000000000000.25f64` prints `1000000000000000.3`, and its negative prints `-1000000000000000.3`. This shortest-format rule must not be confused with IEEE arithmetic rounding or explicitly requested fixed precision in Rust.

The Wasm host formats binary32 separately from JavaScript binary64, expands exponent notation, preserves signed zero and checks binary64 decimal midpoints using bounded exact integer arithmetic. A seeded actual-Rust formatting oracle and real compiler/reference/native/Wasm cases test correspondence; a finite sample is not proof of every IEEE bit pattern or a portable numerical qualification.

I/O already performed is not rolled back on a later trap. Writer failure is an execution error. Buffer payload allocations have explicit recoverable limits in the resource profile, but general host allocator failure is not a recoverable Khan language guarantee.

## Static diagnostics and limits

| Code | Meaning |
|---|---|
| E0001 / E0003 | Source-byte / token budget exceeded |
| E0002 | Unsupported token character |
| E0100 | Unexpected token or end of source |
| E0101 / E0104 | Function-count / parser nesting budget exceeded |
| E0102 / E0103 / E0105 | Invalid identifier position / unsupported type / invalid numeric literal |
| E0200 | Checker step, stack, local or nesting budget exceeded |
| E0201 / E0202 | Duplicate/reserved function / binding |
| E0203 / E0204 / E0205 | Unknown word / stack underflow / operand type mismatch |
| E0206 / E0207 / E0208 | Function result / branch join / loop invariant mismatch |
| E0209 | Constructed AST interface inconsistent with its declaration kind/parameters, or invalid constructed identifier |

Default compilation budgets are 1,048,576 source bytes, 100,000 tokens, 128 nested blocks, 1,000,000 checked instructions, 4,096 functions, 4,096 live bindings, and 65,536 stack types. Parser/checker recursion also has a hard ceiling of 256 block levels even if the configured depth is larger. Budget exhaustion is not a semantic claim that an expression is ill-typed. When both compilations finish, raising a budget cannot alter their type result.

The reference runtime separately bounds instruction steps, call depth, combined structured-block/function frames, output bytes and stack values. Its default limits are 1,000,000 steps, 128 calls, 1,048,576 output bytes and 4,096 stack values. Combined control frames have a configurable budget and a hard host-stack safety ceiling of128; increasing call-depth limits cannot disable it. These bounds are development controls, not an operating-system sandbox or a GPU preemption guarantee.

The unvalidated Rust AST is inspectable and mutable for compiler development. `CheckedProgram` exposes immutable `program()` and `signatures()` views; external callers cannot construct or mutate its certificate. `into_program()` consumes that certificate and returns an editable AST, which must pass `check` again before execution. Compiler-internal modules remain trusted. Operation diagnostics retain the top eight before/after stack types plus total length, with the innermost failing operation named. Full memory/concurrency proofs, complete effects, error recovery and advanced resource ownership remain outside this profile.

## Implemented native atomic and bounded-model components

These Rust library components do not extend the scalar source profile or admit
the proposed CPU source profile below. `cpu_atomic_contract` defines the shared
order/scope/error vocabulary. Native `cpu_atomic::Atomic<T>` and
`ThreadAtomic<T>` support exactly i32, i64 and bool with real standard atomic
storage, explicit order validation and guarded numeric operations. Process
cells are Send + Sync; thread cells are neither, including through shared
wrappers. Arithmetic errors preserve the actual scalar and perform no write;
synthesized operations recompute from the latest CAS observation.

`cpu_memory_model` checks and explores CPU-MM1's bounded atomic core for trusted
typed straight-line programs: fixed initialized cells, explicit data/control
dependencies, conditional operations and visible fetch attempts. It derives
values, synchronization, coherence and SC constraints rather than accepting
caller-supplied proof booleans or HB edges. Complete results cover only the
declared finite space: at most four threads, four cells, six operations per
thread and two failed internal fetch attempts. Exhausted limits are explicitly
incomplete, never evidence that an absent outcome is forbidden.

The model does not verify a source translation, runtime publication protocol,
allocation reuse, arbitrary control flow, cancellation or hardware behavior.
Concrete witnesses and exact allowed-outcome tests are local component
evidence, not an unbounded proof or qualification of the source proposal.

### Source atomic forms, CPU-MM1 and the runtime: litmus differential (P003-T04)

`cpu_memory_model::source_operation` maps one *parsed* `atomic.*` form (operation,
scalar, scope, success order and CAS failure order, plus caller-supplied operands) to
a model `Operation`. It checks the CPU-A2 order table first, from the same
`cpu_atomic_contract` the parser and the runtime use, so an illegal pair is a typed
`SourceMapError::InvalidOrder` before anything else is inspected; unsupported
scalar/operation pairs, missing or extra orders, operand counts and operand kinds
are separate typed errors. It parses, checks and executes no source and certifies no
program.

`tests/cpu_atomic_differential.rs` runs this chain for every form the
`cpu-concurrency-experiment-0` parser admits. Each form is parsed by the real parser,
mapped, explored exhaustively by CPU-MM1, and run on the real `cpu_atomic` runtime
by contending threads (spin-released rounds with seeded jitter; counts below are the
defaults, `KHAN_ATOMIC_STRESS_ITERS` overrides them for the contended families).
Observed outcomes must be a subset of the allowed set; allowed outcomes never
observed are printed, never failed (CPU-A4: a missing weak outcome is not
nonconformance).

| Check | Oracle | Measured on this master (x86_64 Linux, 24 logical CPUs) |
| --- | --- | --- |
| Order matrix (CPU-A-ORDER): 41 form/scalar rows x 5 orders (x 5 failure orders for CAS) x both scopes | An independent copy of the CPU-A2 tables written in the test | 650 combinations, 216 illegal; each illegal pair is rejected by the parser (`CPU001` "invalid static atomic order"), by `source_operation`, by the model on a hand-built operation (`InvalidProgram`), and by the runtime with `InvalidLoadOrder`/`InvalidStoreOrder`/`InvalidCompareExchangeOrder` with the cell value unchanged; every legal pair is accepted by all four |
| Single-thread numeric forms (CPU-A-NUM subset): 16 words x i32/i64/bool x edge initial values and operands x three order/scope combinations | An independent serial implementation of CPU-A3 (wrapping arithmetic, div/rem by zero and MIN/-1 traps, shift range) | 3,060 cases, 312 traps; model outcome set equals the oracle exactly (a weak CAS adds only spurious failures that observe the expected value); runtime result in the set; thread-scope cells use `ThreadAtomic` |
| Contended RMW forms: every fetch word, exchange and strong CAS on i32/i64/bool, two threads, one cell, orders relaxed/acq_rel/seq_cst, including trap-against-correction races | Set of serial orders of the two operations | 78 litmus: 55 explored, model set equals the serial set exactly; 3,120,000 runtime executions, all inside the set |
| Classic families (CPU-A-LITMUS subset): MP over 3x3 store/load orders, SB over five order pairs, LB relaxed vs acquire/release, CoRR (3 threads), CoWW/CoWR, IRIW release/acquire vs seq_cst, release sequence through a relaxed or acq_rel RMW, failed CAS with relaxed vs acquire failure order, a trap that keeps earlier effects and skips later ones | Allowed-set assertions written from the C++-style rules in CPU-A2/A4 before running the model | Every assertion held (for example the `(flag=1, data=0)` MP outcome is allowed exactly when the store is not release/seq_cst or the load is not acquire/seq_cst; SB `(0,0)` is excluded only for seq_cst/seq_cst); 100,000 to 200,000 runtime executions each, all inside the set; on this x86 host the SB `(0,0)` and relaxed MP outcomes occur and the stronger-order forbidden ones never do |
| Detection controls | A forbidden outcome fed to the comparison; a deliberately non-atomic `fetch_add` (load, yield, store) | The comparison reports the forbidden outcome; the mutant loses updates and is reported; the genuine runtime is clean |

**Bound found.** A synthesized seq_cst fetch race exceeds the model's declared bound:
with one failed attempt the two-thread `fetch_add` preflight is 26,244,000 candidates and
about 4.9e11 work units (relaxed or acq_rel: 36,450 candidates), so exploration with the
default limits returns `Incomplete` and no outcome claim
(`model_exploration_of_a_synthesized_seq_cst_fetch_race_reports_incomplete_not_success`).
The 23 such litmus are therefore checked against the serial oracle alone, which holds for every order because
seq_cst only adds constraints. Exploration of the other litmus uses one failed attempt per concurrent
writer (at most the declared two), enough because a synthesized fetch can only be
interfered with by another write.

**Boundary.** Source CPU execution is closed (`khan run` reports `R010`), so the
"source" side of the differential is the parser and the mapping, not a running source
program. A source route needs the reserved checker/KIR files: each verified-KIR
`Cpu` atomic instruction must be lowered to a `cpu_atomic::Atomic<T>`/`ThreadAtomic<T>`
call with its static order and failure order, and a conformance hook must assert that
`source_operation` of the same instruction's fields is `Ok` (a mismatch is an internal
error, never a silently weaker order). Until that lowering exists, no executed Khan program is covered by this
evidence, and none of it qualifies hardware, a compiler route, or an unbounded claim.
Executed host numeric/ownership consumers do not supply source-authenticated
native lease storage or compiled CPU task/channel support.

The existing sealed `TypeContext` additionally represents distinct
`ProcessAtomic { scalar }` and `ThreadAtomic { scalar }` descriptors, each
restricted to i32/i64/bool. `TypeContext::cpu_atomic` resolves constructor/scope
identity in that context. Both are affine owning leaves; process cells derive
Transfer/Share, thread cells do not. Record, all-variant and recursive capability
derivation cannot launder thread cells through atomic sharing.

Numeric-cell keys occupy a separate canonical domain; unrelated legacy/shared
keys remain unchanged. These are metadata and ownership-shape descriptors, not
source constructors or executable storage authority. Existing source, KIR,
generic catalogue, package, native/JIT and Wasm routes reject unsupported cells,
including unused whole-table entries. Source CPU execution remains closed; the
front-end-only admission under the private profile is stated in the next section.

## Proposed CPU concurrency and atomic numeric extension

**Status: proposed contract with an unqualified, front-end-only admission.** Everything
below this heading belongs only to the private `cpu-concurrency-experiment-0` profile.
The implemented `scalar-experiment-0` rules above, including every arithmetic
trap and runtime limit, remain unchanged. The separate
`shared-ownership-experiment-0` identity remains unchanged.

Observed admission (probed with the CLI on commit `7fc8d9e`, P008-T01 audit):
selecting `--language-profile cpu-concurrency-experiment-0` makes the parser,
inference/effect/ownership checker and verified-KIR lowering accept the task,
channel, atomic-cell and shared-owner words specified below. `khan check` succeeds
and `khan inspect --kir` prints verified KIR for `task.scope`/`channel.new`,
`atomic.new [i32] scope.process` and `atomic.shared.new [i64]` programs. The same
programs fail without the profile (`I903`, effects require the explicit profile).
Everything that would execute or emit code stays closed: `khan run` reports `R010`,
`khan const` `CE002`, `khan build` (default AOT, `--experimental-llvm`, `--emit llvm`,
`--target wasm32-web`) `B008`, and the REPL `Q100`. Routes not named here were not
probed. This admission is not a qualification: it does not change a registry entry,
accept ADR-K006, complete P003-T04, qualify a target, or make any rule below
executable.

The proposal extends the structured source task/channel contract in
[task-runtime.md](task-runtime.md), not merely its existing Rust host API.
It reuses the exact owned payload closure and explicit strong/weak operations
in [shared-ownership.md](shared-ownership.md), with the atomic leaf extension
specified below. Neither document's existing implementation evidence establishes
source concurrency. Public raw AST/KIR/proof routes, constant evaluation, public
C/JS boundaries, all Wasm routes, and GPU/device/system-scope source concurrency
remain closed pending their own contracts and admission. A host Rust atomic,
capability bit, accepted descriptor, or passing sequential test cannot open them.

### CPU-A1. Types, source operations and explicit interior mutation

The exact process-scope nominal constructors are `Atomic[i32]`, `Atomic[i64]`
and `Atomic[bool]`. The distinct thread-scope constructors are
`ThreadAtomic[i32]`, `ThreadAtomic[i64]` and `ThreadAtomic[bool]`.
These use the existing legal source integer widths and boolean type, not
unsigned, pointer-width, 128-bit, floating, pointer or aggregate atomics.
Every cell is an affine, initialized owner, non-Copy and neither Numeric nor
Integer. `Atomic[T]` derives Transfer and Share; `ThreadAtomic[T]` derives
neither, including inside aggregates and otherwise atomic-counted wrappers.
Scalars read from either family retain their ordinary Copy types.
The new primitives are not aliases for `AtomicShared[T]` or its reference count.
Ordinary scalar operators, casts, comparisons and printing never implicitly
load an atomic cell. `dup`, bit copying, serialization as cell bytes and implicit
retaining of the cell owner reject.

Operations require an explicit ground `[T]`; no overload erases its type.
The following grammar uses mandatory static trailing order/scope operands:

```text
0i32 atomic.new [i32] scope.process
a atomic.load [i32] order.acquire scope.process
a 7i32 atomic.store [i32] order.release scope.process
a 0i32 7i32 atomic.compare_exchange [i32] order.acq_rel order.acquire scope.process
0i32 atomic.new [i32] scope.thread
t atomic.load [i32] order.relaxed scope.thread
```

`a` is an authentic immutable borrowed `Atomic[i32]` operand; `t` is an
authentic immutable borrowed `ThreadAtomic[i32]` operand, not a duplicated owner.
Existing `in`/payload/field views supply that operand. Operations check the
exact cell constructor, T and matching scope, not just the scalar width.
An operation consumes its temporary borrowed operand without consuming its owner
or invalidating other immutable cell views. No operation returns a scalar loan.
The static tokens are not first-class values, cannot be stored or calculated,
and are checked even in unused bodies and unspecialized generic templates.
No default order, implicit scope, dynamic order, `consume` order, fence, wait,
notification or arbitrary callback-based atomic update is part of this proposal.

| Word, with mandatory `[T]` and trailing operands | Scalar stack effect after the borrowed cell operand | Admitted T |
| --- | --- | --- |
| `atomic.new`, scope only, no borrowed cell | `T -> Atomic[T]` for process; `T -> ThreadAtomic[T]` for thread | i32, i64, bool |
| `atomic.load`, one order and scope | `-> T` | i32, i64, bool |
| `atomic.store`, one order and scope | `T ->` | i32, i64, bool |
| `atomic.exchange`, one order and scope | `T -> T` | i32, i64, bool |
| `atomic.compare_exchange`, success order, failure order, scope | `T T -> T bool` | i32, i64, bool |
| `atomic.compare_exchange_weak`, success order, failure order, scope | `T T -> T bool` | i32, i64, bool |
| `atomic.fetch_add/sub/mul/div/rem/shl/shr/and/or/xor`, one order and scope | `T -> T` | i32, i64 |
| `atomic.fetch_neg`, one order and scope | `-> T` | i32, i64 |
| `atomic.fetch_and/or/xor`, one order and scope | `bool -> bool` | bool |
| `atomic.fetch_not`, one order and scope | `-> bool` | bool |

The slash-separated names in the table denote separate full words, for example
`atomic.fetch_div` and `atomic.fetch_rem`, not a combined token.
Binary operations use the observed cell value as the left operand and supplied
scalar as the right operand. Every successful fetch operation and exchange
returns the old value, not the newly written value.
CAS consumes expected then desired, compares exact integer/boolean values, and
returns observed then success flag, with the flag on top. Success returns the
expected value and writes desired exactly once. Strong CAS fails only on
inequality. Weak CAS may fail spuriously, including with observed equal to
expected; it still returns a real observation. Failure does not modify the cell,
update a caller-owned expected binding, or perform a same-value write.
Successful CAS with desired equal to observed remains an RMW modification.

The complete sharing payload closure remains scalars, Text, Bytes,
`Buffer<i64>`, owned records/variants, nested strong/weak handles, and regular
recursive weak metadata, subject to its existing exact layout and capability
requirements. This new profile adds `Atomic[T]` leaves to that closure,
including `AtomicShared[Atomic[T]]` and atomic fields inside shared records.
`ThreadAtomic[T]` leaves may occur in same-thread owned/shared payloads, but
their non-Transfer/non-Share capabilities propagate through records, every sum
arm and all strong/weak wrappers. Even `AtomicShared[ThreadAtomic[T]]` and its
empty/dead weak counterpart remain non-Transfer and non-Share.
It does not admit arbitrary interior-mutability wrappers, user `UnsafeCell`,
borrowed payload fields, local handles crossing threads, or new recursive
by-value layouts. Local families remain local even around an atomic leaf.

Share still grants no ordinary mutation. Shared payload fields, tags, Text,
Bytes and buffers remain immutable through shared views. An `in Atomic[T]`
or same-thread `in ThreadAtomic[T]` operand authorizes a **typed
synchronized-access transition**, checked by its
dedicated primitive rule, not an ordinary write through an `in` loan.
Only an exact atomic leaf and the operations above discharge that rule.
Neither a generic `in T` argument nor `Transfer`/`Share` bounds grant arbitrary
interior mutation; generic code must establish the exact supported atomic
constructor and scalar argument before specialization.
A reference-count operation, retain, downgrade, upgrade, immutable payload
projection, or successful unwrap does not itself order unrelated numeric cells.
Unwrap returns an owned atomic cell, not a scalar or permission to reinterpret
its storage. A later atomic load is still required.

### CPU-A2. Orders, CAS pairs and CPU scopes

Legal orders are exactly `order.relaxed`, `order.acquire`, `order.release`,
`order.acq_rel` and `order.seq_cst`. Their permissions are:

| Operation | Legal orders |
| --- | --- |
| Load | relaxed, acquire, seq_cst |
| Store | relaxed, release, seq_cst |
| Exchange and successful fetch/CAS RMW | relaxed, acquire, release, acq_rel, seq_cst |

CAS has the following **source** success/failure table. This proposal deliberately
chooses the conservative C++11/14 strength restriction, even where a modern
Rust/LLVM API can express a stronger failure order. Backend permissiveness
cannot silently widen source legality.

| Success | Legal failure orders |
| --- | --- |
| relaxed | relaxed |
| acquire | relaxed, acquire |
| release | relaxed |
| acq_rel | relaxed, acquire |
| seq_cst | relaxed, acquire, seq_cst |

Failure is a load, never a release. Every pair outside this table rejects
statically; release/acq_rel failure rejects regardless of the success order.
Acquire RMW orders its read part; release RMW orders its write part; acq_rel
does both. Seq_cst has both plus the global order in CPU-A4. A release-only RMW
does not acquire the value it reads. An acquire-only RMW does not release its
new value. CAS failure uses only its failure operand, not success's release
or acquire promises.

`scope.process` covers coherent ordinary memory shared by source threads within
one process/runtime domain. It is not interprocess, MMIO, device, persistent
memory, signal-handler or system-wide publication authority.
`scope.thread` covers one execution thread only and requires the exact nominal
`ThreadAtomic[T]` constructor. `atomic.new [T] scope.thread` creates that
constructor; `scope.process` creates `Atomic[T]`. All subsequent operations
require the corresponding constructor/scope pair. Neither family admits a
scope-changing alias, cast, reinterpretation or live promotion.

Thread cells remain confined for their entire initialized lifetime, including
aliases and destruction. The checker enforces this through declared nominal
types and capability closure, not a hidden allocation flag or whole-program
inference. A function may accept or return an explicit `ThreadAtomic[T]` on its
current thread, subject to ordinary lifetime rules. Its exported signature
retains that constructor. It cannot cross spawn, channel, shared capture or
any `T Transfer`/`T Share` interface, even through a nominal wrapper or a
generic instantiation. Unknown/erased scope identity rejects.
Authenticated types, source/KIR signatures and generic substitutions retain
the constructor/scope distinction before execution.
Process-scope and thread-scope aliases cannot name the same live allocation.
Loading a scalar from a thread cell and explicitly constructing a new process
cell is legal; it creates a different allocation and does not migrate aliases,
identity, history or synchronization from the old cell.

The process scope is the proposed cross-thread baseline, not a strongest-order
subset: all legal relaxed/acquire/release/acq_rel/seq_cst combinations must work.
GPU invocation/subgroup/workgroup/device scopes, CPU-GPU shared cells,
cross-device/system scope, and mixing host/device atomic representations reject.
No host coherence, unified memory or GPU robustness setting substitutes for an
independent qualified scope mapping.

### CPU-A3. Numeric values, errors and RMW linearization

Atomic integer operations use exactly the frozen scalar table above:
add/subtract/multiply/negate wrap modulo 2^32 or 2^64; division truncates toward
zero; remainder has the dividend's sign; right shift sign-extends; left shift
discards high bits. Bitwise operations use the fixed-width representation.
Boolean and/or/xor/not operate only on canonical false/true. There is no
boolean arithmetic, division, remainder, shift, negate, numeric cast or ordered
comparison builtin. Unsupported T/operation combinations reject, rather than
coercing bool to an integer. Loads may feed ordinary scalar comparisons/casts;
their errors and effects remain the frozen scalar rules.

A primitive successful RMW has one modification-order linearization point.
A synthesized fetch operation must use a real retry loop, not separate
load/compute/store. In the following semantic algorithm `M` is its one source
order, and `F(M)` is relaxed for relaxed/release, acquire for acquire/acq_rel,
and seq_cst for seq_cst:

1. Validate all static operands and immutable scalar arguments before access.
   A zero divisor traps `R001`; a negative or width-or-larger shift count traps
   `R003`. These argument-only failures perform no atomic event.
2. Read an initial old value with `F(M)`. Compute the frozen scalar candidate
   without publishing it. Every speculative compute must avoid backend UB.
3. If old is MIN and divisor is -1, division and remainder trap `R002` at that
   actual observation. This is a terminal load event with `F(M)`, not an RMW.
   Concurrent correction after that observation does not undo the trap.
4. Otherwise compare/exchange old to candidate, with success `M` and failure
   `F(M)`. Success returns old. Failure returns a fresh observed value; discard
   the candidate and recompute from that observed value before retrying.
   A spurious weak failure may return the same value.

The initial load or most recent failed-CAS observation is the only value from
which step 3 may trap. No stale earlier candidate may trap after a newer
observation or successful CAS. A successful update ends the operation; cleanup
cannot retroactively turn that update into an arithmetic rejection.
For an observing `R002` trap, earlier failed attempts and their acquire/SC
observations remain real memory effects. No attempt writes on the trap path,
even if the implementation could cheaply emit a same-value RMW.
The trap event may therefore acquire a release sequence, but cannot release
or extend one. Choosing a correction race winner is nondeterministic, not an
unbounded retry error or permission to invent a value.

Even an identity result such as fetch-add zero is an RMW on success. Stores
of the current value are modifications too. This matters to release sequences,
SC order and observers; optimizers cannot replace them with no-ops.
Integer numeric overflow never raises reference-count-overflow.
Reference counts instead use the separate nonwrapping checked ceiling and
terminal overflow behavior in [shared-runtime.md](shared-runtime.md).
Numeric atomic operations cannot read or mutate those hidden counts.

There is no atomic float operation or relaxed floating numeric mode here.
Ordinary f32/f64 values may move as owned Copy messages or immutable shared
payloads, but their arithmetic keeps the existing host floating contract,
including its lack of portable NaN-payload/bitwise numerical qualification.

### CPU-A4. Events, observations and happens-before

The source model is **Khan CPU event model revision 1 (`CPU-MM1`)**.
Its release-sequence, coherence and SC rules use the modern C++20-style
RMW-only release-sequence choice below; its deliberately stricter source CAS
pair table remains the separately chosen C++11/14 restriction in CPU-A2.
CPU-MM1 is specified here, not claimed identical to all C++20 or Rust semantics,
and requires an independent implementation/correspondence argument.

An execution records allocation/init, atomic reads/modifications, spawn/start,
enqueue/dequeue, completion/join, cancellation observation, cleanup and
reclamation, with exact task, allocation and source-operation identities.
Internal CAS attempts remain visible to the model as observations.
An initial value is a distinguished initialization write preceding publication.
Only canonical values produced by initialization or actual writes may be read.
For no-thin-air checking, form the justification graph from reads-from edges
and actual read-to-write value, address and execution-control dependencies.
Expand an RMW into a read and its dependent write for this check.
This graph must be acyclic: a read cannot justify the value or execution of
the write that, directly or indirectly, justifies that read. Initialization and
independent constants provide roots; guessing a candidate value does not.
This is an explicit source constraint, not a claim that a backend's incomplete
memory-model documentation already proves it. Lowerings must preserve it.

Each cell has one total modification order, including initialization, stores,
successful CAS and other successful RMWs. A read selects exactly one
reads-from modification of the same live cell. A successful RMW reads the
immediately preceding modification in that order; a failed CAS is only a read.
Observations must match the source operation and its computed value.
Reads cannot select reclaimed/uninitialized storage, a different allocation's
same address, a future happens-before write, or a fabricated bit pattern.

Sequenced-before is source order within each thread, including argument
evaluation, control flow and cleanup. A release modification heads a release
sequence consisting of itself and the maximal contiguous suffix of RMW
modifications to that cell, by any thread. A plain store by any thread breaks
that sequence, even by the original releasing thread. Failed CAS does not
modify or extend the sequence, but does not break an otherwise contiguous RMW
sequence. An acquire read that reads the release or an RMW in its release
sequence synchronizes-with that release. Relaxed reads do not acquire.
One acquire may synchronize with multiple release heads whose sequences
contain the observed RMW.

Happens-before is the transitive closure of sequenced-before and
synchronizes-with, including the runtime edges below. It must be acyclic.
Per-cell coherence imposes all four constraints:

- Happens-before-ordered writes appear in the same modification order.
- If a write happens-before a read, that read sees that write or a later
  modification, never an earlier one.
- If a read happens-before a write, its reads-from write precedes that later
  write in modification order.
- If one read happens-before another read, the latter reads the same or a
  later modification, never goes backwards.

There is one total SC order for all process-scope seq_cst operations in a
runtime domain, not one per cell. It respects happens-before between SC
operations and their per-cell coherence order. An SC read cannot read from a
modification earlier than an SC modification preceding that read in SC order.
If an SC read reads an SC modification, that modification precedes the read in
SC order and no later SC modification of the cell intervenes there.
A permitted non-SC reads-from source still satisfies coherence and cannot
happen-after the read. These rules include SC failed CAS and terminal SC
arithmetic observations, not just writes. Thread-scope SC operations require
only that confined thread's order; no cross-thread edge can rely on them.
Mixed SC/non-SC programs do not gain an all-operations total order.

Runtime publication contributes these specific edges:

| Runtime event | Release/acquire publication edge |
| --- | --- |
| Successful spawn | Parent events before the committed transfer happen-before the child's first source instruction |
| Completed, cancelled or failed task joined/drained | Child events, including its completed source cleanup, happen-before the observer resumes after native join |
| Successful channel enqueue and matching dequeue | Producer events before that enqueue happen-before consumer instructions after receiving that exact message |
| Failed spawn/send | No child/message publication edge; the exact original owner remains in the specified failure arm |
| Polling Full/Empty, close/disconnect or cancellation request alone | No user-payload publication edge and no substitute for join or matching receive |

FIFO means successful enqueue order, not racing invocation order or fairness.
Receiving one message does not acquire a later producer's unrelated writes.
Joining one task does not order another unjoined task. Internal channel locks
or cancellation flags may create stronger implementation edges; source code
cannot rely on those unpromised edges. Cancellation coordinates stop requests,
not payload publication or rollback. No order mode promises execution time,
fair scheduling, termination, constant time, cache behavior or secrecy.

### CPU-A5. Ownership, provenance, initialization and reclamation

Construction checks layout, quota and carrier storage before owner publication.
It writes one complete valid scalar before any alias can observe the cell.
The proposed owned carrier is actual stable, aligned native atomic storage,
not an evaluator scalar in `Rc<Cell<_>>`/`Rc<RefCell<_>>` with a new capability
bit. Its source identity binds the authenticated module/type context, original
allocation generation, exact `Atomic[T]` or `ThreadAtomic[T]` constructor,
constructor-determined scope and lifetime. Same-thread moves transfer that
identity without scalar copying or hidden retaining; only process cells may
participate in cross-thread transfer.
Raw addresses, numerically equal foreign TypeIds, arbitrary host values and
descriptor hashes alone cannot forge it.
The proposed Rust `ThreadAtomic` carrier contains a zero-sized locality marker
that prevents both Send and Sync, even though its underlying native atomic
primitive has those host traits. The marker is not evaluator `Rc` storage.
Its nested counted carriers retain the same host restriction; no unsafe trait
implementation, erased carrier conversion or runtime flag may bypass it.
The process carrier and its payload schema remain separately transferable.

Records and selected variants retain their actual initialized atomic leaves;
inactive or moved fields are not valid operands. Views retain their original
owner and checked field/payload path. Immutable aliases may perform atomic
operations concurrently on the same process-scope cell. They cannot authorize
partial overlap, a different width, byte access or an ordinary mutable loan
to that scalar storage. Mixed atomic/non-atomic access to a live cell rejects,
even when the programmer believes external synchronization makes it safe.
Initialization before publication and runtime destruction after all access
ends are the only non-atomic representation accesses. There is no source
`get_mut`, raw conversion or scalar `into_inner` escape hatch in this version.

Every spawn/channel boundary must move a genuinely transferable owned carrier
or acquire a stable runtime-owned lease from the task contract. Worker execution
builds fresh operand stacks, bindings, limits, source views and loan state.
The existing evaluator's `Rc`, `Cell`, `RefCell`, private aliases, source loan
objects and mutable execution bookkeeping never cross threads and never gain
unsafe Send/Sync. Parent-local views stay local. A child view is reconstructed
from the exact transferred/leased allocation and original source provenance,
not from a parent pointer to evaluator state. Transfer/Share derivation remains
necessary but is not a storage-conversion implementation.

Drop consumes one owner, not the payload observed by a load. A cell cannot be
dropped, moved, replaced, unwrapped from its shared owner, or reclaimed while
its own view/lease still permits access. A shared allocation's final strong
release closes upgrades and waits for all authorized payload accesses by the
ownership/lease rules before destroying its atomic fields. Existing count
release/acquire and implicit-weak rules remain unchanged; numeric ordering
operands cannot weaken them. Reclamation follows the final owning obligation,
not an atomic numeric zero, guessed strong count or elapsed grace period.
No hazard-pointer, epoch collector or lock-free raw pointer API is admitted.
Cycles and deliberately forgotten owners retain the existing honest leak
boundary; they never permit stale safe aliases to access reused storage.

A conflicting ordinary shared mutation, unsynchronized non-atomic access,
invalid alias, uninitialized access or premature reclamation is invalid source
and must be rejected by the safe checker. Defensive runtime detection fails
the invocation/domain before the invalid memory operation. It is not a
successful arbitrary value or optimizer assumption that safe execution has UB.
If compiler/runtime code permits an undetected race, that is a soundness defect,
not defined source behavior. Unsafe foreign interference remains excluded.

### CPU-A6. Failure, cancellation and bounded cleanup

Arithmetic traps retain `R001`/`R002`/`R003` and exact originating source span,
task and operation identity. A worker trap fails that child and requests
fail-fast cancellation of its owning scope's siblings, waking channel waiters.
After child-local cleanup, an ordinary failed task may expose the task
contract's `task.join.match` failed arm and opaque `TaskError` only when every
borrowed inout root is known initialized and its child access obligations can
close safely. Joined failure observation and explicit error drop/propagation
follow that contract; propagation preserves the original diagnostic.
If failure leaves an incomplete borrowed inout root, latch whole-domain
failure with the original child diagnostic before releasing protection.
No parent match arm resumes and no enclosing task catches this condition.
Cancel and join descendants, then retire actual live owners and partial
initialization masks exactly once; quarantine only if safe complete cleanup
cannot be established. There is no repair, rollback or resurrected owner.
This is not a general exception facility and never resumes the failed instruction.
An unobserved child failure, propagated error or body failure fails the scope
according to the task contract. Scope exit closes admission, joins all admitted
children, then drains unclaimed results and queued owners before invocation
failure can return. A handled child error does not itself become an unobserved
invocation failure; cancellation already requested remains monotonic.
Each initialized owner follows its lexical/field cleanup exactly once, including
atomic leaves and strong/weak releases. No user destructor or source instruction
executes under an atomic/channel bookkeeping lock. Borrowed parent storage and
invocation/code storage remain live until joining all possible users and
retiring every relevant lease.

An observing trap is not transactional rollback: earlier atomic writes,
successful sends, completed work and I/O may remain visible. A failed
invocation publishes no partial success result, but previously published
messages/writes are not withdrawn. A sibling may complete before observing
cancellation; cancellation does not relabel a committed valid completion.
Multiple racing failures retain their individual provenance; any selected
primary failure follows the task contract, not an invented numeric precedence.
No source recovery may resume the failed instruction or reuse tombstoned owners.

Compiler/checker metadata, live cells, payload bytes, scopes, unjoined tasks,
channel capacities, input staging and diagnostic storage require checked,
finite limits charged before publication, as specified by the task and sharing
contracts. Exhaustion has a typed admission failure or invocation diagnostic,
never silent wrap, partial publication or changed arithmetic. A fuel/cancel
check inside a retry loop may stop only before a successful commit and must
retain earlier real observations. There is no retry-count success fallback:
contention or weak CAS spurious failure can prevent completion indefinitely.
No timing deadline or bounded cleanup duration follows from bounded storage.
Noncooperating native code can prevent join and therefore prevent reclamation.

Reference-count overflow, invalid counted-runtime allocation/layout and
destructor failure retain the process-fatal behavior of the selected shared
runtime. They are not ordinary numeric modular overflow or recoverable child
`R002` outcomes. Process abort promises neither remaining source cleanup nor a
usable runtime instance. General host allocator abort, panic-abort and foreign
failure likewise cannot be presented as a successfully drained source trap.
Recoverable checked invocation routes must use their own nonfatal hooks for
recoverable errors and still join before unloading code; they cannot call a
fatal wrapper and pretend to have returned an error.

### CPU-A7. Target mapping, optimizer rules and identity

The initial proposed target is private coherent
`x86_64-unknown-linux-gnu` ordinary process memory, with 8-, 32-, 64- and
pointer-width native atomics. Bool uses canonical 0/1 byte storage, i32 uses
32-bit storage and i64 uses 64-bit storage; reference counts keep their own
pointer-width contract. Minimum cell alignment is respectively 1, 4 and 8
bytes, or any larger alignment required by the pinned target ABI. Complete
containing layouts preserve that alignment and disallow packed/overlapping
atomic fields. Source-visible layout and private runtime glue must agree.

Compile-time target features, layout checks and runtime ABI validation are
baseline admission prerequisites, not hardware concurrency qualification.
The separate qualification requirements in CPU-A8 remain mandatory even when
every baseline capability check succeeds.

The target capability record must establish native atomic load/store/exchange/
CAS for these widths and required alignments. A synthesized multiply/divide/
remainder/shift/negate uses the CAS protocol in CPU-A3; it need not have a single
hardware instruction. Lock-free cell operations do not make those loops
wait-free or guarantee individual progress. This initial proposal has **no
lock-backed fallback**: missing width, alignment, coherent-domain capability or
required runtime ABI rejects target admission. It must not silently link
libatomic, use a mutex or lower to non-atomic access. A future fallback requires
its own target identity and protocol, including cross-cell SC integration,
failure, cancellation, reentrancy, cleanup and progress rules. No such fallback
is claimed to exist.

| Source meaning | LLVM atomic ordering | Rust `Ordering` |
| --- | --- | --- |
| relaxed | `monotonic` | `Relaxed` |
| acquire | `acquire` | `Acquire` |
| release | `release` | `Release` |
| acq_rel | `acq_rel` | `AcqRel` |
| seq_cst | `seq_cst` | `SeqCst` |

LLVM `unordered` is not a relaxed source load/store. Process scope maps to
LLVM's default coherent CPU synchronization domain, subject to the explicit
same-process source restriction, not a source system-scope claim. The nominal
`ThreadAtomic[T]` rule permits LLVM `syncscope("singlethread")`; `Atomic[T]`
operations must never be narrowed to that scope, even if locally used.
A Rust reference runner may implement thread scope with stronger ordinary Rust
atomics only while retaining the non-Transfer/non-Share nominal carrier contract.
MLIR lowering must preserve explicit type, alignment, order, CAS order pair and
scope through conversion to the pinned LLVM dialect. If a chosen MLIR operation
cannot express one field, use a reviewed explicit LLVM-dialect operation or
reject that route; do not drop the field. Rust/LLVM APIs admitting more CAS
pairs do not override CPU-A2. Tool versions and emitted order operands require
separate correspondence evidence.

No safe-code premise alone authorizes LLVM `nsw`, `nuw`, `inbounds`, `noalias`,
`readonly`, `invariant.load` or floating fast-math attributes. Immutable views
of an atomic cell are neither immutable values nor exclusive aliases.
Lowerings must guard division/remainder and shifts before issuing an instruction
that could produce UB/poison, including unsuccessful speculative candidates.
They cannot hoist a trapping computation across an observation, merge/remove
observable RMWs, speculate stores, invent reads-from values, treat cancellation
as rollback, or weaken release/acquire/SC and lifetime edges. An optimization
may strengthen physical ordering only while preserving an allowed source
execution and the declared progress/effect boundaries. A sequentially consistent
reference-only evaluator is not a sufficient oracle for weaker orders.

Reuse the six effects in [effects.md](effects.md), without a new `atomic`,
`concurrent` or `thread-safe` effect. Cell creation contributes `allocation trap`.
Load/store/exchange/direct CAS and direct hardware boolean/bitwise/add/sub RMW
have no direct language trap effect beyond defensive/runtime failures.
Synthesized fetch operations contribute `nontermination-possible`; division,
remainder and shifts also contribute `trap`. Target-specific direct versus
retry lowering may not narrow an exported bound: the source classifier must
conservatively include every retry permitted by its admitted route set.
Ordinary scope/task/channel effects and implicit payload cleanup effects still
join independently. Source and canonical KIR analyses must classify the new
operations independently and reject missing classifiers or narrower interfaces.

The proposed private runtime ABI is `khan-cpu-concurrency-v1`. Its source
profile identity includes this atomic numeric contract, the task/channel
contract, exact extended sharing payload schema, effects, lifetime/lease
relations and original source/type witness. Both nominal atomic constructors
and their scope identities survive authenticated type descriptors, generic
binder substitutions, exported interfaces and payload schemas.
Every backend artifact and package lock/cache key additionally binds target
triple/data layout, runtime ABI, constructor/scope-specific carrier
layout/alignment/lock-free mapping, order/scope mapping, toolchain versions,
original source bytes and dependency/interface digests. Identical physical
layouts never authorize erasing the two nominal constructor identities.
Reference, native LLVM, pinned MLIR and checked-ORC routes, if admitted, require
distinct exact backend identities and full source-bound correspondence.
Only scalars may cross those routes' external execution entries; internal
task/channel payloads retain the complete owned closure, not a scalar-only
substitute. An external entry is not a public C or foreign thread API.
Existing sharing package schemas/locks and checked-ORC scalar entry rules
cannot authorize this profile. No manifest spelling, relabeled old artifact,
branch state or capability digest enables execution. A missing new schema,
loader, carrier conversion or route implementation is a closed gate, not a
fallback to an older profile.

### CPU-A8. Litmus results and implementable fixture matrix

The following are required proposed fixtures, not reports of tests run.
All shared variables in these litmus tests are process-scope integer atomics,
initialized to zero before spawning. `D` and `F` name different cells;
observations are collected only after joining all participating tasks.
`W` denotes atomic store, `R` load and `FAA` fetch-add; order suffixes are
explicit. Initialization/spawn/join must not add an edge between the racing
middle operations. A harness barrier must not accidentally serialize them.

| Fixture family and exact concurrent actions | Allowed observations | Forbidden observations/reason |
| --- | --- | --- |
| MP-RA: T0 `W(D,42,relaxed); W(F,1,release)`; T1 `f=R(F,acquire); d=R(D,relaxed)` | `(f,d)=(0,0),(0,42),(1,42)` | `(1,0)`: acquire reads release; D write happens-before D read |
| MP-RLX: same, but F store/load relaxed | The four pairs with f in {0,1}, d in {0,42} | Any other value; relaxed alone does not publish D |
| SB-RLX: T0 `W(X,1,relaxed); r0=R(Y,relaxed)`; T1 `W(Y,1,relaxed); r1=R(X,relaxed)` | `(0,0),(0,1),(1,0),(1,1)` | Values outside {0,1} |
| SB-RA: same, release stores and acquire loads | The same four pairs, including `(0,0)` | Assuming acquire/release always forbids store buffering is incorrect; zero reads do not synchronize |
| SB-SC: all four operations seq_cst | `(0,1),(1,0),(1,1)` | `(0,0)` creates a cycle in the one SC order |
| RS-RMW: T0 `W(D,42,relaxed); W(F,1,release)`; T1 `old=FAA(F,1,relaxed)`; T2 `f=R(F,acquire); d=R(D,relaxed)` | If `old=1` and `f=2`, `d=42`; other observations follow actual reads-from/MO | With those two guards, `d=0`; RMW extends release sequence |
| RS-STORE: replace T1's FAA with `W(F,2,relaxed)` | `f=2,d=0` or `f=2,d=42` | Inferring publication merely from numeric F=2; plain store breaks release sequence |
| CAS-FAIL-A: T0 MP-RA writer; T1 strong CAS F expected=0 desired=2 success=acq_rel failure=acquire, then relaxed D load | If CAS returns `(1,false)`, D=42 | D=0 under that guard; failing CAS acquires the observed release |
| CAS-FAIL-R: same, failure=relaxed | Under `(1,false)`, D=0 or 42 | Any CAS write, release edge, or release-sequence extension on failure |
| CAS-WEAK: F=0 with no writer, weak CAS expected=0 desired=1 | `(0,true)` with F=1, or spurious `(0,false)` with F=0 | Strong CAS spurious failure; weak failure secretly writing F |
| CAS-RMW: T0 release F=1 after D=42; T1 successful CAS F 1→2 relaxed; T2 acquire F=2 then D | Under actual successful 1→2 and reads-from that write, D=42 | D=0; success is an RMW release-sequence member |
| IRIW-SC: T0 SC X=1; T1 SC Y=1; T2 SC reads X then Y; T3 SC reads Y then X | Results consistent with one SC order | T2=(1,0) and T3=(1,0) together |

Value equality alone never establishes a reads-from source in the general
model. These guarded cases use unique writes where stated; extended variants
must retain event identities. Add release-only-RMW versus acquire-only-RMW
variants to show that read and write halves have different effects. Add failed
CAS between a release and later RMW to show it neither breaks nor extends the
sequence. Use atomic D in message passing; replacing D with mutable
non-atomic shared payload access is a negative checker fixture, not a valid
race-free implementation of this proposal.

The rule-to-fixture index must materialize the following matrix, with separate
expected outcomes, source-checker, reference-event-model, native LLVM, MLIR and
each proposed checked execution route columns. A missing/unsupported route is
recorded as closed, never a passing implementation cell.

| Proposed IDs | Required cases and oracle |
| --- | --- |
| CPU-A-TYPE | Each of three T × both nominal constructors; exact Transfer/Share derivation, explicit same-thread function inputs/results, wrong payload/width, float/unsigned/pointer/aggregate/bool arithmetic, implicit scalar load, duplicate owner and forged/foreign provenance reject; nested records/variants and recursive weak payloads exercise real leaf layouts |
| CPU-A-ORDER | Every operation × all five orders × both constructor/scope pairs; every 5×5 CAS pair for both CAS words; accept exactly CPU-A2; mismatched constructor/scope, dynamic/missing/consume/fence/system/device operands reject |
| CPU-A-NUM | Every admitted operation × T × both nominal families × zero/one/MIN/MAX and wrapping boundary operands; div/rem zero and MIN/-1; shifts -1, 0, N-1, N, N+1; boolean truth tables; old-value return and same-value RMW distinction |
| CPU-A-RETRY | Initial/failed-CAS observations, strong/weak failures, forced interference, candidate recomputation, MIN/-1 corrected before or after terminal observation, invalid argument before access, SC/acquire trap observations, cancellation/fuel before commit; assert no stale trap or hidden same-value write |
| CPU-A-LITMUS | Every family above, each relevant legal order weakening/strengthening, actual reads-from guards, release sequence interrupted by store versus failure, coherence monotonic reads, no-thin-air dependency cycles and mixed SC/relaxed controls |
| CPU-A-PUBLISH | Spawn/join success/failure, exact channel message publication, Full/Empty and failed send without publication, unchanged failed-send owners, same-cell retained strong aliases, weak upgrade/final-drop races, no reliance on cancellation publication |
| CPU-A-LIFE | Partial initialization, active variant, field moves, outstanding view/lease, premature drop/unwrap, generation reuse, mixed-width/atomic-nonatomic access; reject ThreadAtomic through direct/generic/exported Transfer/Share, spawn, channel, every aggregate/sum arm and strong/weak wrapper; reject live promotion/scope aliases; allow scalar load followed by a separately allocated process cell |
| CPU-A-FAIL | Real source arithmetic failure with sibling cancellation; blocked channel wake; committed writes remain; all-child join before result/queue cleanup and code unload; first/secondary failure provenance; recoverable allocation limits versus fatal count/destructor child-process cases |
| CPU-A-MAP | Target capabilities and every constructor/width/alignment; unaligned/packed/unsupported target refusal; no implicit libatomic/locks; emitted LLVM/MLIR orders and scope; Rust nominal carrier mapping; guarded division/shift IR without unwarranted flags; reject erased/swapped constructor identities in types, exports, source packages and backend artifacts |
| CPU-A-BOUND | Metadata, bytes, nodes, channels, tasks and diagnostic limits immediately below/at/above each configured ceiling; no partial owner publication; retry exploration/fuel exhaustion classified as incomplete, never semantic success |

Each row must name source fixture bytes, expected result/trap/diagnostic,
source span, rule IDs, target/profile/runtime identity and independent expected
ownership/count events. Arithmetic rows reuse the frozen scalar expected table;
they do not generate expected answers by running the implementation under test.
Reference-model and compiler/lowering cells require distinct checks. Mutation
controls weaken a required acquire, replace a retry RMW with load/store, allow
an illegal CAS pair or remove a division guard; the relevant oracle must fail.

Finite exploration must declare its state space before running. The initial
required litmus exploration bound is at most four threads, four atomic cells,
six source memory operations per thread, values used in each listed fixture,
and at most two internal failed attempts before an eventual success/trap.
Enumerate every modification order, reads-from choice, SC order and weak-failure
choice within that bound; constrain computed values and reject event graphs
violating CPU-A3/A4. Record schedules, bounds, model version, input digest,
assumptions, counterexamples and truncated/incomplete branches. Larger arithmetic
domains use separate deterministic edge classes and seeded stress, not an
unbounded claim. A retry cap, finite value domain or absent forbidden result
never proves unbounded correctness, fairness or all-hardware safety.

Hardware qualification separately needs original-source concurrent fixtures
on each exact claimed CPU/OS/toolchain/backend/runtime combination, optimized
and instrumented builds, contention/publication/lifetime stress and emitted-code
review. Record iteration counts, seeds, observed allowed outcomes, forbidden
outcome failures, test perturbations and sanitizer limitations. Failure to
observe an allowed weak outcome is not nonconformance and is not evidence that
the outcome is forbidden. A forbidden observed outcome is a blocker.
No hardware tests, bounded model checks, runtime implementation, independent
proof or ADR acceptance is claimed by writing this proposal.

### CPU-A9. Design dependencies and admission gates

Implementation depends jointly on the task contract's explicit source captures,
structured lifetime leases, owned channels, fail-fast failure and draining rules;
the sharing contract's full closed payload schemas, exact count/drop protocol
and source joint-case provenance; the unchanged frozen scalar trap table;
independent source/KIR effects and ownership checking; actual transferable
atomic carriers and per-thread execution state; and exact private backend/
package admission identities. These are conjunctive requirements, not
interchangeable evidence.

P003-T04 and K006-AC01/02 require executable rules and a populated semantic test
index after this design is implemented. P003-T06/K006-AC04 additionally require
independent scoped review with explicit assumptions and correspondence evidence.
A proof claim requires a named machine checker, input digest and assumption
list; otherwise the result is an argument. Existing host-runtime checks and
the proposed matrix do not complete either gate. Until every admitted route
has its own implementation and evidence, source concurrency remains closed.
