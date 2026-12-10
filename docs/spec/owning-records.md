---
normative: true
language_profile: data-types-experiment-0
date: 2026-10-15
---

# Experimental whole owning records

The Data profile admits records containing `Buffer<i64>` owners and nested records containing those owners. Whole construction, moves, consuming results, Copy field reads, and scoped field borrowing execute through the reference runtime and private experimental LLVM backend. Standalone and locked private-package Wasm use the separate schema 3 `owning-records-wasm-0` contract and local loader/Worker route. These implementations do not establish a complete aggregate language, public aggregate ABI, browser qualification, or release readiness.

This extends the [Copy record contract](data-types.md) and [buffer ownership rules](resources.md). Record identity, constructor arguments, field order, source visibility, and matching sealed type context remain significant. Transfer and Share describe payload capabilities; neither grants source Copy or mutation permission.

## Executable source example

```khan profile=data-types-experiment-0
record Pair { left Buffer<i64>, right Buffer<i64> }
record Outer { pair Pair, marker i64 }
fn fill(inout b Buffer<i64>) effects [trap] { b 0 7 buffer.set }
fn first(in b Buffer<i64>) -> i64 effects [trap] { b 0 buffer.get }
fn pass(take x Outer) -> Outer effects [] { x }
fn main() effects [allocation trap host-io] {
    1 buffer.new 2 buffer.new record.new Pair 99 record.new Outer let original
    original field.with Outer pair inout {
        field.with Pair left inout { fill }
    }
    original pass let moved
    moved field.with Outer pair in {
        field.with Pair left in { first }
    } println
    moved field.get Outer marker println
}
```

```output
7
99
```

Save this example as `/tmp/khan-owning-records.kh`. Using an already built local CLI from the workspace root:

```sh
khan/target/debug/khan run /tmp/khan-owning-records.kh \
  --language-profile data-types-experiment-0
```

The output is exactly `7`, then `99`, each followed by a newline. Allocation is an explicit effect. `pass` consumes `original`; using that binding afterward fails. `moved` remains live through the field reads and is destroyed at scope exit. The [reference fixture](../../tests/owning_reference.rs), [native fixture](../../tests/owning_native.rs), and [standalone Wasm fixture](../../tests/owning_wasm.rs) exercise this same program.

## Ownership and field operations

`record.new` consumes fields in declaration order, with the first field lowest on the operand stack. Every owning operand must be initialized, unique, movable, and from the matching type context. Construction preflights the entire operation before consuming inputs. Duplicate constituent allocations, live loans, borrowed inputs, overwritten destinations, and exhausted budgets reject without a partial verifier transition.

`let` moves an owner into an immutable binding. `take` moves the whole record to a callee; an owned result moves it out before local cleanup. All constituent ownership obligations move together. `in` and `inout` borrow the object without creating owner drop flags. Word-form owning inputs have consuming mode. Implicit value mode on a non-Copy record parameter is rejected.

`field.get Record field` reads a Copy field. A named owning receiver survives the read; a temporary receiver is destroyed afterward. It never extracts an owned field. `dup`, `over`, equality, printing, arithmetic, numeric casts, and scalar foreign conversion cannot copy or reinterpret an owning record.

`field.with Record field in { body }` opens a shared field view. `inout` opens an exclusive view. The field must itself be an executable owner; Copy fields use `field.get`. A view retains its root, field path, region, permission, and authentic parent loan. It is not a second allocation or owner. The body may read/write it or call an authorized synchronous borrowed helper. Copy results and independently allocated owners may leave the body; the view cannot be bound as an owner, packed, consumed, returned, or carried through a continuing backedge. A temporary receiver is destroyed after the scope; a named receiver survives.

Nested projections and borrowed helper calls reborrow from the authentic parent. A shared parent cannot grant exclusive access. Conflicting parent access is suspended while a child loan lives; ending the child restores it. Ending a parent while its child lives rejects. Field visibility follows the actual defining module and authorized direct imports, including in generic templates and omitted source after a trap.

Alias checking uses validated record paths. Different sibling fields may hold shared or exclusive loans simultaneously; a Copy field read can coexist with an exclusive loan to another field. Prefix paths overlap their descendants, and whole-record operations overlap every field. Two shared loans may overlap for reads. A parent view cannot strengthen its permission, escape its region, or end while a child remains live. This path contract runs through concrete and unused generic checking, omitted source, reference execution, native LLVM and schema 3 Wasm/Worker execution. [Source cases](../../tests/disjoint_source.rs) and [backend cases](../../tests/disjoint_backends.rs) preserve independent expected outputs. The separate [partial-record extension](partial-records.md) admits destructive field extraction, initialization and replacement with explicit presence state; the whole-record rules here continue to require complete initialization.

Conditional results may join distinct initialized owning alternatives of the same ground type, including old-versus-fresh results and lawful consumed tuple or packed-field permutations. Different owning interfaces require genuine explicit predecessor moves. Surviving external owners keep their exact identities and paths; loans, views, jobs, regions, capabilities and initialized facts remain protected. A borrowed result, duplicate owner edge, missing consuming move or one-sided external consumption rejects. Continuing backedges preserve the carried contract; branch correspondence alone cannot replace an outer owner on a repeating edge. Partial path restoration requires the private edge/install receipts specified in [partial records](partial-records.md). Resource-free scalar slots follow the independent typed-stack proof.

Compiler-owned conditional transfer masks identify the exact function and source-node preorder ordinal, owning result slots and verified predecessor moves. Masks consume only differing owning result interfaces; equal owner paths do not acquire extra transfer authority. Source spans are diagnostic locations and cannot identify an ownership event. Raw KIR reverification discards source invocation authority, and source witnesses validate mask completeness against the actual verified instructions.

## One executable verification boundary

Validated descriptors derive an immutable, shared ownership shape graph. Capabilities come from actual fields, not supplied booleans. Shape handles bind the originating type context; semantic ground hashes and legacy primitive tags are unchanged. Ordered occurrence paths retain each buffer allocation exactly once, including nested fields.

Actual typed KIR distinguishes whole owning construction/move/drop, Copy field reads, and projection begin/end. The resource projector derives composite inputs, explicit consuming moves, call loans, type-derived result shapes, transfers, and cleanup from that KIR. The shared ownership kernel verifies constituent identity, initialization, regions, parent loans, leases, joins, and exits. A scalar record instruction cannot hide an owner operand. A forged move, field, mode, region, or cleanup instruction cannot be accepted through an annotation.

Omitted source after `trap` runs the same transitions from authentic executable checkpoints. Cursor forks, exact comparisons, fingerprints, and copy accounting include composites, views, and reborrow edges. Fingerprints are lookup aids, not ownership certificates. Failed composite operations preserve the exact cursor and source-event freshness.

Generic templates additionally undergo true rigid typing under their written bounds, including unused templates. A separate ownership representation erases only current Copy-implied binders to zero-resource slots; it preserves fixed Buffer leaves and ordered record topology. This is not sample instantiation or a scalar typing proof. Copy, Numeric, and Integer currently imply Copy, so their argument values cannot add ownership leaves. Marker types/names carry no ownership facts at scalar joins; owner types, places, paths, loans, and complete cursor state remain exact.

The ownership representation verifies the original template through the shared kernel. Unsupported non-Copy families and over-expanded owner graphs reject instead of becoming scalar slots. Application handles are validated before lookup. Synchronous Data helper interfaces retain their actual type and parameter modes; parent-loan checks reject permission escalation. Every actual ground specialization separately passes concrete checking and KIR verification. General Transfer/Share binder bounds remain unimplemented.

## Destruction, runtime boundaries, and budgets

Named owners are destroyed at lexical scope exit in reverse declaration order; owned parameters follow reverse parameter order. Within a record, owning fields are destroyed in reverse declaration order, recursively. Packing and whole moves establish one object ownership event, so terminal cleanup respects object order rather than the leaves' earlier allocation order. The reference trace fixture releases a two-element field's 16 bytes before a one-element field's 8 bytes, then demonstrates quota reuse. A surrounding owner and trap fixtures check object chronology separately.

Reference storage is distinct from immutable Copy `Value::Record` storage. It retains the checked descriptor context and shared binding tombstones; whole moves invalidate old bindings. Traversal, staging, and cleanup are bounded. The public host `Value` API has no owning-record carrier: owned-record entrypoint inputs/results reject before execution effects. Source-to-source owning calls and results are supported.

The reference runtime lazily builds a source-node index only when a function with authenticated conditional transfer masks is actually called. Traversal and sorting charge `max_steps`; retained index/key metadata has a separate 1 MiB logical ceiling. Repeated calls reuse the bounded index. It binds authentic node ordinals, not spans, and preflights all selected result owners, aliases, permissions, staging and owner-order intervals before consuming bindings. Each actual KIR move establishes its own object event, preserving tuple/field permutation cleanup order. Incoming Take roots remain retained across index, tick, call-depth or preparation failure for terminal cleanup in owner order.

Native LLVM uses a private inline record layout with buffer tokens at ownership leaves. A private batch rekey validates all tokens and reserves outputs before committing, preventing a first-child move followed by a second-child failure. Old tokens cannot conditionally free transferred owners. Native failures drain terminal resources and terminate; this does not promise language unwinding, transactional rollback, or arbitrary foreign cleanup.

Shapes have at most 4,096 descriptor nodes, 65,536 edges, depth 256, and 4,096 expanded owner leaves under default limits. A small reused nominal descriptor DAG can exceed the leaf ceiling by value; it rejects before occurrence expansion. This is descriptor reuse, not source Shared/Weak storage: raw shared-reachable roots remain unsupported by these ownership shapes. Type-context metadata/work and source cursor work/copy/input allowances are charged independently. The universal ownership context and callee contracts are shared per source, with cumulative metadata and fork budgets. Runtime instruction, frame, stack, output, and heap limits remain active. Reference live logical heap accounting defaults to 16 MiB; traversal staging is bounded against its remaining budget. Native physical aggregate expansion retains its separate conservative 16 MiB ceiling. These logical limits do not bound every allocator byte or prove process isolation.

Standalone Wasm schema 3 has its own ownership ABI/resource mode, descriptor-derived shape checks, checked batch memory access, exact embedded/sidecar agreement, and physically hidden aggregate helpers. Scalar wrappers remain the public calling surface. Schema 1/2 readers retain their existing contracts. Private schema-v4 owning Wasm packages prepare a separate semantic lock contract: `owning-records-wasm-0`, `owning-records-v1` and a canonical final type-graph hash. Selection uses the captured checked context, including generated instances and unused ground owners. Old Copy locks reject P205; unprepared owning snapshots reject P104. [Package rules](packages.md) specify exact limits, single compilation, anchored installation and diagnostic authority.

## Evidence and unfinished work

[Shape tests](../../tests/owning_shapes.rs), [kernel tests](../../tests/owning_ownership.rs), [raw KIR tests](../../tests/owning_kir.rs), [omitted-source tests](../../tests/owning_dead_resources.rs), [source tests](../../tests/owning_records.rs), and [generic tests](../../tests/owning_record_generics.rs) provide positive and negative rules, including failed-second-child atomicity and malformed/unsupported raw template interfaces. [Module tests](../../tests/owning_modules.rs) exercise field authorization; [package gates](../../tests/owning_package_gates.rs) reject unprepared or old Copy authority; [package API](../../tests/owning_package.rs) and [actual CLI](../../tests/owning_package_cli.rs) tests cover prepared owning locks and real execution. [Join tests](../../tests/owning_joins.rs) cover lawful consuming alternatives and protected external ownership. Local Node and Worker execution is not real-browser qualification.

The experimental [partial-record contract](partial-records.md) implements take, init and replace with explicit holes, protected-path restoration joins and correlated presence guards. The reference runner, private native storage groups, schema 4 Wasm loader/Worker and derived lock v5 package contract execute that subset. Complete partial-record rule coverage and target qualification remain unfinished. Required continuation also includes active variants/tagged unions, recoverable error payloads, owned text/bytes and views, strong/weak local/atomic families, general Transfer/Share binders, public aggregate C/JS/host adapters, returned loans, custom destructors, REPL/JIT/MLIR/GPU integration, and real browser/hardware qualification. Independent review, complete integration/conformance evidence, and full language-plan qualification remain separate gates. This document does not close the owning stage, repository separation, any whole ADR criterion, or the full implementation goal.
