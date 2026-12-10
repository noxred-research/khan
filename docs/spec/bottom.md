---
normative: true
language_profile: row-effects-experiment-0
date: 2026-10-10
---

# Explicit trap and terminal control flow

The opt-in [row/effect profile](inference.md) and
[annotated-generics profile](generics.md) recognize the bare `trap` instruction. It reports R012 and has no normal successor or fabricated
result. The Legacy profile retains its ordinary word/name interpretation of
`trap`; these experimental profiles reserve the spelling before module names
are mangled.

```text
fn choose(flag bool) -> i64 effects [trap] {
    flag if { trap } else { 42 }
}
```

Only continuing paths must produce the declared result row. A join with one
terminal arm uses the continuing arm's row; two terminal arms remain terminal.
A terminal loop condition produces no executable body or normal exit. A
terminal body still permits the condition's false exit. Calls use their written
normal result interface: possible trap/nontermination effects do not prove that
a call never returns. An always-terminal inferred word requires an explicit
signature rather than an invented interface (I901).

## Validation after a terminal instruction

The shared source checker validates omitted scalar and concrete Buffer source.
Missing operands come from an immutable scalar-only dead floor. Each missing
operand receives a fresh constrained scalar type without consuming that floor;
distinct dead floors describe the same missing scalar tail without becoming
linked to a known pushed value. Known suffix types remain checked: `trap +` is
valid; `trap 1 true +` is invalid. A missing operand can never supply a Buffer,
owner, borrow or loan, including through later monomorphic inference.

Concrete resource legality is a separate mandatory source-validation judgment.
It uses actual verified ownership facts from the executable prefix immediately
before generated terminal cleanup. This allows a previously live owner to be
checked hypothetically after the trap without suggesting it survives runtime
termination:

```text
fn consume(take b Buffer<i64>) effects [] {}
fn main() effects [allocation trap] {
    1 buffer.new let b
    trap
    b consume
}
```

An owner moved or dropped before the trap stays unavailable. Logical owners can
also arise from an explicitly written omitted constructor or a checked call's
normal owned-result interface, after validating its arguments and modes. These
identities are source-validation facts, not SSA values, runtime handles or
guest allocations. No missing scalar operand becomes such an identity.

The same ownership transition kernel checks moves, loans, initialization,
availability and parameter modes. Named Buffer references remain deferred:
fetching `b` twice can supply two shared loans to `read(in a, in b)`; it does not
make Buffer Copy. `dup`/`over` still reject owned buffers. Taking the same owner
twice, using a moved name, consuming a borrowed input or overlapping exclusive
loans fails. Shared inputs cannot become writable through an omitted call.
Actions publish candidate resource facts/history only after successful checking;
a rejected action cannot leave a partially consumed trusted state.

A later omitted `trap` resets the operand floor and logically abandons known
temporaries. It retains binding availability and move/drop tombstones. It never
restores an earlier owner or turns an abandoned temporary into a reusable value.
These logical cleanup operations produce no executable instructions.

At a terminal function end, a terminal sibling of an actual continuing branch,
or a discarded terminal loop-body suffix, unused operands are not owned return
values. Repeated named references are discarded as references; no Return or
TransferOut is invented. Conversely, a lexical block whose logical results are
needed by later omitted source must move its owned scope results before scoped
cleanup, just as ordinary lowering does. Duplicating an owned result while
escaping that scope still fails. Actual continuing returns retain their normal
type/ownership obligations, including denial of borrowed-owner returns.

## Branch alternatives and loops

Terminal arms may consume different owners when no later operation requires
them. Their resource states remain distinct exact alternatives; later omitted
source must be valid in every incoming alternative. A Buffer known on only one
arm cannot be completed by a missing scalar operand on the other. Two known
Buffer suffixes may join at the type level while their nominal ownership facts
remain independently checked.

The alternative index only selects candidates for comparison. Digest equality
never establishes ownership equality: deduplication compares the exact operand
and binding provenance, terminal state and cursor, including retired event
history. Loop invariants compare ownership facts rather than accumulated source
event history. Those two predicates have different purposes.

An omitted loop checks one structural condition/body iteration without running
the guest. Continuing condition/backedge paths must preserve carried ownership,
resource identities, binding facts and resource positions counted from the
operand-stack top. The shared typed row solver controls scalar constraints;
scalar dead-floor padding is allowed where those constraints permit it and
cannot change a resource's identity or offset. A structural trap removes that
hypothetical backedge; its omitted suffix still receives validation. An omitted
body after a terminal condition is checked with a fresh scalar floor, not with
an invented condition result or executable phi.

## Source and executable certificate boundaries

Experimental CheckedProgram construction requires both normal concrete
KIR/resource verification and the source-only omitted-node validator. The
private source witness borrows the exact elaborated AST and inventories every
function/node, including omitted subtrees and repeated-span constructed ASTs.
Node identity is not inferred from span equality. Actual trap coordinates,
pre-cleanup operands/bindings and projected resource places must match the
verified executable prefix; every omitted node requires validation coverage.
Checked call signatures and modes are bound to that same source/IR judgment.

A private paired `Arc` token binds the source witness to its actual immutable
verified IR invocation. An unchanged immutable IR clone may preserve that
binding. Raw IR verification, transformation and later reverification establish
executable validity, not authority over unrelated source text. Equal IR values
or source spans do not replace the invocation binding. Consuming/mutating source
and checking it again requires fresh validation, even when all spans repeat.

The adapter uses the common primitive transfer descriptions and the existing
ownership kernel; it does not introduce a second scalar type checker or emit
phantom CFG blocks. The source-only pass adds no executable resource operations,
execution effects, guest allocations, output or return values. Universal generic
templates remain scalar-only: this concrete-source admission does not implement
generic resource interfaces or affine template operations. Legacy checking and
lowering retain their existing route.

## CPU bottom descriptor verification

On the CPU source profile the omitted source after a no-normal terminal is
staged as a nonexecuting declaration graph. A descriptor certificate is issued
only after a walk over every covered source node and every instruction and
terminator of that graph, charged to the cursor budget:

- Each covered node is an authenticated original node with typed facts and no
  unelaborated generic form; every node a declaration names is covered.
- A flow-sensitive availability walk checks each instruction kind against the
  same transition its ownership-kernel operation performs: moves and drops
  need a unique unloaned owner (O100 moved/ended, O101 outstanding loans,
  O107 borrowed input or projection); reads and writes respect live shared
  and exclusive loans; views (`ViewBorrow`, field/octet projections, control
  borrows, captures, payload borrows) loan their parent until ended, may not
  end before their children, and an adopted view leaves a permanent loan.
  Shared handles pin their strong owner; variant payloads move or borrow;
  CPU scopes form one lexical stack that all joining paths must agree on
  (O200); tasks, outcomes, endpoints and errors are linear controls.
- Values that already exist at the checkpoint take their availability from the
  genuine kernel state of every actual case (owned, held by a loan or job,
  borrowed shared/exclusive, or absent). An owner moved or dropped before the
  trap stays unavailable. Outputs of a no-normal call are declared logical
  owners, not storage.
- Missing scalar operands stay scalars; no row supplies an owner or control.

Every instruction kind has an explicit rule and the walk has no fallback arm. The certificate is then issued from
the checkpoint's own source issuer and sealed relation arena, never from the
staging row's claim. A descriptor with no omitted node certifies nothing and
is not retained.

## Deterministic limits and diagnostics

The omitted-source pass has separate cumulative logical allowances alongside
existing source, solver, effects, KIR and ownership limits:

| Allowance | Effective ceiling |
| --- | --- |
| Source-validation work | `min(Limits.max_steps, 1_000_000)` |
| Copied provenance entries | `min(16 * Limits.max_steps, 16_000_000)` |
| Cumulative name/input bytes | `min(16 * Limits.max_source_bytes, 64 MiB)` |
| Simultaneously live alternatives/snapshots | `min(Limits.max_steps, 256)` |
| Operand entries | `min(Limits.max_stack_items, 65_536)` |
| Binding entries | `min(Limits.max_locals, 65_536)` |
| Source nesting | `min(Limits.max_depth, 256)` |

Cursor actions, copied ownership/history entries and input/history bytes retain
their independent 1,000,000/16,000,000/64 MiB hard clamps. Copies, comparisons,
names, inventories and fingerprints charge before growth. Live-state permits
are acquired before forks, including held loop snapshots, and released with the
state. Exhaustion fails O300 rather than dropping a path or enlarging a budget.
These are deterministic logical accounting units, not total heap/RSS bounds,
physical allocation limits or wall-clock isolation. A larger allowed budget may
let an exhausted input finish; it cannot change a completed semantic judgment.

Normal compiler-thread regressions cover omitted-source nesting at 90, 127 and
255 with the corresponding source limits. Deeply nested omitted loops can
exhaust the live-snapshot allowance with controlled O300; they do not require a
larger thread stack or enlarge the independent effect-analysis depth contract.

Ordinary type/row diagnostics remain authoritative: E0205 identifies invalid
scalar/Copy/missing-resource constraints and E0208 can identify invalid loop
rows. Source ownership violations use E0300 with the underlying O-code, such as
O100 for unavailable ownership, O101 for conflicting access/loans, O107 for
borrowed-owner movement and O200 for ownership backedge disagreement. K001
rejects missing/altered source mappings, invocation binding, call-mode provenance
or coverage. All failures return no checked-source certificate.

## Cleanup and execution

KIR uses a real `Trap` terminator with a source span. Lowering emits conditional
drops for live lexical owners, owned inputs and stack temporaries before it,
in reverse current ownership creation/move order. Borrowed inputs are excluded.
The independently derived ownership CFG checks the same terminal path: no live
owners, loans, jobs or transferred-out return owners may survive it. Removing
cleanup or relabelling a trap as Legacy IR fails ordinary reverification.

Reference execution releases callee owners and then caller owners while errors
propagate. A bounded `ResourceTrace` observes released byte reservations without
retaining contents or handles; transferred results can own physical storage
outside that reservation. Native `khan_fail` drains its process buffer table
before process exit, including owners held by caller frames. Native fatal
termination is not an exception unwind or custom destructor guarantee. The
production Wasm host poisons the trapped instance and disposes its whole buffer
table; subsequent calls cannot reuse it. Table disposal does not promise physical
garbage collection, zeroization or arbitrary foreign-allocation cleanup.

Effects before the trap remain observable. Omitted source contributes no
execution effects even when its static resource checks construct logical owners
or call a conservatively effectful interface. A source loop contributes possible
nontermination only when its condition and body have actual continuing paths,
matching executable KIR cycles; recursive call summaries remain conservative.

Native LLVM emits `khan_fail(12)` followed by `unreachable`. MLIR text expresses the
same terminal call; installed upstream MLIR execution remains separate. The
current tests compare reference behavior, actual native exit/heap cleanup and
production Node-Wasm output/poisoning/resource counts with and without omitted
tails. They verify that only the executable prefix runs; they do not qualify a
language, platform, browser or complete ownership model.

Relevant compiler sources are `src/dead_resources.rs`, `check.rs`, `infer.rs`,
`primitive.rs`, `kir.rs`, `resources.rs` and the shared `ownership.rs` kernel.
Regressions live in `tests/dead_resources.rs`, `bottom_typing.rs`, `trap_backend.rs`,
`trap_effects.rs`, `trap_runtime.rs` and source-mapping/cursor unit tests. General
ownership/async/aggregate contracts, generic resources, higher-order values and
full P001/K002 completion remain required work. No full task or criterion is
qualified by this experimental source validator.

