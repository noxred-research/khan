---
normative: true
language_profile: ground-type-context-experiment-0
date: 2026-10-15
---

# Validated ground type contexts

This compiler API establishes bounded ground type identity and capability
derivation. Source profiles retain their own admission rules: scalar programs
use the six primitives, while [data](data-types.md),
[owning records](owning-records.md), [active variants](active-variants.md),
[Text/Bytes](text-bytes.md) and [returned loans](returned-loans.md) have separate
explicit contracts. A descriptor alone enables none of those source operations.

The raw API now also validates recursive shared-family and intrinsic-outcome
descriptors. This is semantic identity/capability support, not source sharing or
executable storage. Every current executable source profile, KIR, evaluator,
backend, package and foreign route rejects a context containing any such
descriptor, including unused entries and nominal wrappers. The separately
scoped source-type metadata API below enables no executable source profile.

## Raw input and immutable validation

`type_context::RawTypeTable` contains indexed `TypeDefinition` entries.
Primitive entries identify one of the six primitive `ast::Type` cases; wrapping
a Defined reference in a Primitive entry is invalid. Records contain a nominal
identity and named fields. Tagged unions contain a nominal identity and named
variants with named payload fields. OwnedText and OwnedBytes describe unique
owned storage families. Eight intrinsic entries carry one exact payload index:
LocalShared, LocalWeak, AtomicShared, AtomicWeak, LocalUpgrade, AtomicUpgrade,
LocalUnwrap and AtomicUnwrap. Their kind fixes their outcome variants; callers
cannot supply arbitrary outcome fields. No entry supplies capability booleans.

`TypeContext::validate` validates the entire table before returning an immutable
context. References must identify entries in that table. Duplicate primitive or
singleton storage definitions, duplicate nominal identities, duplicate fields
or variants, empty unions, invalid names and out-of-range references fail.
Every declaration is checked, including unreferenced declarations.

Legacy-only descriptor roots retain the existing combined argument/body cycle
rejection and encoding. Shared-reachable roots use separate identity-key and
by-value layout DAGs plus the complete semantic graph. Nominal arguments and
intrinsic payloads form key edges; nominal fields do not. Records/union payloads
form by-value edges; handles and upgrade outcomes do not inline `T`, while an
unwrap outcome's `Extracted(T)` arm does.

Both DAGs must be acyclic. Every cyclic semantic component has a nominal
record/union anchor; anonymous self-recursive wrappers reject. The identity DAG
establishes this anchor condition because anonymous nodes have only key edges.
Thus a nominal `Node` containing `AtomicWeak[Node]` has finite descriptor layout,
while by-value self-containment and cyclic identity arguments reject.
Validation uses iterative bounded traversal and publishes no partial context.
Empty records remain valid semantic types without a target size or foreign ABI.

Contexts containing intrinsic outcomes retain one charged index of exact
local/atomic strong companions. Validation accounts for the index before
allocation; contexts without outcomes do not allocate it. Descriptor queries
reuse this index instead of scanning the complete table for every alternative.
The index grants neither requested-root authority nor a live outcome tag.

Validation snapshots the admitted descriptors. Later mutation of the caller's
raw table cannot change the validated context. Getters expose immutable data.
A type context is a descriptor certificate, not a checked program, source
witness, ownership certificate or permission to emit executable code.

## Authenticated standalone source types

`shared_source_types::compile(source, roots, &SourceTypeLimits)` accepts
immutable actual Khan source text and an explicit slice of requested type
expression strings. `SourceTypeLimits` contains the existing `source::Limits`
and `TypeContextLimits`; hard source, constructor, specialization and raw graph
caps are not raised. Root count is bounded before visiting roots. Source and
all requested roots share cumulative byte, token, metadata and work limits.
Depth, descriptor edges, instance count, per-declaration instances, SCC work
and canonical/hash work also remain bounded. Exhaustion returns no witness or
successful partial cache.

This type-only entry reuses the existing lexer, declaration inventory,
constructor catalogue and iterative canonical `TypeExpr::Application` parser.
It accepts actual `record` and single-payload `enum` declarations, including
visibility and generic binders. Imports, words, functions, bodies and operation
execution explicitly reject; module-source integration remains a separate
unimplemented gate. It does not parse a replacement declaration DSL.

For example:

```text
pub record Node generic [T] where [T Transfer T Share] {
    pub value T, back AtomicWeak[Node[T]]
}
```

Requested roots can include `Node[i64]`, `Node[Text]` or exact unary bracket
families `LocalShared[T]`, `LocalWeak[T]`, `AtomicShared[T]`, `AtomicWeak[T]`,
`LocalUpgrade[T]`, `AtomicUpgrade[T]`, `LocalUnwrap[T]` and `AtomicUnwrap[T]`.
These eight names are reserved; wrong arity, aliases, angle-bracket family
syntax and declaration/binder shadowing reject, including unused declarations.
Existing legacy `Buffer<i64>` spelling is unchanged. Unsupported Buffer payload
storage rejects at the reachable carrier adapter, not as a semantic type error.

Generic type declarations retain mandatory `where [...]`, with zero or more
whitespace-separated binder/capability pairs. `where []` is valid. Repeated
binders with distinct Copy/Numeric/Integer/Transfer/Share facts are valid;
duplicate identical pairs and unknown binders reject. Normalize implications
Integer ⇒ Numeric ⇒ Copy only. The compiler proves every declaration
application's required bounds universally, including unused declarations, then
independently checks each ground argument against its authenticated context.
Structural conjunctions and a bounded fixed point handle recursive proofs;
sample ground substitutions do not replace universal bound checking.

The complete declaration graph uses bounded iterative SCC traversal.
Intra-component nominal references require equal binder arity and direct
position-preserving `Parameter(i)` arguments, even behind family indirection.
Renamed same-ordinal binders work. Changed, nested or permuted recursive
arguments reject before specialization. Nonrecursive nesting remains bounded.
Internal i64 representative instances validate every unused declaration's
structural graph; they confer no requested-root authority.

Ground interning keys contain the authenticated declaration ordinal/origin and
ordered exact ground arguments. The compiler installs an incomplete nominal
entry before traversing fields, links recursive revisits to that exact entry
and completes each entry once. Intrinsics intern by exact family/outcome tag
and payload. The existing raw validator rejects identity/layout cycles,
unanchored anonymous cycles and invalid descriptors; it computes canonical
closure hashes and ground capabilities without a second semantic arena or
recursive hash equation. Root request order and sufficient limit choices do
not affect canonical nominal hashes.

`SourceTypes` has private immutable fields. It retains actual source bytes,
their SHA-256 identity, rederived parsed declaration origins (names, ordinal
order, spans, binders and public fields), the sealed `TypeContext` and
context-authenticated requested root `TypeId`s. Its constructors accept no raw
table, caller catalogue, digest, foreign TypeId or approval boolean.
`declaration_origins(root)` authenticates both context and requested-root
membership. Cloning or mutating a copied declaration grants no source witness.
This metadata witness is deliberately not `CheckedProgram`, `SourceWitness`,
an owner/loan certificate or any execution/FFI permission.

On native builds, `SourceTypes::carrier(root, AdapterLimits)` authenticates a
requested root and invokes the existing `shared_payload_adapter::adapt`.
`SourceTypes::carriers(roots, AdapterLimits)` authenticates every selected root
and invokes `adapt_many` for one common arena over their reachable union.
Both return real owned-payload carrier schemas, not layout/backend approval.
The batch preserves requested order and repeated-root identity, so independently
requested nominal payload and envelope roots can compose actual strong/weak
edges. Separate calls remain generative and reject nominal mixing.
Scalar/Text/Bytes identities remain canonical; single-root primitive adaptation
does not allocate a result vector.

Batch root count has a hard ceiling of 4096. Root indices, output handles,
authorization work and graph metadata consume the supplied admission budgets
before allocation or publication, including repeated roots. Requested-root
membership charges its complete worst-case scan against cumulative work; it
does not hide a requested-by-available product outside the limits. Reachable
Buffer storage, including semantic arguments and inactive arms, rejects the
whole batch. Unrelated Buffer descriptors remain irrelevant. Empty batches
return an empty vector without graph allocation. Exhaustion returns no partial
result and changes neither the witness nor prior carriers. Existing source and
context defaults are unchanged.

The source-type compiler and metadata witness remain available on wasm; only
real carrier adaptation is native-only. This common-arena boundary grants no
source execution, erased native ABI, profile, backend or foreign authority.


## Context identity and canonical identity

A `TypeId` carries private context identity and a table-local position. IDs are
created by a validated context, and queries reject IDs from another context.
Cloning a context preserves its identity; independently validating equivalent
tables creates separate identities. Consuming and reverifying raw KIR creates
a fresh context even when the resulting program is semantically equivalent.

Canonical type hashes serve a separate purpose. Their versioned encoding frames
counts and UTF-8 byte lengths, explicit kind and primitive tags, nominal source
labels, declaration names, ordered arguments, field names and variant payloads.
References contribute validated child hashes. Table positions and private
context identity never enter persistent type identity. Equivalent reordered
tables have equal type hashes; different nominal declarations remain different
even when their fields have identical shapes. Applied source constructors use
that same ground-type v1 encoding: exact original defining-unit digest,
declaration name, ordered ground argument hashes and substituted fields.
Phantom arguments participate even when fields do not mention them. Ground
interning reuses one descriptor per defining constructor/argument tuple within
a compilation. Application handles never become persistent type identity.

A nominal source digest supplied in a raw table is an identity label. It proves
neither possession of source bytes nor authorized module/package origin.
Standalone data compilation derives the label from actual source bytes. Data
module/package elaboration derives it from the authorized graph and preserves
original constructor witnesses, separately validating each ground instance. Hash equality is not an
authorization check or a proof that executable source has been validated.

Shared-reachable roots instead use `khan.shared-descriptor.v1` closure hashes.
Versioned canonical keys bind nominal origin/declaration/ordered argument keys,
or a fixed intrinsic tag and payload key. Encode the root key and its reachable
definition closure in canonical-key order, with length-delimited keyed edges,
ordered fields/variants and intrinsic ownership/destruction contract identities.
No table position or recursively defined node hash enters this encoding.
Changing a reachable recursive field changes the hash; reordering entries or
adding unrelated types does not. Roots without shared reachability retain their
exact legacy hash even in a mixed context. These intrinsic contract labels do
not assign a native, Wasm, host or foreign storage representation.

## Derived capabilities

The current capability result contains Copy, Transfer, Share, Numeric and
Integer. These are properties of the validated descriptor, independent of
printing, equality, host authority and ABI admission.

| Type family | Copy | Transfer | Share | Numeric / Integer |
| --- | --- | --- | --- | --- |
| Integer primitives | yes | yes | yes | yes / yes |
| Floating primitives | yes | yes | yes | yes / no |
| Bool | yes | yes | yes | no / no |
| BufferI64, OwnedText, OwnedBytes | no | yes | yes | no / no |
| Records and tagged unions | all fields/payloads must satisfy the property | all fields/payloads | all fields/payloads | no / no |
| Local shared/weak handles and local upgrade/unwrap outcomes | no | no | no | no / no |
| Atomic shared/weak handles and atomic upgrade/unwrap outcomes | no | Transfer(T) and Share(T) | Transfer(T) and Share(T) | no / no |

An empty record has no owning fields and is Copy, Transfer and Share.
An owner nested in any field or possible variant makes the enclosing type
non-Copy. Numeric and Integer never follow from aggregate field properties.
Share does not permit mutation, aliasing an exclusive loan, forgetting cleanup
or accessing a runtime allocation. Recursive capabilities use a greatest fixed
point: begin the structural bits at true, apply intrinsic exclusions and
structural meets, then propagate removals through a reverse-dependency worklist.
Copy falls at every handle/outcome. Custom destructor domains, regions and
borrowed-view descriptors remain unsupported by this raw component.

## Current compiler integration

Every `kir::VerifiedProgram` retains the immutable context validated from its raw
program's type table. `CheckedProgram::type_context()` delegates to that same sealed
context. Cloning a checked program or lowering its existing certificate keeps
the context identity. Changing a raw table requires consuming and reverifying
the program; it cannot replace an existing checked context.

`TypeDefinition::is_shared_descriptor` classifies the eight intrinsic forms;
`TypeContext::has_shared_descriptors` caches whether any appears in the table.
These are admission checks, not permissions. Existing ownership/projection/layout
helpers return `UnsupportedSharedStorage` for shared-reachable roots rather than
fabricating buffer leaves, following payloads indefinitely or assigning storage.
Source witnesses independently reparse authentic source and continue rejecting
injected shared descriptors even when supplied nominal digests match.

Source and KIR parameter-mode checks derive Copy from the actual context. Generic
ground bounds use those properties, while primitive numeric classification
retains its exhaustive definition. Resource projection derives the existing buffer's
Transfer/Share properties from the verified context before constructing the
actual ownership-verifier input. Buffer operations still project only buffers;
this change introduces no untracked aggregate resource operation.

Scalar equality, printing and scalar JIT entry admission retain positive
primitive whitelists. Being Copy cannot grant those operations. Incremental
encoding uses explicit stable primitive tags in place of enum discriminant
casts, preserving the existing six-type byte encoding. `primitive_tag` is
fallible for Defined references. General nominal artifact encoding and cache
invalidation remain required; JIT data candidates are rejected meanwhile.

### Source-bound ownership case contracts

`OwnershipAlternatives` is a sealed descriptor contract for selected primitive,
record or sum ownership cases. `affine_ownership_alternatives` reuses bounded
guarded derivation and existing product summaries. Nested sum choices retain
separate selected products; record roots have no invented root variant count.
`UnionOwnershipShape` remains restricted to real sum roots.

Selected shapes cache leaf, depth, work, retained metadata and selected node/edge
summaries. Alternative contracts cache their conservative derivation metadata/work
cost. Accounting data does not alter semantic equality or hashing. Bounded queries
consume the caller's remaining allowance before allocation and publish no partial
alternatives.

`UnionOwnershipShape::payload_type` describes a named single payload in constant
work, including intrinsic tags with several nested ownership selections. It
does not scan all descriptors/cases or clone a shape merely to read its type.
Actual active-tag, initialization and permission checks remain kernel duties.

The separate non-executable source-bound proof uses these contracts for ordinary
sum/record inputs, construction, sharing and extraction. Dedicated function input
and synchronous call contracts also retain intrinsic cases. They borrow the
already charged alternatives, bind exact typed KIR bodies within the verification
invocation and publish only after every body verifies. Generic intrinsic
construction/input/call guards and every executable profile gate remain closed.
Read-only input and raw-IR inspection cannot mint a source verification token.
See [shared ownership](shared-ownership.md) for mutable postconditions, region-zero
owner admission, returned loans and the exact supported boundary.

`TypeContext::shared_payload_projection` derives a sealed read-only
`SharedPayloadProjection` for exact strong-handle immutable storage. Its
`handle()` remains one affine obligation; `payload()` retains bounded selected
storage alternatives, not owning allocations. Weak, Copy and outer-variant
payloads reject. Exact invocation-bound payload identity prevents foreign
context substitution. The private source cache shares previously charged
contracts rather than deriving payload metadata at every projection, and never
promotes an opaque payload into general requested-root authority. Actual loans
require the private source-bound kernel operation; this query alone grants no
access, lifetime, runtime or executable authority.

`OwnershipShape::replace_record_field` consumes an exact old `CheckedRecordPath`
and returns a sealed `RecordFieldUpdate`. The nonempty path traverses records only;
the replacement must have the same exact context-bound nominal field root.
Only selected ancestors rebuild, using cached child summaries and precharged
vectors. Unchanged siblings retain their selections. Existing depth, leaf,
selected node/edge, work and metadata ceilings still apply.

`InitializedPaths::rebase_after_field_install` accepts only that receipt and facts
bound to its exact old shape. It removes facts below the installed prefix, marks
only that subtree initialized, and preserves every unrelated sparse exception.
Both presence and initialization trees use the same relationship. Old
`with_subtree` paths remain strict; neither helper authenticates a live incoming
owner, its tag or mutation permission.


## Limits and remaining work

The validation API bounds type nodes, references, retained descriptor metadata
and validation work, including graph traversal and canonicalization. Invalid
limits and budget exhaustion return errors before a context is exposed.
These logical limits are not a process-memory or elapsed-time sandbox.

Defaults are 4,096 types, 65,536 reference edges, 1 MiB of metadata and
1,000,000 work units. Hard ceilings are 65,536 types, 1,048,576 edges,
16 MiB of metadata and 16,000,000 work units. Type, metadata and work limits
must be positive; a zero-edge limit can validate a table without references.
Names must be nonempty and contain no Unicode control character. They are raw
descriptor labels; their validation does not establish source-name resolution.

Key bytes, graph headers/edges, sorting comparisons, closure hashing and every
fixed-point variant visit are charged before their corresponding work or
allocation. Validation sorts borrowed names or indices with a stable, iterative,
fallible merge sort; descriptor/field/variant source order never changes.
One precharged Copy scratch buffer serves each sort. Initialization, merge
passes and any final copy consume work before copying. Each actual comparison,
including duplicate inspection, charges the larger complete key width before
comparison; one work unit covers one compared byte pair. No B-tree fanout or
unbounded standard-sort callback is part of admission. Shared canonical order
also supplies duplicate detection, avoiding a second ordered-set pass.
Constructor metadata queries inspect their reachable type and grant no source
certificate. Whole-table source admission remains separate; repeated scalar
grounding does not rescan the entire table. Raw witness inventories reject more
than 65,536 entries before scanning; generic witness scans debit the frontend
work allowance without pretending they retain metadata.

Inference now carries exact ground types and flexible/rigid constraints, retaining
finite masks only for primitive overloads. Source constructor application terms
are universally checked and deeply grounded before this context certifies the
executable table. Recursive source constructor specialization, source Shared/Weak
operations, authentic family origins, real shared payload storage/glue,
capability-safe task publication, arenas, custom destructor domains and the
remaining backend/foreign adapters still need implementation and qualification.
Existing data/text/variant/returned-loan subsets retain their own documented
boundaries. Raw descriptor validation and local tests qualify no whole language
feature, target environment or P003 task.
