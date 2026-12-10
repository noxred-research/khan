---
normative: true
language_profile: text-variants-experiment-0
date: 2026-10-11
---

# Experimental active variants with owned payloads

`active-variants-reference-v1` admits the reviewed active-variant source subset.
The distinct `text-variants-experiment-0` profile combines that subset with owned
Text/Bytes and the existing scalar, Buffer, record and module machinery. These
profiles run through the canonical parser, type context, checked KIR, ownership
verifier and reference evaluator. Existing Legacy/Data/Text profile names and
identifier namespaces retain their meanings. Neither new profile grants existing
native, Wasm, C, MLIR, JIT or package artifact authority, even for an empty program.

The [executed example](../../examples/text-variants.kh) constructs a mixed owning
payload, returns it through an unknown sum interface, consumes an exhaustive
match and prints `42` followed by a newline:

```sh
khan/target/debug/khan run khan/examples/text-variants.kh --language-profile text-variants-experiment-0
```

## Construction, matching and ownership

`enum Choice {Owned Payload,Number i64,Empty Empty}` declares ordered cases.
`enum.new Choice Owned` consumes exactly that case's payload. Only the active
payload is initialized, traversed or destroyed. A union with any owning case is
affine for every case, including scalar and zero-leaf cases; source `dup` cannot
copy it. Tag equality never substitutes for payload type, source ownership or
loan authority.

`enum.match Choice {Owned {...} Number {...} Empty {...}}` consumes the subject
and supplies the selected payload to its arm. Arms must be exhaustive and unique.
Every arm is checked, including statically inactive or unused bodies. Wrong leaf
families, use after move, incomplete payload repacking and overlapping loans
reject rather than gaining authority from an unreachable branch.

Owning record payloads retain field take/init/replace and scoped projection rules.
Extracted Text/Bytes have exact sealed leaf identities; matching capabilities do
not permit substituting Bytes for Text or a numeric Buffer for either. Partial
payload disposal releases initialized fields, but constructing a case from an
incomplete payload rejects. Defining-source/module access rules still apply.

The checked source/KIR interfaces describe unknown-case inputs and constructor
results without inventing a current active tag. Case-changing loops require real
consuming union moves at entry and backedge, exact nominal interface continuity,
external ownership facts and absence of live loans/jobs on replaced roots.
Removing the actual moves cannot turn an SSA alias into renewal authority.

## Runtime bounds and evidence

The evaluator stores only the active payload and uses ordered owner cleanup on
success and defined failure. Heap/work/output/control-frame limits remain those
of the reference profile. Recursive variant dispatch reaches the existing R101
guard on an ordinary test thread; stack size and frame ceilings are unchanged.
Text/Bytes reservation observations include the existing metadata charges.

[Source tests](../../tests/active_variants_owning_source.rs),
[loop tests](../../tests/active_variants_union_loop.rs) and
[combined payload tests](../../tests/text_variants_composition.rs) execute actual
source and raw KIR rejection controls. Scoped independent review and full local
regression evidence do not qualify the complete language or any target release.

[Returned match-result tests](../../tests/direct_match_join.rs) execute every
active case through a consuming match that returns an unknown owning sum. The
reference join lookup uses the same authenticated source ordinals and slot masks
as checked KIR, including nested conditionals and successive returned-owner calls.
Success and trap cleanup preserve only the active payload's release obligations.

Generic Copy binders now admit standalone consuming constructors and exhaustive
matches through unknown nested owning sum inputs and results. Each nested
occurrence retains its own authenticated selected shape and active payload.
The distinct `text-views-variants-experiment-0` profile composes this subset with
[lexical immutable Text/Bytes views](text-views.md). Source/reference tests
cover repeated unknown tags, generic record payloads, disjoint field take,
loan restoration and terminal cleanup. Module/package and default artifact gates
stay closed for this composition. Standalone source may explicitly select the
separate [native view contract](native-views.md), whose tagged product carriers,
active-only cleanup and admission limits do not grant old native or other target
authority.

Still required: generic affine binders and broader variant operations, records
containing unknown nested sums, borrowed
active refinement, explicit tag/payload replacement, uninhabited elimination,
typed recoverable results, complete native qualification and independently
versioned Wasm/package/rich ABI storage. New experimental profiles and all work
remain private.
