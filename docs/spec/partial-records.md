---
normative: true
language_profile: data-types-experiment-0
date: 2026-10-11
---

# Experimental partial records

The Data profile parses and checks partial field operations on owning records.
The bounded reference runner executes them using explicit absent fields.
The explicit experimental LLVM route executes partial records under the private
`partial-records-native-0` contract. The standalone Wasm compiler and Node loader
use schema 4, `partial-records-wasm-0`, and `buffer-i64-partial-records-v1`.
Locked partial packages use the derived version 5 storage contract.
MLIR, constant evaluation and compiled caches still require their separate
partial-storage contracts. Local
execution does not qualify a complete partial-record backend.

This extends [whole owning records](owning-records.md). A parent keeps its
aggregate identity when the first or every owning field is extracted. Copy
fields and empty nested records also have real initialization state. An absent
field is neither a default scalar nor an empty resource.

| Operation | Stack input | Result and retained binding |
|---|---|---|
| `field.take R name` | Parent reference | Extracted field; named parent retains a hole |
| `field.init R name` | Incoming field, parent reference | No result; named parent installs into a proved hole |
| `field.replace R name` | Incoming field, parent reference | No result; named parent replaces a proved present field |

Inputs are listed from lowest to highest stack position. Operations require
the exact nominal record, field type, defining-module authorization and sealed
type context. Initialization rejects present storage; replacement rejects a
hole. Taking a temporary parent destroys its remaining present fields before
the extracted child escapes. Installation requires a named owning parent.
Copy parents and destructive operations through borrowed parents are not
admitted by this profile.

`field.get` copies a present Copy field. `field.with` borrows a present path.
A disjoint sibling loan can survive a path operation; overlapping permissions
reject. An incomplete parent may move locally and be destroyed, but ordinary
whole construction, arguments and returns require complete initialization.

## Source and reference example

```khan profile=data-types-experiment-0
record R { data Buffer<i64>, marker i64 }
fn main() effects [allocation trap host-io] {
    1 buffer.new 77 record.new R let parent
    parent field.take R marker println
    99 parent field.init R marker
    2 buffer.new parent field.replace R data
    parent field.get R marker println
    parent field.with R data in { buffer.len println }
}
```

```output
77
99
2
```

The reference output is `77`, `99`, `2`, each followed by a newline. Replacement
destroys the old one-element buffer. Scope exit destroys the replacement
buffer under the parent's original declaration event. Extraction establishes
the child's separate ownership event without promoting unrelated siblings.
Normal and terminal cleanup destroy only present storage.

## Control flow and proof boundaries

KIR extraction defines distinct parent and child SSA values; installation and
replacement consume an incoming value and define a new parent version. A
logical source reference does not mint another physical owner. CFG transport
deduplicates identical deferred owner references and reconstructs their logical
stack positions. Consuming joins bind source slots separately from physical
phi indices. The raw duplicate-owner edge check remains enforced.

Conditions can change operand order or partial state. A continuing iteration
must restore its complete carried ownership contract; a false exit keeps the
actual post-condition state. Runtime replacement cannot be justified by
renaming an allocation at a backedge. Private restoration receipts bind actual
CFG edges, installation instructions, paths and unchanged external facts.
Both-arm same-path restoration with a protected sibling loan has executed
source controls and a private path-join receipt. Optional unchanged arms and
branches updating different initialized paths or parents use actual baseline
or installed subtree identities. The same retained-slot rule applies to
returning iterations; unrelated roots, permissions and masks remain exact.

Continuing branches may retain a bounded set of correlated presence states.
A field operation must be valid in every remaining state. A branch on the same
proven immutable Boolean value can refine that set; an unrelated, recomputed or
changed value cannot. Copy aliases and all-equal forward phi inputs retain
actual SSA provenance. Loop-local definitions and loop-carried phi values lose
old guard facts at genuine iteration boundaries, while copies remain useful
within their current iteration. Expiring a guard does not restore a missing
field or erase ownership obligations.

Correlated states preserve source loans, jobs, regions and protected-path
restoration authority. An unrelated Copy-field extraction cannot authorize a
replacement join. Every candidate state copy and complete predecessor sweep is
charged before traversal, including rejected attempts. These rules apply to
unused generic templates, concrete specializations and omitted-source cursors.

Generic Copy-bounded record operations receive universal checks even in unused
templates. Concrete instances also pass ordinary source and KIR checking.
Omitted code receives actual prefix-cursor validation. Equal spans, editable
ASTs, raw KIR reverification and digest equality do not manufacture source
operation authority.

## Evidence and remaining requirements

[Source tests](../../tests/partial_records.rs),
[generic tests](../../tests/partial_generics.rs),
[reference tests](../../tests/partial_reference.rs),
[control-flow tests](../../tests/partial_control.rs) and
[loop integration tests](../../tests/partial_loop_source.rs) retain explicit
positive, negative, output and cleanup-order assertions. The loop integration
suite includes combined protected-loan restoration, optional alternatives and
different-field/parent iterations. Independent source/reference probes check
both selected alternatives and exact cleanup order. Whole-stage qualification
still requires the separate backend and complete rule inventories.
Historical logs remain evidence for their recorded source snapshots.

## Experimental native storage

Native owning records carry a root token, mutation revision and inline payload.
The entry wrapper registers the canonical descriptor before allocating buffers.
Root identity exists independently of leaves, including empty owning subtrees.
Private transactions validate descriptor identity, path presence, revisions,
membership and capacities before publishing a mutation. Commit and terminal
cleanup do not allocate. Replacement preserves the parent's declaration event;
extraction and moves establish receiving ownership events. Unrelated sibling
headers and buffer tokens retain their identity.

Compiler scratch has a one-MiB limit. LLVM output uses a conservative reservation
before rendering, including repeated tuple types and path-update rows, and a
16-MiB output limit. Returned buffers from the native entry wrapper are released.
The [native execution tests](../../tests/partial_native.rs) check actual CLI
artifacts, explicit release-order arrays, zero live resource counters, traps,
quota reuse and oversized-output rejection. This ABI is internal; public
aggregate adapters and checked aggregate JIT remain unsupported.

The immutable source corpus retains its original pending-support declarations.
The separate native v2 corpus, `conformance/partial-records-native-v2.json`,
promotes only the twelve observed native cells, preserving all fifteen sources,
manual oracles, goldens and sixty cells. Its original pending Wasm declarations
remain historical; new Wasm promotion requires a separately versioned corpus.

## WebAssembly storage and package boundary

The loader validates the original schema 4 embedded record, sidecar type graph,
layout digest, physical imports and bounded private memory before execution.
It prepares the canonical descriptor in host state at context 1; the guest has
no descriptor-registration import. Safe scalar entry wrappers initialize that
context before allocating buffers. Aggregate helpers remain internal.

The same runtime executes in dedicated Node Workers. Successful and trapping
calls have explicit release-order and zero-resource checks. Forced termination
of synchronously looping Wasm verifies isolate and scheduler removal; it cannot
observe a final internal cleanup callback or resource-counter snapshot.

Partial roots and legacy leaves keep their existing token encodings. A shared
issuer permanently reserves the physical upper-half partner namespaces of
partial roots, including retired roots. This prevents cross-domain collisions
while retaining the old legacy owner ceiling. Failed issuance changes neither
the counter nor its reservation frontier.

The [package contract](packages.md) derives partial storage authority from the
captured verified program and sealed descriptor. Version 5 locks bind the
partial semantic contract and distinct target ABI; old lock bytes and Wasm
schemas 1/2/3 retain their meanings. Public aggregate/resource wrappers, general
browser qualification and complete partial-record rule coverage remain open.

Still required: active
variants, general ownership binders, returned loans and public adapters.
Full integration, independent review, rule coverage and language qualification
remain open. All work and artifacts stay private and local.
