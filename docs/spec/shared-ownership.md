---
normative: false
status: proposed-design
date: 2026-10-15
---

# Shared ownership — proposed local and atomic contract

The maintainer selected **both** local and atomic sharing families, each with a weak counterpart. The private opt-in `shared-ownership-experiment-0` connects original source checking to real reference execution, experimental standalone native LLVM/MLIR execution, recoverable checked ORC execution and exact private source packages on the admitted x86-64 Linux target. The separate selected Wasm32 Local/Atomic targets also compile original standalone and locked-package source through the private runtime and loader in section 11.5. Section 1.8 describes the implemented source boundary and its limits. Source cross-thread publication and broader target qualification remain open. Section 11.3 describes the implemented private joint-case lifetime proof, not independent language approval. The separate `SourceTypes` and `SharedAffineProgram` components remain metadata/proof APIs without executable conversion. This proposed document does not accept an ADR or qualify a public language.

Accountable roles: ownership/semantics lead for permissions and exported contracts; runtime/standard-library lead for counts, cleanup and allocation; concurrency lead for ordering and target mappings. Independent reviewers must not treat authors' assumptions or passing sequential tests as concurrency evidence.

## 1. Basis and current implementation boundary

The governing proposed records are ADR-K004, ADR-K005, ADR-K006 and PLAN-P003 in the separate private design repository. K004 requires affine permission checking and exported Transfer/Share contracts; K005 requires distinct local/atomic families, weak handles, defined overflow and honest leak boundaries; K006 requires ordering, supported scopes, defined traps and independently scoped arguments. P003-T01/T02/T03/T04/T06 separate ownership checking, destruction, concurrency, ordering and review. This draft does not complete those tasks or accept any ADR.

Current evidence, not future-feature admission:

- [Ownership core](ownership-core.md) verifies unique resource owners, shared/exclusive **loans**, initialization, regions and abstract job leases. `Shared` interface mode means a caller-owned immutable loan, not a reference-counted owner. Abstract `Spawn` does not implement source CPU tasks.
- `src/type_context.rs::TypeDefinition` includes all four shared/weak families and four intrinsic affine outcomes. Its bounded raw validator separates identity/layout graphs, admits anchored recursive semantic graphs, computes canonical closure hashes and derives capabilities by a greatest fixed point. `TypeId` remains context-authenticated. Legacy storage/ownership helpers and public raw executable routes reject shared contexts. Private original-source admission uses exact affine contracts; descriptor-only shapes never authorize execution.
- `src/type_context.rs::Capabilities` explicitly states that Share never grants mutation. Owned Text/Bytes and `Buffer<i64>` derive non-Copy, Transfer and Share in the raw context. Those bits do not make evaluator `Rc`/`RefCell` state transferable. Buffer payload admission separately requires the actual owned vector carrier or validated compiled heap-token path described below. Abstract ownership-verifier element capabilities remain a separate limited input contract.
- Canonical AST binders retain normalized fixed-size capability sets. Legacy executable profiles keep their existing single-bound rules. The new private source profile permits empty and conjunctive Copy/Numeric/Integer/Transfer/Share bounds, checks every template before specialization and uses rigid symbolic ownership obligations through the existing permission kernel. It does not prove arbitrary generic payload access from a representative scalar or Buffer.
- `src/eval.rs` uses private `Rc`/`Arc` storage and source certificates for synchronous owners/views. `OwnerRecordHandle` explicitly says cloning an internal handle creates no source owner. `cleanup_owned` retires actual ownership events without growing cleanup containers; `drain_record` tears down initialized record fields in reverse order without recursive host-stack growth. Those private aliases are not this runtime contract.
- [Resources](resources.md) currently chooses lexical reverse-declaration cleanup, reverse owned-parameter cleanup and transfer of escaping owners before cleanup. The interpreter propagates ordinary diagnostics through cleanup. [Compiled buffers](buffer-backends.md) instead use opaque generation-checked tokens. `runtime/native.rs::khan_fail` performs terminal cleanup and terminates; legacy Wasm wrappers poison/dispose their tables. These older routes do not independently grant shared ownership. The selected private Wasm route in section 11.5 links the counted runtime and uses checked finish plus whole-instance poisoning on uncertainty. No source concurrent runtime follows from either route.
- The separate [returned-loan experiment](returned-loans.md) retains its exact profile and supported targets. The private sharing profile adds immutable input-relative `payload` paths on its separately admitted routes; it does not widen older target or package identities.
- [Typed host shared runtime](shared-runtime.md) supplies the real Local/Atomic strong/weak lifecycle and closed owned-payload carriers reused by section 1.8. Host carrier transfer tests remain separate from source cross-thread or compiled-target qualification.

Only authenticated original-source compilation grants the private execution routes in sections 1.8 and 11.5. Raw proof objects alone grant no execution. Every other target or host boundary requires its own complete admission contract and qualification.

### 1.1 Source-type-bound affine KIR proof

`kir::verify_shared_affine(&SourceTypes, &[TypeId], Program, &kir::VerificationLimits)` is a separate non-executable entry. It authenticates each selected root against the witness's requested roots and requires the complete raw KIR type table to equal that witness's context. A selected record authorizes its by-value field types; a handle does not authorize its payload type. The verifier checks the actual typed SSA, CFG, signatures, modes, field indices, joins and returns, then projects obligations through the existing resource projector and ownership kernel. `SourceTypes` alone supplies no ownership approval.

The immutable `SharedAffineProgram` binds the checked IR to the original source-type context, selected roots and source-type digest. `ownership(name)` exposes the checked kernel obligations for inspection. It is not `kir::VerifiedProgram` or `resources::VerifiedResources`, has no executable conversion, and authenticates neither function source nor effect declarations or export eligibility. Raw `Type::Defined` integers have no independent provenance: they are interpreted only in the supplied source context. A foreign integer numerically equal to a valid local index is not distinguishable; foreign `TypeId` roots and mismatched tables reject.

Each LocalShared, LocalWeak, AtomicShared and AtomicWeak descriptor contributes exactly one non-Copy affine leaf. Empty or dead weak handles have the same obligation; this proof does not inspect runtime liveness or counts. Exact family, payload and context identities remain distinct. Payload graphs may recurse, but ownership expansion, record paths and handle-binding borrows stop at the handle. Bounded records and ordinary sums preserve their selected ownership cases; dedicated intrinsic outcomes have the scoped support below.

The supported structural transitions are existing explicit moves,
drop/conditional drop, handle-binding borrows and view endings/transfers, record
construction and field transitions, CFG joins and owned or supported
input-relative binding returns. Ordinary kernel rules reject duplicate owners,
stale/moved values, borrowed drops, incomplete records, wrong field types and
inconsistent joins. A record-field path may reach a handle binding, never cross
it into payload storage.

Eight dedicated KIR/kernel operations model affine binding transitions:
`SharedNew`, `SharedRetain`, `SharedDowngrade`, `WeakEmpty`, `WeakRetain`,
`SharedDrop`, `SharedUpgrade` and `SharedUnwrap`. Retain results receive fresh token identities, while read-only
operands keep their binding identities and loan controls. Downgrade requires the
matching local/atomic weak family and exact invocation-bound payload identity.
Empty weak still contributes one affine obligation. These transitions assume
the corresponding runtime primitive contracts; the verifier does not establish
numeric reference counts, control-block identity, hidden payload destruction,
overflow failure behavior or atomic orderings.

Read-only count operands accept owned bindings, direct `In` interfaces and
authentic shared binding views. Direct `InOut` interfaces and exclusive views
reject unless explicitly reborrowed as shared. Access checks the selected
initialized field, not unrelated missing siblings, and preserves existing loans.
Operand resolution borrows cached view paths and shape handles without removing
liveness, initialized-path or read-authority checks.
New read-only results inherit the source binding region rather than promoting
scoped storage. Explicit shared drop requires an initialized, unloaned, unleased
owned handle. Borrowed results keep their existing explicit relationship contract;
new count outputs are owned and still require explicit return moves.

`SharedNew` accepts only the exact local/atomic strong descriptor for its payload.
An affine input must be a complete initialized movable owner, without live loans
or leases; success consumes that owner and creates one fresh opaque strong token.
The payload requires its own selected-root or authenticated by-value authority:
selecting the handle alone does not authorize payload access or construction. Copy inputs
use the existing `Copy` parameter mode, require no fictitious resource token and
remain reusable. The kernel separately checks the source region, including
zero-leaf affine aggregate roots, and never promotes an arena owner. Every
fallible creation transition stages owner, alternative and cursor changes.
Kernel retirement of payload obligations means transfer under the primitive
contract, not proof of hidden runtime storage, allocation success or destruction.
Creation's generalized payload contract is specified in section 1.3.

`SharedUpgrade` preserves its authentic read-only weak input and produces guarded
Present/Absent owner states. `SharedUnwrap` consumes an initialized movable strong
input and produces guarded Extracted/StillShared states. Failure preserves the
exact incoming strong leaf identity, rather than dropping and retaining it.
Actual tag switches and payload elimination authenticate each generated arm;
empty Absent is an affine aggregate that must be dropped, not omitted. Copy
extraction creates no fictitious payload owner. All alternatives inherit the
input region and publish only after every candidate and quota check succeeds.

These states conservatively enumerate runtime-permitted primitive outcomes.
They do not correlate outcomes with numeric counts or hidden control-block
aliases. Two proof alternatives need not both be reachable for one concrete
runtime count state. Generic intrinsic constructors and generic input/call routes
remain closed. Dedicated source function contracts use section 1.4, and immutable
payload projections use section 1.5. Foreign calls still reject. Unused
well-formed outcome descriptors are metadata, not constructor, tag or executable
authority. No partial certificate or executable conversion is published.

Caller limits clamp to existing hard KIR/context/shape bounds. Requested-root closure, retained shape handles, shape derivation work, descriptor validation, SSA/CFG checks, resource projection and kernel verification retain bounded accounting. Exhausted descriptors, metadata, nodes, edges, leaves or work reject. [Behavior regressions](../../tests/shared_affine_kir.rs) use real source declarations and typed KIR with independent expected obligations, including recursive weak back-edges and lawful/invalid branches.

The affine-origin metadata precharge includes the full retained selected-root
list, including repeated roots, before certificate allocation. Shape traversal
marks descriptors when enqueued, so repeated by-value fields cannot create an
edge-sized duplicate frontier. Scratch stays bounded by distinct descriptors;
every field edge still contributes to the existing edge limit.
Resource shape-table accounting charges retained keys and shape handles at their
actual host sizes rather than assuming a fixed struct layout. Dedicated count
operations charge projected metadata and work before operation publication.
Selected outcome contracts share one metadata/work allowance across derivations.
The bounded derivation receives the remaining allowance before allocation and
caches its conservative metadata/work cost for later authority and cursor charges.

Every legacy executable KIR/resource/effect entry retains its shared-context rejection, including unused descriptors. The private original-source route in section 1.8 is separate: it does not convert `SharedAffineProgram`, expose a raw witness constructor or grant compiled-target/package authority. This proof does not complete the shared-ownership plan or any ADR.

### 1.2 Intrinsic outcome descriptor alternatives

`TypeContext::affine_union_shape(type, limits)` derives bounded descriptor
alternatives for ordinary sums and the four intrinsic outcomes. Upgrade has
`Present(strong)` at tag 0 and empty `Absent` at tag 1. Unwrap has
`Extracted(payload)` at tag 0 and `StillShared(strong)` at tag 1. Each alternative
contains only its active arm's owned leaves. By-value nested sums and outcomes
retain separate alternatives; handle leaves stop payload expansion. These are
possible descriptor selections, not evidence of an actual runtime tag or count.

`affine_variant_payload_type` describes a single-payload arm. It rejects empty
Absent, invalid tags and missing matching strong descriptors. The query uses the
same context's exact payload and LocalShared/AtomicShared identity. It does not
synthesize a TypeId or authorize a semantically similar descriptor from another
invocation. Raw outcome-only contexts remain valid metadata, but this shape query
requires their real matching strong descriptor.

Standalone source-type compilation interns that companion through its existing
family cache when it encounters Upgrade or Unwrap. Companions share descriptor,
edge, work, depth and metadata allowances; they are not additional requested
roots. Explicitly requesting the same strong family reuses the descriptor.
Requested-root authentication never follows an opaque handle payload edge.
A selected Upgrade authorizes its by-value strong arm identity, not T; a selected
Unwrap authorizes T and the strong arm. These descriptive identities do not
authorize a generic intrinsic constructor or a caller-chosen active tag.

`requires_shared_outcome_operations()` marks a selected shape that contains an
intrinsic outcome by value, including an empty active arm. Opaque handles do not
inherit that requirement from their payload. Generic allocation, packing,
call-result and typed-input boundaries still reject those shapes. Dedicated
producers use private authenticated allocation/transfer mechanics without
removing these guards. Ordinary union constructors cannot mint Upgrade/Unwrap
authority from a descriptor selection. Legacy shape queries and every executable
shared-context gate remain closed.

Dedicated producers bind alternatives to actual guarded owner states under their
runtime primitive assumptions. Failed unwrap returns the same strong obligation;
successful extraction creates the exact selected payload obligations. The
descriptor query alone provides neither transition. Source execution, payload
borrowing, region-parametric calls, executable KIR, target glue, backend
qualification and atomic count correctness remain separate required work.


### 1.3 Generalized guarded payload contracts

`OwnershipAlternatives` describes selected ownership cases for an authenticated
root without claiming that a record has a root tag. Ordinary root sums retain
genuine `UnionOwnershipShape` contracts. Record cases preserve each nested sum's
selection and active leaves; inactive owners are never flattened into one record.
Type-context queries and cached costs are descriptive, not live-tag authority.

Source-bound inputs enumerate all selected ordinary sum and record cases under
their actual Take/In/InOut permission. Copy values have no resource input;
selected non-Copy zero-leaf cases still have aggregate obligations.
`PackProducts` constructs only cases compatible with actual incoming owner
fields, preserving their identities and region. Copy-only differences may retain
several compatible cases. Matching must not hide permission, alias, lifetime or
quota errors. Every candidate and cursor change stages before publication.

Shared creation checks the complete incoming owner against the authenticated
payload alternatives. Unwrap can produce each actual ordinary nested selection;
static payload typing does not choose one ownership case when a tag has several.
Declaration-only record paths stop at sum and handle boundaries; the kernel
checks actual selection, initialization and access authority before extraction.
Source projection borrows the already charged contracts, while legacy executable
paths retain their single-shape cache.

Whole-field replacement and reinitialization now accept an actual complete
incoming owner with the same invocation-bound nominal field type and a different
nested selected case. Paths traverse records only; they never cross a sum payload
or opaque handle. The kernel installs the actual incoming shape and allocation
identities, retires replaced leaves only after validation, and preserves unrelated
holes, sibling selections and disjoint views or leases. Zero-leaf affine fields
retain presence, initialization and root-lifetime obligations.

Sealed `RecordFieldUpdate` receipts relate the exact old checked path to its new
shape. Both presence and initialization rebase through that receipt; ordinary
`with_subtree` remains strict. Cached summaries bound ancestor rebuilding without
enumerating sibling leaf paths. Affected ancestor views refresh, and nested case
changes invalidate revisions even when the root record has no active variant.
Permission, alias, region, quota and event failures roll back before publication.
Take and InOut inputs may install a new case; In inputs cannot mutate.

Generic kernel construction/input/call routes remain closed to by-value
intrinsic outcomes. Dedicated source function contracts below admit authenticated
inputs and synchronous calls without opening those generic constructors.
Executable source sharing remains closed. Opaque handles whose payload metadata
mentions outcomes do not expose those outcomes by value. Source-only returned
payload loans use the separate proof boundary in section 1.6.

### 1.4 Source-bound modular function contracts

`SourceAffineInput` and sealed `SourceAffineCall` retain every authenticated case
and actual Take/In/InOut mode, including intrinsic empty arms and non-Copy
zero-leaf aggregates. The private verification entry binds the exact immutable
typed KIR Program, Function, source type authority and lowered ownership body.
Every function body must verify before any whole-program proof is published.
Direct and mutual recursion require grounded joint-case closure; an unresolved
cycle cannot invent owned-result authority from its declared signature alone.
This proves neither termination nor original function-source provenance.

Calls preserve complete joint input, owned-result, mutable-poststate and returned
loan cases through the bounded closure described in section 11.3. Each mutable
input returns complete initialized same-nominal storage. The caller substitutes
actual lifetimes and selected shapes into those tuples without independently
choosing coordinates or sampling an arm. Returned loans retain their exact input
ordinal, authenticated tagged path, permission and actual caller region.
Section 1.6 extends these source-only relationships across immutable strong
payload boundaries. Caller result identities remain abstract fresh roots,
not promises to equal callee-internal input identities.

Source-authenticated calls no longer require every owning argument root to be
in region zero. Their body proof, safety constraints and exact transfer tuples
must preserve each actual lexical lifetime, including readonly inputs.
Raw ownership call boundaries retain their region-zero restriction. Neither
relabeling a fresh result nor conservative input-dependency inspection can
substitute for the authenticated proof.

Mutable calls refresh actual subtree topology, ancestor views and revision facts
while preserving disjoint siblings, holes, views and job leases. Aliases,
permissions, regions, returned views and every result candidate stage before
publication. Source-only CFG joins retain complete predecessor cases, including
different caller storage identities. Repeated callsites may renew only their
own retiring target obligations. Numeric revisions coalesce only when no live
tag receipt observes them and the existing work allowance excludes overflow.
Any live receipt, lifetime or exhaustion distinction survives subsequent case
retirement and cursor comparisons. Generic raw join behavior remains unchanged.

Read-only proof inspection exposes descriptive inputs and raw ownership IR,
never an executable certificate. All five public raw verifier routes reject a
cloned authentic source call, including unreachable operations. Checked JIT
metadata and incremental encoding explicitly refuse the new input/call contracts.
Foreign calls, boolean variant tests and executable sharing remain closed;
no effect, export, runtime or backend authority follows. Immutable payload
projections and returned relationships use the separate proof boundaries below.

### 1.5 Authenticated immutable payload projection proof

The non-executable `SharedPayloadBorrow` KIR instruction derives a sealed
`SharedPayloadProjection` from the exact authenticated LocalShared or
AtomicShared input descriptor. Its output has the exact payload type and
immutable permission. Weak, Copy and outer-variant payload projections reject.
Non-Copy records preserve every authenticated nested selected alternative,
including zero-resource selected cases. Nominal payload types must themselves
be requested authenticated roots or authorized by-value fields; an opaque
handle never adds general owning authority for its payload type.

The kernel separates immutable payload shape/path provenance from the originating
strong handle's root and structural path. Every projection pins that exact
strong obligation. It creates no payload owner, allocation identity, retain or
destruction obligation. Immutable initialization follows the live initialized
strong-storage contract, not fictitious owning payload leaves. Distinct handles
may alias hidden storage; separate handle identities grant no mutable or async
disjointness authority.

Actual immutable access, record-only descendants, Copy field reads, octet and
Buffer reads, retained reborrow/move/end and lexical subviews are checked.
Nested strong payload projections preserve every originating pin and parent.
The originating handle cannot move, drop, unwrap, be replaced or leave as an
owner while a view or descendant lives. A parent cannot end before its children.
Retain and downgrade through an actual shared binding remain legal shared
reads; an InOut binding still needs an explicit immutable reborrow for count
operations. Releasing an unrelated retained token does not end or reparent a view.

Projection regions follow the actual owner and parent regions. CFG transport,
hidden controls and joins retain exact payload provenance and selected cases.
All cases and metadata stage under existing work, path, loan and storage limits;
failure publishes no partial alternative. Public raw verifier/cursor routes
reject even an authentic cloned projection operation before reachability.

No mutable payload access, owner extraction, owning cleanup, job capture or
generic raw call accepts these views. Source-only readonly calls and returned
relationships use section 1.6. This proof component alone does not admit the
parser, generic/module contracts, evaluator, compiled backends or packages.
Section 1.8 supplies separate original-source authority for its private routes,
including the selected Wasm targets in section 11.5. Constant evaluation,
legacy Wasm, raw executable replay and public ABI exposure remain closed.
The projection proof alone establishes neither executable payload storage nor
count correctness or whole-language qualification.

### 1.6 Source-bound returned payload loans and readonly forwarding

`SourceLoanProjection` binds the exact authenticated input and target type
contracts to an ordered tagged path. Record-field and strong-payload steps
retain their distinct typed descriptors; no integer sentinel or flattened owner
path substitutes for a payload boundary. Every intermediate nominal type needs
existing source authority. Weak, Copy and outer-variant retained targets reject.
Bounded validation and retained metadata are charged before descriptor allocation.

Dedicated source call contracts resolve every returned view against each actual
caller poststate. An immutable payload view may supply an ordinary readonly
argument; empty and record-only result relationships preserve its existing
payload chain. Multiple nested strong boundaries preserve every original pin,
selected shape, parent control and actual region. Such views cannot supply Take
or InOut arguments, owner results, jobs or mutable payload authority. The existing
region-zero requirement applies to their underlying owning roots.

`ReturnSourceBorrowedResults` proves actual body provenance against the annotated
original borrowed input ordinal, including Copy parameter gaps. Original input
root identity survives SSA rebinding across CFG edges. A same-typed alternate
input, callee-local owner, retained replacement or upgraded local token cannot
stand in for that root. Body permission, exact payload chain, selected shape,
owner footprint and region must match before atomic result publication.

Source exits publish canonical `SourceReturnedBorrow` facts through
`ExitSummary.source_returned_borrows`. These expose the input ordinal, tagged
projection, immutable permission, actual region, originating owner ordinal/path
and payload chain. Ordinary generic exits retain their existing separate
`returned_borrows` contract; source facts are not duplicated into both vectors.

Actual source state, view, path, CFG and exit-summary copies spend the existing
entry, byte and work allowances before allocation. Shared ledger windows combine
direct cursor debits with nested copy debits; failed attempts settle performed
work without publishing states, events or proof. Copy limits also cover direct
source verification, not just speculative cursor operations. Singleton and final
Cartesian candidates move rather than repeatedly copying growing result prefixes;
unchanged sibling paths move at commit. Existing hard ceilings remain unchanged.

Authentic cloned source call and exit operations remain inadmissible through
public raw ownership routes. Those source-bound proof components alone grant
no execution. Sections 1.8 and 11.5 add separately authenticated source
compilation and private execution, not whole-language qualification.

### 1.7 Conservative lifetime dependencies of owned source results

Source-bound resource lowering emits one sealed `ReturnSourceOwnedResults` batch
for every owned result at a return. Its contract binds exact declared output
ordinals, actual owner places and authenticated ownership alternatives. Copy and
borrowed results do not enter that batch. The source projector validates the
complete inventory against the actual function before the kernel validates each
selected case and atomically transfers its owners. Existing initialization,
loan, job, region and move checks remain required. Mixed borrowed and owned
exits must satisfy both contracts before whole-program proof publication.

`ExitSummary.source_owned_results` exposes canonical read-only
`SourceOwnedResult` facts: `result_ordinal()`, `result()`, `shape()`, `region()` and
`input_dependencies()`. Dependencies are sorted unique original source input
ordinals, including Copy parameter gaps. They conservatively bound input storage
lifetimes that may constrain an owned result; they are not alias identities,
reference counts, exact callee-result correlations or executable certificates.
Actual selected shapes and concrete regions remain separate facts.

Original owning inputs seed their own ordinal. Moves, retains, downgrade,
upgrade/unwrap outcomes, construction from affine payloads, aggregate field
transitions, consuming Text/Bytes conversion and CFG rebinding preserve the
relevant bounds. Empty affine arms retain root dependencies even without owning
leaves. Copied scalar payloads and independently fresh storage add no input
dependency. Current shape-wide modular calls conservatively union every actual
argument dependency into owned outputs and mutable poststates, including
readonly inputs; a freshly issued token does not prove an independent lifetime.
Retained receiver and sibling dependencies remain included.

Empty and singleton dependency sets allocate no backing vector; retained larger
sets share immutable sorted storage. Nontrivial unions precharge metadata and
work. Dependencies participate in state comparison, hashing, joins and copy
accounting. Every represented exit case precharges its repeated declared-
alternative validation and matching before producing facts. Exact case
deduplication uses a bounded hash candidate index and full
state equality for every reached collision; a hash never establishes equality.
Staging bounds use the largest single-case footprint multiplied by the actual
case count, not the entire disjunction multiplied a second time. Existing
ceilings remain unchanged, and failed transactions publish no partial facts.

All public raw ownership and executable routes reject authentic cloned owned
source exit operations, including unreachable injections. Ordinary executable
Text/Bytes conversions retain their existing independent admission route.
Lexical field-view regions do not relabel the underlying owning root. The
region-zero owning-root call guard remains mandatory: these conservative
inspection facts do not prove symbolic body constraints, complete parametric
owned/mutable summaries or caller lifetime substitution and escape checks.
Section 1.8 separately admits original-source reference, native, checked ORC and
package routes. This metadata proof alone grants none of that execution authority.

### 1.8 Private executable source sharing

`--language-profile shared-ownership-experiment-0` selects actual original-source
compilation and reference execution on a native host with pointer-width atomics.
Both Local/Atomic strong and weak families use the existing real carriers.
Supported payloads include scalars, Text, Bytes, `Buffer<i64>`, owned records and
variants, nested strong/weak edges and regular recursive weak metadata.
Reference Buffer transfer moves the original vector allocation and capacity.
Neither family grants source cross-thread publication; reference values remain
thread-confined.

Source operations use section 3.1 syntax. Upgrade selects actual Present/Absent
count outcomes. Unwrap either extracts actual payload storage or returns the
same incoming strong obligation. Source moves and private aliases do not
retain; explicit retain alone creates another guest count obligation.
Immutable payload and field views pin the original strong owner and descendant
loan chain. Variant reads require the actual selected tag. Returned views bind
the exact original input ordinal, family, type context and tagged path.

Private source checking admits the normal typed KIR/resource pipeline only
after exact source/type agreement, independent effects and kernel permission
checks. Public raw AST/checker/KIR/effect routes reject even scalar-only bodies
marked with this profile. Generic templates retain rigid declaration/binder
identity, declared capability conjunctions and original input-relative results.
Unused templates and declarations are checked, including substituted by-value
cycles. Phantom parameters and handle indirection do not create layout edges.

The evaluator preflights carrier/control storage, conversion metadata and
extraction shells before destructive moves. Opaque `Value::Shared` and
`Value::Owned` host observations bind the original context; cloning them aliases
one tombstoned obligation without retaining it. A successful host import moves
that obligation. Repeated, moved or foreign-context import rejects.

Imported strong graphs acquire bounded invocation-local leases over real
allocation identities. Weak edges do not retain payload storage; successful
weak-only upgrade acquires a strong graph lease before publication. Distinct
overlapping imported roots may conservatively double-charge. Related extracted
owners may conservatively keep leases alive. Nested Copy aggregate fields are
preflighted through the existing bounded Copy import before the affine move;
their heap storage cannot escape the new invocation's budget.

Experimental standalone native LLVM/AOT and pinned MLIR execution admit this
profile on `x86_64-unknown-linux-gnu`. They share generated target layouts,
active-arm glue and the private runtime described in section 11.4. Ordinary
Buffer values retain their existing heap semantics. Shared Buffer payloads
carry that same generation-checked token without copying or rekeying data.

The separate [checked ORC route](checked-jit.md) reuses the counted kernel through
recoverable invocation-local heap hooks. Internal source functions support the
same closed payload families, guarded outcomes and borrowed paths; external
entries accept and return only scalars. Errors remain sticky, cleanup drains
before code release, and a later invocation of the same handle starts fresh.
No fatal standalone wrapper or reference/AOT fallback handles a JIT failure.

[Private source packages](packages.md#private-source-sharing-packages) require
exact manifest schema7, the sharing profile in every dependency and lock8.
Canonical identities bind original captured source, nominal/visibility and
generic contracts, effects, typed KIR, joint lifetimes and physical target ABI.
Reference, standalone native LLVM/MLIR, checked ORC preparation and each selected
Wasm target have distinct identities. Package root visibility still controls
selectable entries.

`wasm32-local-shared-v1` and `wasm32-atomic-shared-v1` compile original standalone
and locked-package source into a real Rust+LLVM module and schema-8 sidecar.
Section 11.5 records their exact memory, runtime, scalar-entry and host contracts.
Internal functions retain the complete supported payload and returned-loan
closure; only scalars cross the external boundary.

Legacy `wasm32-web`, constant evaluation, public C ABI, source CPU tasks/channels
and older package schemas reject this profile. Older returned-loan hashes and
Wasm schemas 1–7 require their exact old profiles and meanings. No compatibility
shim or automatic fallback grants sharing.

Source-authenticated calls now use complete joint input/result/poststate
lifetime relations, body-wide safety requirements and grounded recursive
closure. Caller substitution preserves actual lexical lifetimes and selected
payload paths. Public `SourceOwnedResult::region()` remains provisional lexical
inspection data, not substituted caller authority. Raw call boundaries retain
their region-zero restriction. Consuming Text/Bytes conversion uses a sealed
source transition preserving the original allocation, lifetime and dependencies.
Universal loop checks preserve scalar alias correlations, local/input selected
shapes and common payload facts. Header/backedge widening rechecks the complete
condition and body. An exit retains the actual condition's scalar identities,
selected shapes and payload pins; it never receives the body's replacement facts.
Differing header/backedge payload selections may conservatively enumerate the
complete layout alternatives.

Focused source execution and independent static review are recorded separately
from the full frozen integration seal. Current evidence lives under
the internal recovery-2026-10-14 record in the private design
repository, including exact failing-before and passing-after quota, metadata,
permission and source execution observations. Passing sequential atomic tests
is not concurrency qualification, independent language approval or completion
of PLAN-P003.



## 2. Names, type identity and supported payloads

Provisional concrete names:

| Strong owner | Weak handle | Execution domain |
|---|---|---|
| `LocalShared<T>` | `LocalWeak<T>` | One runtime execution thread; non-atomic counts |
| `AtomicShared<T>` | `AtomicWeak<T>` | Qualified coherent CPU memory domain; atomic counts |

**SH-01 — Separate identities.** All four are distinct nominal family constructors with one exact ground payload type. Local and atomic allocations never change representation in place. No implicit conversion, reinterpretation, alias or automatic promotion exists. A later conversion API would require its own ownership and allocation contract; it is not part of this draft.

**SH-02 — Closed payload.** Construction requires a fully initialized owned `T`, no outstanding loan/lease of that value, and no embedded stack/scoped loan or unsupported self-reference. Descriptor validation alone does not establish these facts. Partial records and borrowed-view payloads are not admitted by this initial sharing design. Sharing a heap handle does not promote an arena allocation or extend a borrowed input's lifetime.

Both families can hold a locally used payload without Transfer/Share. Atomic counting alone therefore does not imply that an `AtomicShared<T>` can cross a thread boundary. Actual admission also requires an executable payload layout, destruction implementation and supported runtime profile. Neither arbitrary ground descriptors nor today's Buffer/Text/backend coverage imply that every `T` is supported.

A proposed descriptor encodes family, exact payload identity, handle ownership kind and the tagged `payload` projection. Family identity survives substitutions, source witnesses and exported interfaces. A spelling or foreign digest is not trusted provenance. Sharing edges are indirections, not recursively inlined storage. The proposed bounded algorithm in section 2.1 admits regular recursive nominal payloads, including `Node` containing `LocalWeak[Node]` or `AtomicWeak[Node]`, without removing by-value cycle checks. This does not admit stack self-references or a cyclic-constructor operation.

### 2.1 Proposed regular recursive descriptor algorithm

The standalone metadata component and private source profile use the finite regular specialization and graph validation below. Legacy executable profiles retain their existing rejection. The private source profile adds universal declaration layout checks independently of ground specialization demand. Each executable target and package route requires the separate admission described in section 1.8.

1. **Finite instances.** Inventory authenticated declarations before expansion. Intern a ground application by declaration origin plus its ordered ground argument keys. Install an incomplete entry before visiting fields, then complete it exactly once; revisiting the same key produces an edge, not another unfolding. For a recursive declaration SCC, require equal binder arity and position-preserving arguments on every intra-SCC reference: `A[T U] -> B[T U]`, with binder names resolved by ordinal. Nested/changing/permuted arguments within that SCC reject, even behind shared indirection. Nonrecursive applications may nest within configured limits. This conservative regularity rule admits `Node[T]` containing `AtomicWeak[Node[T]]`, but rejects `Node[T]` containing `AtomicWeak[Node[Box[T]]]` without waiting for infinite expansion. Ground executable descriptors contain no binders.
2. **Three graphs.** Validate every edge index, constructor arity, field/variant name and nominal origin first. The identity-key graph contains nominal argument edges and family/outcome-to-payload key edges, but no nominal field edges; it must be acyclic so keys are finite. The layout graph contains record/variant by-value edges; shared/weak descriptors have fixed handle layout and no layout edge to their payload. Intrinsic outcomes use their exact section 3.1 variants: upgrade stores only a strong handle, while unwrap's Extracted arm stores `T` by value. Reject every layout SCC with a cycle, including self-loops. The full semantic graph retains all payload edges for capability/destructor validation. Every cyclic semantic SCC must contain an authenticated nominal record/union anchor; anonymous self-recursive family tables reject. Thus `record Bad { next Bad }` rejects, while `record Node { back LocalWeak[Node] }` has finite layout and passes this structural stage.
3. **Canonical keys and hashes.** A nominal anchor key is the versioned tuple `(source/module origin digest, fully qualified declaration identity, ordered argument keys)`. Primitive and owned-storage keys use fixed intrinsic tags; family/outcome keys use fixed distinct intrinsic tags plus the payload key. Compute keys in identity-key graph order. Encode a root's reachable definition closure once, sorting entries by canonical keys; edges encode keys, not table indices. Include root key, ordered fields/variants, exact family/outcome tags and declared layout/destructor contract identities. Hash these length-delimited bytes with SHA-256 under domain `khan.shared-descriptor.v1`. Cycles use nominal key references, never recursive hash equations or traversal-assigned IDs. A changed recursive field changes every root hash reaching it; table permutation changes none. Recursive target layouts/glue use these anchors, not recursive physical expansion.
4. **Origins and duplicates.** Reject duplicate raw entries for one canonical key, even if their bodies match, and conflicting bodies for one anchor. The trusted module linker interns equivalent authorized imports before producing a table. Authenticate each declaration against its source witness or pinned imported interface closure; a caller-supplied digest alone grants no origin. Reject foreign invocation-bound TypeIds at runtime; cross-package compatibility uses authenticated canonical contracts and explicit revalidation, never interchangeable raw indices or hashes alone.
5. **Capabilities.** First establish structural validity and independent built-in payload/destructor restrictions. Solve each semantic SCC simultaneously. Start Copy/Transfer/Share at true, force family constants and intrinsic exclusions, then repeatedly apply structural meets and SH-09 until no bit falls. This greatest fixed point models recursive immutable graphs: `Node { back AtomicWeak[Node] }` may derive Transfer/Share, while a reachable local handle or thread-affine destructor forces both false through the SCC. Copy falls at every handle; Numeric/Integer remain false for aggregates and families. Destructors contribute independently reviewed domain restrictions, not assertions inferred from the very capabilities being solved. Process keys in canonical order with reverse-dependency worklists; at most three bit removals per descriptor occur. Do not use traversal order, a least fixed point that spuriously rejects all recursion, or author-supplied capability bits.
6. **Bounds and exhaustion.** Retain explicit limits for descriptors, ground instances, argument nesting, by-value depth/size, edges, canonical bytes, metadata and work. Charge checked arithmetic, strings, sorting comparisons, key construction, SCC/worklist visits and hash bytes before allocation/work. Use iterative traversals. Exhaustion rejects the entire context without partial cached capabilities, truncated hashes or a successful certificate; diagnostics identify the exhausted resource. Completed answers are identical across sufficient limits. Ownership summaries stop at handle leaves; following `payload` requires its authenticated descriptor and a separately bounded projection path, not unrolling the recursive graph.

## 3. Affine handles and provisional operations

**SH-03 — Retain is not Copy.** Strong and weak handles are affine and never Copy, including handles to Copy payloads and empty weak handles. Binding, parameter passing in `take` mode and returning an owner move a handle. `dup`, `over`, record Copy derivation, implicit assignment copies and optimizer-inserted owner duplication must reject. Explicit retain creates exactly one additional count obligation without copying `T`. Retain is observable lifetime management and can trap; it cannot be silently inserted as scalar Copy or deleted without a justified equivalent lifetime transformation.

The following are proposed library/compiler operations, **not executable Khan fixtures**. Prefix `local.shared` pairs with `local.weak`; `atomic.shared` pairs with `atomic.weak`. In this table `S<T>`/`W<T>` abbreviates the matching family applied as `S[T]`/`W[T]`. Section 3.1 fixes the intrinsic affine tagged outcomes and their source spelling; no general `Option`/`Result` library or stable ABI is implied.

| Provisional operation | Permission and outcome |
|---|---|
| `local.shared.new`, `atomic.shared.new` | `take T` produces one `S<T>` after allocation and complete initialization. No implicit sharing of an existing borrowed owner. |
| `local.shared.retain`, `atomic.shared.retain` | `in S<T>` produces one new `S<T>`; original handle and payload remain unchanged. Checked strong increment. |
| `local.shared.downgrade`, `atomic.shared.downgrade` | `in S<T>` produces one `W<T>`; checked explicit weak increment, no strong increment. |
| `local.weak.empty`, `atomic.weak.empty` | Produces an empty typed `W<T>` with no allocation or count obligation. |
| `local.weak.retain`, `atomic.weak.retain` | `in W<T>` produces another weak handle. Empty stays empty; otherwise checked weak increment, even after payload death. |
| `local.weak.upgrade`, `atomic.weak.upgrade` | `in W<T>` produces `Present(S<T>)` only by claiming a nonzero strong count; otherwise `Absent`. Original weak remains live. |
| `local.shared.try_unwrap`, `atomic.shared.try_unwrap` | `take S<T>` produces `Extracted(T)` if it claims the sole strong obligation; otherwise `StillShared(S<T>)` containing the very same incoming obligation. |
| `local.shared.drop`, `atomic.shared.drop` | `take S<T>` releases one strong obligation and may perform final payload destruction. |
| `local.weak.drop`, `atomic.weak.drop` | `take W<T>` releases one explicit weak obligation, possibly freeing dead control storage; empty is consumed without a count operation. |
| Generic `drop` | Dispatches to the corresponding strong/weak release. Generated conditional cleanup is not permission to explicitly drop a moved handle. |
| Checked `payload` projection | `in S<T>` supplies only immutable access to initialized `T`, scoped or explicitly related to an input by section 5. Weak has no payload projection. |

**SH-04 — Operations preserve ownership.** `in` loans cannot be consumed or rebound by these operations. An affine tagged result must be moved, matched or dropped exactly as any owning aggregate. Dropping `Present` drops its strong handle; dropping `Extracted` destroys its owned `T`; dropping `StillShared` drops its one surviving handle. Failed unwrap never drops the incoming strong obligation and never substitutes a newly retained handle. Empty/dead weak is a defined upgrade miss, not a stale-pointer access.

A Copy field may be read through the immutable payload projection as a Copy **value**, but the owning payload or a non-Copy field cannot be moved out through that projection. Retain and downgrade are shared-read operations on an existing strong handle and can coexist with its immutable payload loans. Their internal count writes do not mutate the user payload.

### 3.1 Proposed source grammar, outcomes and effects

Reuse explicit bracket applications and stack operations, not Rust angle-bracket calls:

```text
family-type = ("LocalShared" | "LocalWeak" | "AtomicShared" | "AtomicWeak") "[" type-expr "]"
outcome-type = ("LocalUpgrade" | "AtomicUpgrade" | "LocalUnwrap" | "AtomicUnwrap") "[" type-expr "]"
strong-op   = ("local.shared." | "atomic.shared.") ("new" | "retain" | "downgrade" | "try_unwrap" | "drop" | "payload") "[" type-expr "]"
weak-op     = ("local.weak." | "atomic.weak.") ("empty" | "retain" | "upgrade" | "drop") "[" type-expr "]"
upgrade-match = ("local.weak.upgrade.match" | "atomic.weak.upgrade.match") "[" type-expr "]" "{" present-body "}" "{" absent-body "}"
unwrap-match  = ("local.shared.try_unwrap.match" | "atomic.shared.try_unwrap.match") "[" type-expr "]" "{" extracted-body "}" "{" still-shared-body "}"
```

`type-expr` is the existing explicit ground/binder/nominal-application grammar, extended with these four unary families and four unary outcomes. Arguments use whitespace, not commas. The standalone source-type component parses the type families/outcomes only and reserves their names within that component. No old executable profile resolves those spellings to intrinsic descriptors; previously valid ordinary nominal constructors retain their nominal meaning. The executable proposal requires exactly one explicit payload argument for every operation, including `empty`, and matches the operand's exact family and payload. No inference, method-call parentheses, bare constructor, namespace alias, user ordering argument or overload by pointer shape exists. Executable intrinsic family/outcome/operation authority and source operations remain disabled, including unused bodies.

`new [T]` pops one complete owned `T` and pushes `S[T]`; a Copy input is consumed as a value without inventing an affine payload obligation. Borrowing operations pop an immutable borrowed operand, not its parent owner binding; their results follow section 3. `payload [T]` returns a Copy value when `T` is Copy, otherwise an immutable view with the input-handle relationship in section 5. Universal generic checking must select one route before specialization: a Copy/Numeric/Integer bound proves the value route; a concrete supported non-Copy payload or structurally guaranteed supported non-Copy storage proves the view route. Bare `T` with `where []` or only Transfer/Share proves neither and rejects payload access or a borrowed payload result. Do not choose a route from later ground instances or silently promote unknown `T` to a view. `drop [T]` and `try_unwrap [T]` consume owned handles, never loans.

Reserve four unary outcome types: `LocalUpgrade[T]`, `AtomicUpgrade[T]`, `LocalUnwrap[T]`, `AtomicUnwrap[T]`. Upgrade returns exactly `Present(S[T])` (tag 0) or `Absent` (tag 1); unwrap returns exactly `Extracted(T)` (tag 0) or `StillShared(S[T])` (tag 1). These types are affine and non-Copy even when the active tag has no owner. They derive Transfer/Share by the meet of all variants; they derive no Numeric/Integer. Section 2.1 treats them as intrinsic tagged unions with these fixed variants and forces Copy false. They have no public fabrication or payload-peek operation.

Each matching word consumes one matching outcome. The first block receives its tag-0 payload on the stack; the second receives its tag-1 payload, or nothing for `Absent`. All other stack entries remain unchanged. Both reachable blocks must join with identical stack types and valid ownership states, or terminate. The outcome is moved into the selected block exactly once; tag inspection never duplicates a payload. Early return, loop edges and errors clean only the active variant's still-live owners. Dropping an unmatched outcome uses SH-04. Outcome temporaries require preflighted storage, not allocation after a count claim.

Reuse the six labels in [effects](effects.md); do not invent a `sharing` or `thread-safe` effect. `new` contributes `allocation trap`. Strong retain/downgrade and weak retain/upgrade contribute `trap`; atomic versions additionally contribute `nontermination-possible` because checked CAS retries have no wait-free guarantee, even when a particular weak is empty/dead. Local counterparts have no retry effect. Empty, checked payload access and unwrap have no direct effect. Releases and outcome cleanup include the active payload's conservative destruction summary `D(T)` when destruction is possible; weak release has none. Extraction itself never runs `D(T)`, but later dropping `Extracted(T)` does. Match joins both bodies' effects and required cleanup. Initial admitted compiler destruction is allocation-free, nonblocking and nonunwinding; its summaries include nested releases. Constant/macro execution remains separately forbidden until its exhaustive operation policy explicitly admits sharing.

Retain/downgrade/upgrade/count claims and cleanup obligations remain explicit resource transitions even where effect labels are empty. Export declared effect bounds unchanged; derive source and KIR effects independently, including implicit scope/error cleanup and specialization. Missing classifiers or hidden cleanup effects reject.

Result/binding shells and retirement scratch are implementation metadata, not newly allocated guest payload/control storage. Prefer caller-provided result slots and reusable preallocated metadata. Any required metadata allocation happens before publishing a handle or claiming extraction; exhaustion follows the recorded terminal resource-limit mapping. As in the existing effect contract, empty direct effects do not exempt backend staging from resource limits. Backend metadata must not insert a hidden retain or new guest allocation to disguise an unsupported move.

## 4. Mutation, uniqueness and extraction

**SH-05 — No permission from counts.** A strong handle supplies immutable payload access only. Neither local/atomic reference counts, one observed strong handle, an exclusive loan of the handle's storage, nor Rust `Arc` internals grants `inout` access to `T`. Rebinding a mutable handle slot is not mutating its old payload. This draft has no `get_mut`, `make_mut`, copy-on-write or mutable shared payload projection. Count inspection, if exposed later for diagnostics, is a snapshot, never an exclusivity certificate.

**SH-06 — Extraction claims death, not mutable sharing.** `try_unwrap` requires an unloaned, unleased consuming strong handle. It succeeds only by transitioning strong count from exactly one to zero. Success closes all future upgrades before moving `T` out. The payload is marked extracted, not destroyed; the returned owned `T` follows ordinary unique-owner access rules and may then be borrowed exclusively. Explicit weak handles may remain, but can only miss upgrades and retain/release dead control storage.

For LocalShared, the check and `1 -> 0` claim form one runtime operation with no user callback in between. For AtomicShared, the successful compare/exchange in section 7 is the linearization point. A weak upgrade that wins first makes unwrap fail while its additional strong obligation remains live at the extraction claim; if that obligation is released first, a later unwrap may succeed. Unwrap that wins first makes upgrade miss. Merely loading `S == 1` is insufficient. On failure, count changes made by other threads are allowed, but unwrap itself preserves its input obligation, storage identity and payload state.

There must be no failure-prone allocation after a successful extraction claim. Result storage, call staging, layout checks and cleanup metadata are prepared before it. The move-out and implicit weak release require no allocator call or user callback. This initial operation extracts the complete payload only; it cannot produce an initialized handle around a partial/moved payload.

## 5. Returned views and caller-side loans

**SH-07 — Explicit handle owner relation.** A returned view of shared storage uses the [returned-loan contract](returned-loans.md), including the stable zero-based input parameter ordinal, checked structural path, permission, authentic caller owner and result-view identity. The private source profile in section 1.8 admits named-function spelling `-> in handle.payload T` and stack-word spelling `arg0.payload`; legacy profiles do not. `payload` is a tagged family projection, distinct from a record field coincidentally named `payload`; subsequent record-field steps are validated against the exact payload descriptor.

The initial returned-loan surface admits retained views only of supported non-Copy storage. Copy payloads and Copy fields return values, not retained views. RL017 requires every generic borrowed-result relationship to prove non-Copy storage universally before specialization; Transfer/Share do not establish non-Copy. For example, a known supported nominal storage type with an affine field can establish that property structurally, whereas unconstrained or Transfer/Share-only `T` cannot. Exported record-field paths must satisfy the returned-loan contract's public-field visibility rules; the tagged shared-family `payload` step is intrinsic. At call return, verified call-wide guards narrow atomically to the retained result footprints rebased onto authenticated caller parents, while preserving the required originating strong-handle loan.

For example, the private source signature `fn view(in h LocalShared[Text]) -> in h.payload Text effects []` returns the view produced by `h local.shared.payload [Text]`. Its atomic-family counterpart uses `AtomicShared[Text]` and `atomic.shared.payload [Text]`. Stack words write `[in LocalShared[Text] -- in arg0.payload Text]`. These are internal source relationships, not external Wasm entry signatures. Nested paths append existing checked public record-field steps; a path cannot traverse a weak or silently switch to a different retained strong. KIR records the intrinsic projection tag separately from field names and ties the result loan to input ordinal 0, not merely to allocation identity.

`ast::ResultLoan.path` uses the versioned tagged `LoanPathStep` sequence:
`RecordField(index)` versus `SharedPayload { family }`. Existing record-field
contracts retain their meaning. Section 1.6 implements authenticated returned
payload paths and readonly forwarding through the separate source-bound typed
KIR proof. Section 1.8 connects original-source parsing, symbolic substitution,
loan footprints, function witnesses, module/export hashes, evaluator storage,
compiled handoff and private package serialization. Selected Wasm targets retain
these relationships internally without exporting a loan, owner or resource token.
Record mutation/extraction paths remain field-only; shared payloads remain
immutable. Exact root/payload TypeIds, strong family, input ordinal, permission,
actual caller region and universal non-Copy admission remain independent checks.
Reject unknown tags, weak steps, foreign contexts and older incompatible schemas.
A tagged representation alone grants no live loan or mutation.

A caller-side immutable loan pins the originating **strong handle obligation** for the entire returned view lifetime. No hidden retain is substituted for this loan. The caller cannot move, drop, return-as-owner, overwrite or unwrap that handle while the view or a descendant reborrow remains live. Transferring a view to another binding transfers its loan obligation; dropping the view ends the loan, not the payload ownership. Ending a parent view cannot invalidate live descendants. Retain/downgrade through the same handle remain lawful shared reads.

Other strong handles may be released while the view lives. The loaned handle remains a counted strong owner, so those releases cannot destroy its payload. Retaining another handle does not reparent an existing view; the caller must end the old view and create a new explicit loan to change the origin. Weak handles, an upgrade result local to the callee, callee-local strong owners and `take` inputs cannot serve as returned-view origins. A caller can first upgrade a weak to a caller-owned strong, then pass that strong as the explicit borrowed input.

**SH-08 — Permissions remain independent.** No returned `inout` view of `S<T>.payload` is admitted. An immutable returned view does not authorize writes, even if counts become one or all weak handles disappear. Neither family's returned payload views cross threads under the current returned-loan proposal. Any future atomic-family view transfer additionally requires the payload/view capabilities and structured lifetime rules of a separately qualified thread profile; local-family views remain thread-local. Reference-count retention alone neither authorizes a task capture nor proves an asynchronous access finished. Future GPU/native submissions must keep the existing authenticated access lease and completion/quarantine rules.

## 6. Capabilities, records and generic exports

**SH-09 — Structural derivation.** Proposed capability table:

| Type | Copy | Transfer | Share | Numeric / Integer |
|---|---|---|---|---|
| `LocalShared<T>` | false | false | false | false / false |
| `LocalWeak<T>` | false | false | false | false / false |
| `AtomicShared<T>` | false | `Transfer(T) && Share(T)` | `Transfer(T) && Share(T)` | false / false |
| `AtomicWeak<T>` | false | `Transfer(T) && Share(T)` | `Transfer(T) && Share(T)` | false / false |

Transfer permits ownership movement to a qualified thread; Share permits immutable borrowing across qualified threads. Neither means mutable access. Atomic strong handles require both because another thread can read `T`, extract it, or perform final destruction there. Atomic weak handles require both because upgrade can create a strong on that thread; an apparently empty or dead weak must not create a type-level capability loophole. Capability derivation depends on the type, not a runtime count or successful/missing upgrade. Transfer includes legal destruction in the receiving domain; thread-affine destructors prevent the bound. A Share-only but non-Transfer payload is not enough.

**SH-10 — Aggregate and interface closure.** Records meet field capabilities; unions meet every variant's capabilities, not just the currently selected variant. An aggregate with any strong/weak field is not Copy. An aggregate containing a local handle is neither Transfer nor Share even if the handle happens to be empty. Atomic handle fields contribute the exact payload bounds above. Nested families apply recursively; wrapping a local handle in AtomicShared cannot launder it across threads. No user declaration or export annotation may override derivation.

Exported generic interfaces retain the family constructor, payload binder identity, input modes, explicit retain/consume effects, result ownership and returned-loan ordinal/path/permission. A generic function exporting `AtomicWeak<T>` across threads must expose and check both Transfer and Share requirements on `T`; a wrapper cannot hide them by describing weak storage as a pointer or Copy scalar. A generic retain function does not require `Copy(T)` and does not confer `Copy(S<T>)`. Today's Copy/Numeric/Integer constraints must not be reused to stand in for missing Transfer/Share constraints.

Instantiation validates the actual ground type in its authenticated context and applies the same rules in source checking, constructor specialization, generic template checking, module export validation and KIR/resource lowering. Erasure preserves affine cleanup/count obligations and immutable permissions; it cannot erase a weak into zero resources because it has no payload. Foreign-context descriptors, forged capability bits and exported contracts omitting bounds or returned-view origins reject. Recursive capability derivation uses section 2.1.

### 6.1 Proposed generic bounds and exported identity

Keep `generic [T U] where [...]` and `generic.call name [type-expr ...]`. Extend the bound list to zero or more whitespace-separated `(binder capability)` pairs, where capabilities are exactly `Copy`, `Numeric`, `Integer`, `Transfer`, `Share`. `where` remains mandatory; `where []` states unconstrained binders, including affine payloads. A binder may appear with different capabilities, for example `where [T Transfer T Share]`; duplicate identical pairs and unknown binders reject. Canonicalize each binder's bit set in declaration ordinal order. Retain existing Numeric/Integer implications; Copy does not imply Transfer/Share, and neither Transfer nor Share implies the other.

The standalone source-type compiler implements this bound-list grammar for type declarations only. It tracks written pairs before normalization: both `where [T Numeric T Copy]` and `where [T Copy T Numeric]` are legal and normalize to Numeric, while repeating either identical pair rejects. Existing executable profiles retain exactly one written scalar bound and their old encodings. This AST migration does not implement non-Copy generic WORD bodies, generic source operations or the exported executable contracts proposed below.


A locally constructed `AtomicShared[T]` or `AtomicWeak[T]` requires no Transfer/Share bound. Universal validation of sending either across a thread requires both `T Transfer` and `T Share`; sending either local family rejects regardless of bounds. A generic retain can therefore use `where []`, but a generic returned non-Copy view still needs independently expressible, supported storage admission under section 5. Do not invent a new `NonCopy` bound to bypass that restriction.

An exported contract's canonical identity includes authenticated module/declaration origin, binder ordinals, normalized bound sets, exact family/outcome/payload applications, ordered input modes, result ownership, returned-loan input ordinal/tagged path/permission, effect upper bound and profile/runtime contract version. Binder spelling and raw table ordering are not identity. Export serialization retains explicit operation/resource transitions in implementation witnesses; signatures retain their ownership/loan obligations. Importers check constraints against the caller's authenticated ground descriptors and target payload support. A missing bound rejects the universal thread-using body even if local sample instantiations happen to pass. Bodies, dead weak tags and host pointer representations cannot strengthen an exported interface.

## 7. Representation, exact count transitions and ordering

### 7.1 Invariants and count limits

**SH-11 — Control block lifetime.** One control block records immutable family/type/destruction/layout metadata, strong count `S`, weak count `W` and storage for one initialized payload. Metadata needed by weak release survives payload death. A nonempty handle identifies its allocation generation, not merely a reusable address. Weak operations cannot inspect freed payload fields to determine its type or destructor.

Let `E` be the number of explicit nonempty weak obligations. The exact invariant is:

- Construction publishes `S = 1`, `W = 1`, `E = 0`.
- While payload is live, `S > 0` and `W = E + 1`.
- When a final strong operation claims `S = 0`, that **single implicit weak** remains until payload destruction or extraction completes. During this retirement interval, `W = E + 1` despite `S = 0`.
- After retirement releases the implicit weak, `S = 0` and `W = E`.
- Control storage frees only after an operation releases `W` from one to zero, with `S = 0` and payload already destroyed or extracted.

There is one implicit weak for the entire live/retiring strong set, not one per strong handle. It prevents a final explicit weak release from freeing control storage while final payload cleanup or extraction uses it. Weak handles keep control storage alive, not the payload. `S = 0` is terminal for that allocation; no resurrection or reinitialization exists. Any implementation-hidden strong/weak retention must be an actual counted obligation with a documented owner, not an unexplained counter discrepancy.

**SH-12 — Overflow before mutation.** For an unsigned `w`-bit counter, propose the exact supported ceiling `C = 2^(w-1) - 1`, with `w >= 32`; construction/layout arithmetic is separately checked. `C` applies to both total `S` and total `W`, including the implicit weak. The runtime profile records `w` and `C`. Each increment rejects/traps if its observed current count is `C`, before publishing an increment. Never use wrapping `fetch_add` followed by an overflow check, saturation or a temporary out-of-range count. Atomic increments retry a checked CAS against the latest observed count. A concurrently observed ceiling may cause the defined overflow trap even if another release immediately follows; no success after wrap is allowed.

Overflow is the K005 defined nonreturning trap with a reference-count-overflow diagnostic. It terminates the participating execution domain according to its qualified failure profile; this initial CPU proposal chooses process termination, not recoverable retry or task cancellation. No decrement or partial owner publication compensates for an increment that never happened. Zero increment attempts on strong storage reject as an internal/unsafe contract violation, except weak upgrade, which returns Absent. Valid safe owner drops cannot underflow; malformed raw handles are outside this safe interface and cannot be lowered as trusted handles.

### 7.2 Local family

**SH-13 — Runtime locality.** Non-atomic checked increments/decrements execute only on the allocation's execution thread. Retain increments positive `S`; downgrade/weak retain increment `W`; upgrade increments positive `S` or misses at zero. Final strong decrement closes upgrades, destroys the payload, then releases the implicit weak. Successful unwrap claims `1 -> 0`, extracts, then releases the implicit weak. There is no atomic ordering parameter for local counts. Callback reentrancy must see the already-closed strong state during destruction. Destruction cannot open a window for upgrades to succeed after `S = 0`.

This is a source capability restriction, not a claim that ordinary integer counts become safe when foreign code happens to serialize some calls. A foreign thread invoking local operations violates the unsafe boundary; a future local executor migration mechanism requires a separate contract.

### 7.3 Atomic family

**SH-14 — Exact CPU count ordering.** Proposed atomic algorithm uses per-counter coherent modification order, ordinary atomic read/modify/write release sequences and Acquire/Release fences in the qualified CPU memory model. No count operation is a user-selectable ordering. The mappings below are required minimum semantics; strengthening a mapping needs conformance and performance review, not a new payload-permission rule.

| Event | Required atomic operation / ordering |
|---|---|
| Construction before publication | Initialize `S=1`, `W=1` privately; initialize all payload/metadata before exposing any handle. Publishing to another thread requires the external synchronization in SH-16. |
| Strong retain | Initial `S` load Relaxed; checked CAS `n -> n+1`, success Relaxed, failure Relaxed; retry nonzero observations. Caller holds a valid strong or its immutable loan. |
| Downgrade / nonempty weak retain | Initial `W` load Relaxed; checked CAS `n -> n+1`, success Relaxed, failure Relaxed. Caller holds a strong or weak obligation that pins the block. |
| Weak upgrade | Initial `S` load Relaxed; if zero, return Absent. Checked CAS `n -> n+1` for `n>0`, success Acquire, failure Relaxed. Retry with the failed CAS observation; zero never changes to one. |
| Ordinary strong release | Atomic `S.fetch_sub(1, Release)`. If old value is greater than one, stop. If old value is one, perform Acquire synchronization **before** payload destruction (an Acquire fence, or the Acquire load of this operation's terminal zero that the runtimes use; see [shared-runtime.md](shared-runtime.md#generic-host-api-and-obligations)), then release the implicit weak. |
| Whole-payload extraction | CAS `S:1 -> 0`, success AcqRel, failure Relaxed. On success move out the payload, then release the implicit weak. On failure return the same strong obligation; no counter mutation by this operation. |
| Explicit or implicit weak release | Atomic `W.fetch_sub(1, Release)`. If old value is greater than one, stop. If old value is one, perform the same Acquire synchronization (fence or terminal-zero Acquire load) **before** control-block deallocation. |

Release decrement plus the conditional Acquire synchronization is deliberate; unconditional AcqRel decrement is a stronger alternative only after review. Extraction's successful Acquire observes prior strong releases relevant to exclusive ownership, and its Release closes the strong set. An unsuccessful unwrap gains no payload synchronization guarantee. A zero-reading upgrade gains no payload access or destructor-completion guarantee. Weak retain after payload death is legal because its existing weak pins the control block, not because it synchronized with payload destruction.

**SH-15 — Final-drop/upgrade linearization.** Competing atomic upgrades and final releases/extraction arbitrate through the same strong counter. Upgrade linearizes at successful nonzero increment; a miss linearizes at its zero observation. Final strong release linearizes at `1 -> 0`. Whichever succeeds first determines whether an additional strong obligation exists. If upgrade wins, final release cannot destroy while that new strong remains. If final release or unwrap wins, upgrade cannot resurrect, even if payload destruction has not yet started. The caller's weak obligation pins control storage throughout the upgrade attempt; the temporary strong exists before successful upgrade exposes payload access. Each operation on the same affine weak must still obey source loans—atomics do not legalize concurrent move/drop of that weak binding.

The final-strong thread destroys `T` after the Acquire synchronization; no other live strong remains. Explicit weak operations may continue concurrently. The implicit weak keeps metadata/control storage alive through destruction, including nested weak drops. After implicit release, a final explicit weak drop may perform control deallocation instead. For extraction, weak observers may report Absent while returned owned `T` remains alive elsewhere; Absent means strong ownership ended, not necessarily that `T` was destroyed.

### 7.4 Count synchronization is not payload synchronization

**SH-16 — Publication and data are separate.** Counts protect lifetime and order final reclamation. They do not publish an uninitialized payload, synchronize arbitrary later payload changes, imply a global sequentially consistent order, or provide a mutex. Transfer of a newly constructed atomic strong or weak uses a qualified task/channel or other release/acquire publication mechanism. Relaxed retain cannot replace that publication. Successful Acquire upgrade is part of the lifetime protocol, not an excuse to pass the weak handle to a thread without synchronizing its creation.

Payload is ordinarily immutable through shared handles. Future interior-mutability wrappers require a separate permission, race and error contract; any user atomic in `T` has its own ordering and memory scope. A user Relaxed load does not become Acquire because the containing handle was retained or upgraded. Actual count Release/Acquire read-from and release-sequence relations still establish their required happens-before edges, including effects on subsequent payload observations. Those edges do not supply missing mutation permission or legalize racing writes. Final destruction can observe writes made through independently lawful synchronized payload operations before their owning threads' Release drops; this does not authorize those writes.

No cross-device/system-scope atomics, GPU visibility, memory-mapped foreign access or interprocess count sharing is guaranteed. Exact native LLVM/MLIR, VM and threaded-Wasm mappings need separate qualified profiles. An atomic-capable backend lacking this ordering or failure contract rejects admission rather than silently lowering AtomicShared to LocalShared.

## 8. Destruction, cycles, allocation and errors

**SH-17 — Two-phase destruction.** Releasing a nonfinal strong handle destroys only that handle obligation. Final strong release first closes the strong count, then destroys the initialized payload exactly once on modeled paths reaching that boundary, then releases the implicit weak. Control storage may remain until the last explicit weak disappears. Control reclamation must not invoke the payload destructor a second time. Extraction substitutes a single move-out for payload destruction; the returned owner becomes responsible for later destruction.

The proposed cleanup point follows today's lexical rule, not unspecified ASAP last use: locals drop in reverse declaration order, owned parameters in reverse parameter order, and escaping owners transfer before cleanup. Existing whole-record field order is reused for payload aggregates: reverse initialized field order; active union payload only. No global destructor order across threads is promised. The thread claiming the final strong transition performs payload destruction; the thread performing final weak release performs control deallocation. A thread-affine payload must fail capability derivation before either operation becomes legal remotely.

**SH-18 — Nonthrowing cleanup.** This initial design admits only runtime/compiler destruction that cannot return a recoverable error or unwind. Count release and cleanup need no new allocation. A destructor attempting to unwind/fail violates the admitted contract and follows a defined terminal failure path, never a resumed cleanup that retries the payload destructor. User-defined destructor syntax, blocking cleanup and fallible resource-close words require the separately reviewed error/destructor model before admission. Browser main-thread cleanup cannot block its event loop. Count termination does not imply immediate physical device release.

Before destruction callbacks or nested releases can observe storage, `S=0` and payload access is closed. Destruction owns the payload teardown, and initialization/drop state records each initialized member once. Abort midway through teardown does not promise remaining members are destroyed. The proposed runtime uses an iterative teardown machine: each owned aggregate/control allocation reserves an exclusive retirement cursor and continuation link before publication. On a final strong transition, its claiming thread holds the implicit weak, visits initialized members in reverse order, and suspends its cursor when a nested final release begins. The nested retiring allocation links to that continuation; completion releases its implicit weak before resuming the parent. By-value nesting uses preallocated scratch bounded by validated layout depth. Nonfinal strong and explicit weak releases complete immediately; no traversal follows a live strong or weak payload. Cursor/link mutation occurs only under exclusive retirement ownership, never on a live payload or concurrently reused global queue. Drain completes synchronously before the outer drop returns, needs no allocation and does not recurse on shared graph depth. Initial glue invokes no user/reentrant callbacks; adding them needs a separate continuation/reentrancy review. Trusted deep mixed-graph fixtures must exercise this algorithm, not infer it from today's record cleanup.

**SH-19 — Allocation failure before publication.** Propose a defined nonreturning allocation/resource-exhaustion trap, with a distinct allocation-failure diagnostic, for `new`; no recoverable allocation-result API is introduced here. Size/alignment/header arithmetic, target quotas, control allocation and any required result staging are preflighted before publishing `S=1,W=1` or moving `T` into externally visible shared storage. No weak/strong owner may escape a partially initialized allocation. Internally acquired raw storage remains guarded until initialization/publication commits. Failure never exposes an invalid successful handle.

The input is evaluated and passed in `take` mode before the operation; failure does not return that binding. This terminal trap need not run its destructor or earlier owners' destructors. Implementations that choose a modeled cleanup path must track actual initialization, release guarded raw storage and never double-drop moved input. Recoverable ordinary runtime errors outside these terminal traps must release each live local handle once according to the verified cleanup path and leave earlier output/writes intact. Current interpreter diagnostic cleanup and native/Wasm terminal policies are not yet a common shared allocation/trap ABI; adopting this proposal requires a versioned mapping, not treating today's R105 buffer behavior as shared conformance.

**SH-20 — Cycles and safe leaks.** Strong reference counting does not collect strong cycles. A cycle that retains a positive strong count can keep all payloads/control blocks alive after external handles drop. Weak edges do not keep a payload alive and are the proposed way to break ownership cycles. An all-weak graph need not retain payloads, but explicit weak obligations can retain dead control blocks. Cycle formation requires admitted payload initialization/container operations; this draft offers no unsafe backdoor or unimplemented cyclic-constructor word.

Destructor execution is not guaranteed after abort, process exit, nontermination, intentional forgetting or retained strong cycles. Safety must survive those leak cases: absence of cleanup cannot authorize early free or mutable access. Device tasks keep their separate authenticated access leases; forgetting a shared/task handle is not evidence of completion, and freeing a CPU handle is not evidence that GPU work stopped. Tests must separate handle destruction, payload destruction, control deallocation and physical device release.

## 9. Independent positive and negative scenario index

These are acceptance **scenarios to implement**, not executed tests, fake concurrent Khan programs or proof evidence. Fixture owners must derive expected outcomes from these rules independently of implementation outputs. Instantiate each family-applicable positive and negative case for both local and atomic families, with distinct source, KIR mutation, runtime and supported-backend fixtures where relevant.

| Stable scenario | Positive / negative expectation and governing rules |
|---|---|
| SH-P01 retain lifetime | Construct, explicitly retain, release first strong, read via second, release second: one payload destruction and one eventual control free. SH-03/17. |
| SH-N01 implicit copy | `dup`/`over`, implicit handle assignment copy, Copy record/union with strong **or weak** member reject, even for `T=i64` or empty weak. SH-03/10. |
| SH-P02 weak phases | Downgrade, final strong drop, upgrade miss, retain dead weak, release both weak handles: payload dies before control free. SH-11/17. |
| SH-N02 weak access | Read/project payload through weak, read dead payload, fabricate a strong from zero, or drop a moved weak reject. SH-04/11. |
| SH-P03 unwrap | Sole strong plus explicit weak unwraps to owned `T`; weak misses; mutable loan of returned owner is legal. No payload destruction at extraction. SH-06/17. |
| SH-P04 unwrap miss | Two strong handles: unwrap returns original obligation without payload change; subsequent releases destroy once. SH-04/06. |
| SH-N03 count mutation | `S==1` snapshot, no explicit weak, handle `inout`, or AtomicShared presence used to justify payload write/exclusive projection rejects. SH-05/08. |
| SH-P05 returned view | Caller borrows strong input with supported non-Copy payload, receives explicit `in h.payload` view, releases a different strong, reads view, ends view, then releases origin. Copy payload instead returns a value without a retained loan. SH-07. |
| SH-N04 view origin | Return view from callee-local upgraded/retained strong, weak, `take` input or implicit inferred owner rejects. Dropping/moving/overwriting/unwrap of loaned origin rejects. SH-07. |
| SH-N05 view reparent | Retain another handle then use it to excuse consuming original while original view survives rejects. Exclusive shared-payload result rejects. SH-07/08. |
| SH-N05a view admission | Copy-storage retained result, generic view without admitted non-Copy storage, or exported private record-field path rejects; use a Copy value or a public supported non-Copy path. SH-07. |
| SH-P06 generic retain | Generic retain preserves payload type and returns an affine owner without requiring Copy payload. Exported bounds and caller modes survive specialization. SH-03/10. |
| SH-N06 capability laundering | Transfer either local family, even empty/dead weak; AtomicShared<LocalShared<T>>; atomic strong/weak with only one required payload capability; forged/export-erased bounds reject. SH-09/10. |
| SH-N07 constructor provenance | Foreign-context family descriptor, spelling-only family authority, inline recursive descriptor, partial/moved/borrowed payload, arena escape or active payload loan rejects. SH-01/02. |
| SH-P07 boundaries | Exact count `C-1 -> C` succeeds for strong retain, downgrade, weak retain and upgrade where applicable. Constructor establishes exactly one implicit weak. SH-11/12. |
| SH-N08 overflow | At `C`, each increment traps before counter/output mutation; existing valid handles never wrap, free early or become zero. Include downgrade's implicit-weak capacity. SH-12. |
| SH-N09 allocation | Inject failure at each allocation/staging/layout/quota boundary: no successful handle or partially published payload; guarded initialized input/raw-storage behavior matches chosen terminal profile. SH-19. |
| SH-P08 error cleanup | Recoverable modeled error after multiple retained/moved handles releases actual live obligations once in lexical order; borrowed handles are not owner-cleaned. Earlier output remains. SH-17/19. |
| SH-P09 weak cycle | Trusted runtime fixture with recursive descriptors and weak back-edge destroys each reached payload on final strong release and later frees weak-held controls. Descriptor support is mandatory; cyclic source construction remains excluded without initialization/mutation permission. SH-20, section 2.1. |
| SH-P10 strong cycle leak | Trusted runtime fixture with retained strong cycle safely retains payloads without collection or a reached-destruction claim. Source profile still rejects any unadmitted cyclic construction mechanism. SH-20. |
| SH-N10 unsupported routes | Source sharing on current profiles, unqualified backend, raw FFI handle, asynchronous lease shortcut or unsynchronized payload write rejects; no fallback claims atomic support. SH-08/16/21. |
| SH-P11 recursive descriptors | Validate `record Node { back LocalWeak[Node] }` and atomic counterpart, construct with typed empty weak, extract/drop, and derive respectively no Transfer/Share versus both. Reorder raw entries/import inventory and obtain identical root hashes/capabilities. Mutate a recursive field and obtain changed closure hashes. Sections 2.1/6.1. |
| SH-N11 recursive rejection | Direct/mutual by-value cycles, anonymous family cycles, changing/permuted recursive arguments, cyclic identity arguments, duplicate anchors, conflicting imports, foreign TypeIds and exhausted byte/edge/work/instance budgets reject without a usable context. A local field inside an atomic recursive SCC clears capabilities throughout; forged bits reject. Section 2.1. |
| SH-P12 local nonshareable payload | Construct both strong families around an initialized payload containing a local weak. Retain, downgrade, upgrade-match, unwrap-match and lexical cleanup work locally; remote move/borrow rejects for both strong and weak results. No atomic-counter laundering. SH-02/09. |
| SH-P13 affine outcomes | Test both tags, unmatched outcome drop, nested record ownership, early return/error, branch joins, loop consumption and terminal branches. Upgrade preserves its weak input; unwrap miss returns the identical strong obligation. Each active owner transfers or cleans once; inactive variants never clean. Sections 3.1/6.1. |
| SH-N12 syntax and effects | Missing/extra type arguments, wrong family/payload, fabricated outcome, nonexhaustive intrinsic match, omitted cleanup effects and generic thread use missing either bound reject. Imported/specialized interfaces preserve normalized bounds, modes, effects and loan paths. Sections 3.1/6.1. |
| SH-N12a universal payload route | Unconstrained or Transfer/Share-only generic `T` used for payload access/borrowed result rejects before specialization, including unused templates and locally successful non-Copy instances. Copy-bound access returns a value, never a retained view; known supported non-Copy storage returns an explicitly related view. RL017, sections 3.1/5. |
| SH-N12b tagged path forgery | Wrong/unknown payload tags, weak projections, field-index sentinels, foreign path roots and field named `payload` substituted for the intrinsic step reject in source/KIR/imports. Versioned field-only migration preserves existing relationships; no mutation/extraction path gains shared-payload write permission. Section 5. |
| SH-P14 storage boundary | Move Text/Bytes and nested owned aggregates into actual payload storage; independently retain/read/drop across qualified native threads. Extract into preflighted receiving bindings. Verify no Rc/RefCell/binding/loan crosses the boundary and no host Clone creates counts. Fault every packing/result-staging step before publication/claim. Section 11.1. |
| SH-P15 teardown limits | Destroy a long acyclic mixed unique/shared chain beyond host recursion depth with allocation disabled during cleanup. Check reverse initialized-field order, one payload teardown, implicit weak held through child teardown and one eventual free. Cycles leak without unbounded traversal. SH-17/18. |
| SH-N13 target and loader gates | Unsupported native/MLIR mapping, baseline-Wasm atomic request, threaded-Wasm trap/publication mismatch, current package schema, old host wrapper and forged target/destructor identities reject before handle publication. Supported generated artifacts run actual payload/glue fixtures; host typed Rust tests alone never satisfy this case. Section 11.2. |

## 10. Concurrent litmus outcome sets

These are event descriptions for a future native concurrency/model-checking harness. They are not source concurrency code and have not been run. Each harness records target/profile, memory model, initialization/publication, participant ownership, permitted schedules and observed outcome set. Concurrent events operate on separate affine handles or lawful shared loans, never on a raced owner binding. All atomic-family operations below presume `T: Transfer + Share` and externally synchronized setup.

| Stable litmus | Events / allowed outcomes / forbidden outcomes |
|---|---|
| SH-C01 upgrade vs final drop | Thread A owns final strong; B owns explicit weak. Race A release against B upgrade. Allowed: upgrade wins and returned strong pins payload; or release wins and upgrade misses. Payload destruction while successful strong exists, resurrection and freed-block CAS are forbidden. SH-11/14/15. |
| SH-C02 two final contenders | Two strong handles release on different threads. Exactly one decrement observes old `S=1`; only that thread performs payload destruction and implicit weak release. Zero/two payload destructions on completed modeled paths or count underflow forbidden. SH-14/17. |
| SH-C03 weak free vs payload teardown | Race final explicit weak release against final strong release whose payload teardown is paused. Implicit weak keeps block alive until teardown completes. Either thread may ultimately perform control free, once; control free during teardown forbidden. SH-11/15. |
| SH-C04 unwrap vs upgrade | A owns sole strong, B explicit weak. Retain B's successful upgrade result until A's unwrap completes. Allowed: unwrap claims `1->0`, returns `T`, B misses; or B increments first, A returns StillShared. Both successful unwrap and a still-live successful competing upgrade are forbidden. A separate schedule releasing B's new strong before A's extraction claim may let both operations succeed. SH-06/14. |
| SH-C05 upgrade fan-in | Multiple separately retained weak handles upgrade/drop while final strong releases. Every successful nonzero CAS creates a matched strong obligation; all observations after first zero miss. Early destruction, missed accounting and zero-to-one revival forbidden. SH-12/15. |
| SH-C06 checked overflow race | Small test-only count ceiling, two concurrent retain/upgrade attempts near `C`, each with a pinned valid input. Allowed successful increments stop at `C`; remaining contender traps at an observed ceiling or retries after lawful release. Wrap, temporary `C+1`, a result without increment and pre-check fetch-add forbidden. Production ceiling is unchanged. SH-12/14. |
| SH-C07 payload publication | Initialize `T`, publish atomic strong or weak through specified release/acquire channel, then read via strong/upgrade. Initialized values required. Removing publication is outside supported setup, not a passing visibility case rescued by Relaxed retain. SH-14/16. |
| SH-C08 destructor visibility | Future independently qualified payload atomic wrapper records per-thread writes under its own legal synchronization; each writer then releases its strong. Final destructor after the Acquire synchronization (fence or terminal-zero Acquire load) must observe the writes required by those synchronization and release-sequence relations. Counts must not license non-atomic racing writes. SH-14/16. |
| SH-C09 user ordering separation | Future independently qualified user atomic field: Relaxed operations retain their declared ordering, not implicit Acquire or global SeqCst. Preserve happens-before edges established by actual count Release/Acquire read-from and release-sequence relations. For example, A stores `x=1` Relaxed and releases `S:2->1`; B's Acquire upgrade reads that release, then loads `x` Relaxed. With no other writes to `x`, observing its initial zero is forbidden. Unrelated count traffic without such a relation supplies no edge. SH-16. |
| SH-C10 zero vs completion | Pause final strong destructor after `S=0`; another thread upgrades weak and misses. Miss is allowed before teardown completes. Treating miss as completed destructor, using dead payload, or releasing implicit weak before teardown forbidden. Extraction variant keeps owned `T` alive after miss. SH-11/15. |

Acquire-fence/release-sequence arguments need independent review against actual lowered instructions and the selected CPU memory model. Passing stress runs cannot establish all schedules. Race detectors, model-checking outcome enumeration and scoped ownership arguments are distinct evidence; none is a compiler/runtime proof by itself. P003 owner must fix repetition counts and target schedule coverage before execution, not choose them after outcomes are observed.

## 11. Unsupported boundaries, implementation seams and gates

**SH-21 — Fail closed at unsupported boundaries.** This draft does not admit shared handles through stable C ABI, callbacks, raw pointers, serialization, JS/QuickJS objects, package handles, Worker structured clone, interprocess memory or GPU kernels. A future unsafe FFI must specify family/type/generation provenance, exact retain/release ownership, count ordering, publication, allocator/deallocator pairing, destructor/thread rules and trap/unwind boundaries. Numeric opaque tokens and Rust `Arc` pointers are not interchangeable shared ABI values. Existing host/internal Clone behavior cannot stand in for Khan retain.

Atomic support requires coherent process-local CPU atomics of the recorded width and specified semantics; lock-free progress is not promised. A lock-based mapping needs its own concurrency/destructor-reentrancy review and must preserve the outcome sets. GPU/system-scope sharing and GPU-resource payloads require independent device retention/access-lease contracts. Threaded Wasm needs an admitted shared-memory/host publication profile; today's resource-Wasm wrappers, VM, QuickJS and web routes do not imply that support. Backend absence must be an explicit profile rejection, not local counting or fake no-op synchronization.

Implementation seams are actual existing modules, not claims that the feature is already present:

| Seam | Required change before admission |
|---|---|
| `src/parser.rs`, `src/ast.rs`, `src/check.rs` | Section 1.8 admits original-source operations, exact families/outcomes, normalized capability conjunctions, modes, affine transitions and explicit returned-view relations under the private sharing profile. Legacy profiles retain their own grammar and authority. |
| `src/type_context.rs`, `src/constructors.rs`, `src/shared_source_types.rs` | Bounded regular recursive descriptors, closure hashes, fixed-point capabilities, strong companions and intrinsic outcomes feed both standalone metadata and separately authenticated executable checking. Standalone SourceTypes still grants type origin only, not an executable conversion. |
| `src/generics.rs`, `src/modules.rs`, `src/source_witness.rs` | Section 1.8 preserves exact families/payloads/bounds/modes and loan relationships through original-source specialization and modules. Rigid generic checks and unused declarations are mandatory. Serialized package/JIT contracts do not inherit this source authority. |
| `src/kir.rs`, `src/resources.rs`, `src/ownership.rs`, `src/dead_resources.rs`, `src/source_regions.rs`, `src/source_region_calls.rs` | The private source pipeline verifies real count/new/outcome transitions, guarded payloads, modular calls, immutable projections and returned loans. Complete joint-case body/summary/caller proof substitutes actual lifetimes. Raw replay and raw scoped call boundaries still reject. |
| `src/eval.rs`, `src/eval/shared.rs` | Section 1.8 executes actual confined carriers, selected count outcomes, preflighted moves/extraction and iterative cleanup. Host transferable carriers remain distinct from source cross-thread publication; sequential atomic execution does not qualify races. |
| `runtime/native.rs`, `runtime/shared_native.rs` | Experimental native sharing uses authenticated invocation/type identities, operation pins, exact count outcomes, generated cleanup and terminal quarantine. Context-list linkage preserves raw-pointer provenance and mutates only mutex-guarded UnsafeCell links. |
| `src/native.rs`, `src/native_shared*.rs`, `src/mlir.rs`, `src/wasm_shared.rs`, CLI and web runtimes | Standalone LLVM/MLIR uses the same generated rows/glue/runtime, exact Rust/LLVM target triple and DataLayout, and genuine MLIR DLTI plus llvm.data_layout preservation. Section 11.5 separately admits the selected checked Wasm producer and private scalar loader; legacy `wasm32-web`, VM and public resource ABIs still reject sharing. Tool acceptance does not prove ownership or memory-model preservation. |
| Tests and semantic evidence index | Add every positive/negative scenario and allowed-outcome litmus, allocation/overflow fault injection, source/KIR forgery tests, actual native runtime/concurrency runs, target-specific sanitizer and backend correspondence evidence. |

### 11.1 Proposed source payload and evaluator ownership boundary

The current `OwnerRecordHandle`, buffers, bindings, loan controls, trace and heap counters contain `Rc`, `Cell` or `RefCell`. They are not Send/Sync. A descriptor's Transfer/Share bits cannot make those objects safe to move or read concurrently. Do not wrap existing evaluator operands in `Arc`, add unsafe Send/Sync implementations, share a mutable evaluator arena, or route final destruction back through an unsynchronized source-thread binding.

The source-storage boundary is a separate owned payload carrier, with descriptor-generated move/projection/destruction glue. Executable payload closure comprises initialized supported scalars, owned Text/Bytes/Buffers, whole records/active union variants over supported fields, and these shared/weak handles. Arena/scoped views, tasks/channels, GPU resources, foreign objects and user destructors remain individually gated, not accepted merely by structural capabilities. This restriction concerns executable storage, not regular descriptor validity.

Use two disjoint evaluator carriers. A **thread-confined carrier** can contain non-Transfer/non-Share values and local handles; either family may construct it locally. A **transferable immutable carrier** contains only actual thread-safe owned scalars/byte storage/aggregate members and qualified atomic handles, with no Rc/RefCell, evaluator loan, thread-local allocator or source-thread callback. Its Rust representation must satisfy real Send/Sync bounds independently of descriptor bits. Bindings/stack/loan state stay private to each execution thread. Task/channel publication moves a typed transferable envelope and creates fresh receiving bindings; it never transports the evaluator's binding object.

For `new`, preflight destination storage, target layout and all packing/cleanup metadata. Destructively move uniquely owned input leaves into the selected carrier; move existing shared handle obligations without retaining them. Remove each committed leaf from its old owner exactly once, with initialization guards covering partial packing. No shallow clone or byte-copy of resource handles is legal. Nontransferable carriers remain thread-confined even with atomic counters; empty/dead weak retains that restriction. Carrier selection follows the authenticated ground type and executable glue, never runtime count or a later automatic promotion. If a supported source owner cannot be moved into its required carrier, that payload/target combination rejects admission rather than pretending it is transferable.

Control metadata must bind family, allocation generation, canonical type contract, target layout/size/alignment, allocator/deallocator pair, immutable projection glue, whole move-out glue, initialized-field teardown state, retirement continuation and destruction-domain restrictions. Compiled source storage contains the real target representation of `T`, not a pointer to a Rust `T` chosen by the host caller. Generate/link reviewed glue for each admitted ground payload; retained handles pin immutable metadata after payload death. Extraction preallocates any receiving evaluator shells before `1 -> 0`; move-out itself cannot allocate, fail or call user code. Final payload teardown runs on its claiming thread with no borrowed evaluator dependency. Only final weak release deallocates control storage.

The typed host `LocalShared<T>`/`AtomicShared<T>` component is a reusable lifecycle implementation, not this erased ABI. The separate closed `shared_payload` component supplies real confined and transferable immutable host carriers, exact retained storage schemas and allocation-free iterative payload/schema retirement. Native-only `shared_payload_adapter::adapt` maps an authenticated `TypeId` from an already validated `TypeContext` into one generative flat schema arena. Internal edges use indices without retaining the arena; recursive nominal metadata therefore has no owning cycle or recursive expansion. Root/child identity is exact within one adaptation, while separate calls intentionally remain generative and mismatched. Primitive/Text/Bytes/Buffer identity matches existing inline constructors. Borrowed field and shared-payload schema views do not allocate or retain.

This adapter traverses only the reachable semantic closure, including ground arguments and inactive arms, and reuses the context's recursive validation instead of revalidating source semantics. It resolves all four strong/weak families and all four intrinsic outcomes, synthesizing exact matching strong-handle arms when the table omits separate strong descriptors. Buffer storage maps to a distinct owned vector leaf, not scalar storage. There is no invented source Unit primitive. Nodes, edges/variant arms, logical metadata bytes and work are checked before their corresponding traversal/allocation/publication. Default allowances match the raw context's scales. Exhaustion returns an error without publishing partial metadata.

Native `shared_payload_adapter::adapt_many(context, roots, limits)` and source-witness `SourceTypes::carriers(roots, limits)` share that same traversal and one arena over the reachable union, without a synthetic wrapper or one arena per root. Ordered outputs preserve repetitions and exact cross-root nominal identity. Independently requested source records such as `P { text Text }` and `Envelope { owner AtomicShared[P], weak AtomicWeak[P] }` can therefore compose real typed host payload edges, publish an outer owner across a Rust thread and extract the original owned storage. Separate adaptations still reject nominal mixing. Scalar/Text/Bytes/Buffer identities stay canonical, and the optimized single-root APIs do not allocate a result vector for primitive roots.

Batch admission rejects more than 4096 roots and charges root-index/output-handle storage, repeated roots and authorization work before allocation or publication. Source-witness membership scans consume their full worst-case cumulative work rather than hiding an uncharged requested-by-available product. Graph nodes, semantic edges, arms and metadata use the existing limits; exhausted admission returns no partial batch. Every source-selected root must belong to that exact witness's requested roots, not merely occur as a reachable child. Empty batches return an empty vector. These APIs grant no source execution, erased native ABI, profile or backend authority.

Real host carriers can construct recursive `Node { value: I64, weakSelf: AtomicWeak<Node> }` using its exact typed empty weak, publish an atomic owner across a Rust thread, extract fields and observe weak death. Local-family nodes and atomic-local carriers remain non-Send/non-Sync, including empty/dead weak values. Transferable carriers satisfy actual Rust bounds without descriptor-based casts or unsafe Send/Sync implementations. Flat metadata and preallocated payload continuations preserve allocation-free final retirement.

Context authentication is not source provenance: caller-supplied nominal digests, raw indices and canonical hashes cannot authorize execution. The adapter supplies no descriptor-generated target layout/native glue. Section 1.8 connects real carriers to separately authenticated source checking and reference execution, with distinct generated native and selected Wasm routes. Legacy raw executable routes, unadmitted backends/packages and foreign consumers remain closed.

### 11.2 Proposed target, package and host admission matrix

These are required gates, not blanket support claims. Sections 1.8, 11.4 and 11.5 record the separately implemented private routes and their evidence limits. A route checks target/profile, family, exact payload glue and trap model before emission/loading/publication; unsupported combinations produce an explicit admission diagnostic.

| Route | Required mapping and boundary |
|---|---|
| Reference evaluator | Actual carriers and cleanup above; local thread identity enforcement. Atomic sequential runs establish correspondence only. Cross-thread execution additionally requires real transferable envelopes, structured task/channel publication and concurrency qualification. |
| Native LLVM/AOT/JIT | Versioned internal source-handle/control ABI and descriptor-generated payload glue, matching allocator ownership, generation checks and exact SH-14 operations on qualified 32/64-bit coherent CPU atomics. Preserve overflow prechecks and terminal process-abort diagnostics. Inspect/run actual assembled and linked artifacts, not host monomorphized Rust only. |
| Text MLIR and downstream LLVM | Preserve distinct affine operations, tagged branch ownership, cleanup and intrinsic payload paths; lower count CAS/releases/acquisitions with the same memory scope/order/failure contract. Actual conversion/link/runtime correspondence required; a textual opaque pointer or tool acceptance is insufficient. |
| Baseline nonshared Wasm | Selected `wasm32-local-shared-v1` implements instance-owned control/payload/glue storage and checked cleanup plus poisoning on uncertainty. It rejects every Atomic descriptor, including unused ones; no lowering to plain integer counts is allowed. Legacy `wasm32-web` retains its sharing refusal. No exported JS resource token is admitted. |
| Threaded Wasm | Selected `wasm32-atomic-shared-v1` uses fixed shared memory, real count atomics, matching Rust allocator/TLS and one dedicated execution Worker. The private protocol admits scalar calls and acknowledged output, not shared source handles or source task/channel publication. Whole-instance poisoning and reservation retention cover uncertain teardown. Its focused Node/browser evidence does not qualify general multi-Worker source execution or races. |
| Modules/packages/artifact loader | Exact manifest7/lock8 sharing packages bind original-source recursive descriptors, family/outcome identities, bounds, operations/loans/effects and physical runtime/glue identities. The selected Wasm artifacts use separate schema 8; existing Wasm schemas 1–7, including schema-7 returned-loan contracts, retain their old meanings and do not gain sharing. Lock/cache/source witnesses authenticate the selected route, not a claimed digest alone. |
| Host/FFI/VM/web | Typed Rust APIs remain host components. No raw source handles, C/JS/QuickJS ABI, structured clone, VM opcode or Wasm wrapper admission without its own reviewed adapter contract. Checked internal handles cannot be reconstructed from user numeric tokens. GPU/interprocess/system-scope sharing remains excluded. |

Local compiler algorithms, storage design, negative gates and native/MLIR correspondence are implementation work, not blocked by unavailable hardware. Target-specific execution, host/thread configuration and independent reviewer approval are separate qualification gates. No missing target may be recorded as passing or used to close all P003 work.

P003-T02 covers destruction/sharing/storage and still separately requires arenas and unsafe capabilities; T03 covers thread capability/export/publication, not provided by counts; T04 covers ordering and failure mappings; T06 covers independent scoped correspondence. Section 9 adds K004-AC01/02/03 ownership/export cases, K005-AC01/03 lifecycle/Weak/cycle cases and K006-AC02/04 semantic-index/review obligations. The runtime half of the K005-AC02 arena-escape/promotion obligation is specified separately in [region-arenas.md](region-arenas.md) (host component only; source admission and other P003 tasks remain open rather than being inferred from this sharing contract).

**SH-22 — Design review gate.** Before accepting detailed rules, runtime, ownership and concurrency reviewers independently review SH-01–SH-21 together with returned-loan rules. Record maintainer decision on names, scope-end cleanup, nonthrowing destruction, allocation trap, count width/ceiling, atomic orderings, weak-compatible extraction, exported bounds and backend exclusions. Selected local/atomic direction is not approval of these details. Resolve contradictions with the error model, recursive types and target profiles before enabling any affected route.

**SH-23 — Implementation review gate.** Before source admission, map every rule/scenario to real compiler/runtime implementation and executable independent fixtures. Exercise local and atomic families plus **both** weak counterparts, every operation and every affected caller/backend. Record overflow-before-mutation evidence, implicit-weak lifecycle and final-drop/upgrade/extraction schedules. Qualify source permission enforcement separately from runtime count correctness. Test leak-safe behavior; do not require leak collection to pass a safety case.

**SH-24 — Independent qualification gate.** Independent reviewers audit capability derivation, generic/export erasure, view-origin loans, destructor error paths, actual atomic lowering and unsupported FFI/backend rejection. Record assumptions: authentic checked callers, correct compiler transformations, truthful admitted payload capabilities/destructors, valid allocation/layout, coherent target atomics, externally synchronized handle publication and honest access-lease completion. Exclude unsafe foreign violations, unqualified targets, system/GPU atomics and unsupported interior mutation. A scoped argument is labelled an argument; a proof requires the named checker, inputs/digest and assumptions required by K006. This document contains no proof claim.

**SH-25 — No completion by specification.** Sections 1.8, 11.4 and 11.5 record private reference and selected compiled implementations, not completion of every rule or qualification gate. Broader compiled-target qualification, cross-thread source publication, remaining general-region qualification and independent approval remain required. Standalone metadata, host carrier adaptation and passing sequential source execution do not complete whole P003 or qualify a safe-language release.

### 11.3 Reviewed joint-case general-region implementation contract

The private source pipeline implements this joint-case producer, body proof,
authenticated summary and caller consumer together. This is a bounded
implementation contract, not an independent soundness proof or broader target
qualification. `InputDependencies` remains conservative inspection data, never
an exact origin summary or permission to bypass raw call restrictions.

An exported lifetime term is `Input(original_parameter_ordinal)` or
`FunctionRoot`. Body checking additionally preserves local lexical lifetimes;
local terms cannot escape through exported rows. `FunctionRoot` follows an
actual source allocation lowered at the function root. It does not mean
static lifetime or rebase an explicitly scoped kernel allocation.

The summary preserves a complete joint normal-exit relation. Its case key
contains the authenticated source function/body/signature/type authority,
immutable entry alternatives for every owning parameter, all owned-result
ordinals, all InOut poststates, selected ownership alternatives, root/leaf
lifetime assignments and normalized applicability requirements. Copy and
borrowed-result ordinal gaps remain visible. Same-shaped exits with different
origins remain separate cases; independent per-result unions cannot replace
the relation.

Every owned result and mutable poststate has one mandatory root lifetime row,
including selected zero-leaf alternatives, plus one row per active owned leaf.
Each row belongs to one complete case, target discriminator, authenticated
alternative and selected storage path. Root and scalar leaf at an empty path
remain distinct coordinates. Capture mutable poststates at every normal exit,
including functions returning only Copy values, only loans or nothing.

The existing ownership engine checks body-wide equality/outlives obligations
at allocation, SharedNew, packing, field installation, loans, calls, region
close and exit. Requirements remain necessary when affected owners are dropped
before return or execution traps. A failed caller obligation rejects the
invocation; it cannot silently remove one possible branch.

Recursive summaries close a finite relation of normalized joint tuples under
one cumulative work/metadata budget. Allocation identities, revisions, dynamic
loan births and call histories never enter the recursive key. Candidate
equations are not checked call authority. Grounded tuples, unresolved results,
proved absence of normal returns, invalid bodies and budget exhaustion remain
distinct. Seal no SCC member before complete relation closure, body safety and
coverage checks. Generic bodies use rigid binders and capability conjunctions,
not representative scalar or Buffer specializations.

Calls authenticate the actual callee, source instruction and original ordinal
mapping. Snapshot actual entry selections and owning-root lifetimes before
Take or InOut effects. Substitute simultaneously into every matching joint
case and every safety requirement. Check actual mutable destinations and all
possible cases before publication. Fresh result identities receive substituted
lifetimes; new identity does not establish fresh storage.

Transient call-lock regions fit the actual owner and parent bounds. They
cannot lengthen returned loans. Borrowed results independently retain exact
input root, tagged path, permission, selected shape, payload provenance and
parent pins. Mutable installation preserves enclosing lifetime, sibling
identities, initialization/presence masks, revisions, leases and receipts.
All new facts participate in equality, hashing, copying and precharged budgets.

### 11.4 Reviewed private native/MLIR implementation contract

This internal contract underlies the private native LLVM/AOT, MLIR, checked ORC
and source-package routes in section 1.8. It is not a stable ABI, whole-target
qualification or maintainer approval. All compiled routes consume actual target
layouts and generated active-arm glue. Section 11.5 separately implements the
selected Wasm mappings. Legacy Wasm, public C/JS resource ABI, VM and source
cross-thread publication remain closed.

The `khan-shared-native-v2` handle remains an address-free, 24-byte,
alignment-8 object. Shared artifact descriptors require version 2; version 1
rejects before publication. Handle field offsets are unchanged:

| Field | Offset | Bytes |
|---|---:|---:|
| Invocation slot | 0 | 4 |
| Exact wrapper type row | 4 | 4 |
| Allocation generation | 8 | 8 |
| Process-lifetime issuer | 16 | 4 |
| Local/Atomic strong/weak family | 20 | 1 |
| Strong/weak strength | 21 | 1 |
| Reserved zeros | 22 | 2 |

Pass handle objects by pointer across Rust/LLVM C boundaries; a matching
in-memory struct alone does not establish by-value platform calling convention.
Each invocation authenticates issuer, slot bounds, generation, exact wrapper
row, group/family/strength and reserved fields before resolving a trusted
control address. Issuers never reuse or wrap. Allocation groups bind payload
identity and companion strong/weak/outcome rows. Empty weak has no count/slot
but retains exact invocation, family and type identity.

An operation pin protects resolved metadata until its final access. Final weak
release cannot recycle the slot while any operation still holds a pin.
The implicit weak remains through payload retirement/extraction. Dead weak
retain/drop and upgrade-to-Absent remain valid; observing zero does not imply
destructor completion. Counts arbitrate upgrade, final release and unwrap
before separately stored phase changes.

Generated layout uses actual target DataLayout for scalars, record fields,
active variants and outcomes. Text/Bytes reuse distinct real owned octet-token
storage, not Rust String/Vec layout or a new raw pointer triple. Nested shared
handles use the fixed handle storage; regular recursive metadata stays finite.
Checked immutable payload resolution supplies the actual payload address to
generated projection while the original strong loan pins storage.
Shared Buffer leaves keep their ordinary heap token, bytes and handle charge.
A dedicated action validates an exact live, unborrowed numeric Buffer owner
before publication and calls the existing ordinary owner drop during cleanup.
It cannot interpret octet or borrowed tokens as Buffer owners. Extraction
preserves the same token and actual allocation without rekeying.

Generated move/extraction/destruction glue preflights all shells, output slots
and iterative cleanup state before irreversible claims. No allocation, user
callback, unwind or fallible octet rekey occurs after successful unwrap.
Failed unwrap returns the exact incoming strong obligation. Final retirement
walks initialized active fields iteratively without allocation or recursion.

Atomic increments use checked monotonic CAS; upgrade succeeds with acquire;
unwrap claims `1 -> 0` with acquire-release; releases use release decrement
and terminal acquire synchronization. Inspect the actual target mapping,
widths, scope and allowed race outcomes before qualification. Counts protect
lifetime only, never handle publication or unsynchronized payload writes.

Shared terminal statuses use a separate reviewed range, 120–126, without
repurposing current native/octet errors. Both `khan_fail` and `fail_octets`
must enter shared quarantine preparation before existing buffer cleanup while
preserving their own diagnostics. Corruption cannot trigger speculative graph
destruction or recovery; normal release still performs deterministic cleanup.
Actual linked LLVM and MLIR execution, fault injection, emitted atomic
inspection and independent race/ownership review remain mandatory.

### 11.5 Selected private Wasm execution contract

The selected Local/Atomic targets implement original-source standalone and
locked-package compilation, a linked Rust ownership runtime and the private
scalar-only host loader. This remains an experimental/private route, not an
accepted ADR, broad target qualification, public resource ABI or completion of
any whole plan/task/criterion. Legacy `wasm32-web` retains its sharing refusal.
Focused original-source Node and Chrome evidence appears below; current-wave
full make/CI/bootstrap/canary/quality gates have not yet run.

#### Targets and storage

Two explicit targets use one Wasm metadata schema, version 8:

- `wasm32-local-shared-v1`, ABI `khan-shared-wasm32-checked-local-v1`, uses
  private MVP memory and rejects every Atomic descriptor in the sealed type
  inventory, including unused descriptors.
- `wasm32-atomic-shared-v1`, ABI `khan-shared-wasm32-checked-atomic-v1`, uses
  actual shared linear memory, atomics and bulk memory. It permits confined
  Local values as well as Atomic values. It does not make Local graphs
  transferable or admit source CPU task/channel syntax.

Both targets link the existing Rust counted kernel and ordinary heap into the
same module as generated LLVM. There is no second JS owner/count implementation.
Shared payloads, Buffer/Text/Bytes storage, allocator state and control metadata
live in that module's linear memory. Reads do not copy payloads into host-owned
resources. Generated move, outcome and active-arm iterative drop glue retains
the native no-allocation/no-reentry contract after an irreversible count claim.

Pointers and counts have width 32; the count ceiling is `2147483647`. The
24-byte, alignment-8 handle and all offsets in section 11.4 remain unchanged.
Retained aliases preserve native handle identity; copying bits is not retain.
Rust/LLVM boundaries pass handle and aggregate storage by pointer, not by-value
struct assumptions. LLVM target queries must derive every field, union arm,
callback, pointer/count alignment and header layout for the selected Wasm32
target. The existing GNU64 native admission guard is not relaxed.

Private memory has initial and maximum size 32 MiB. Atomic memory has initial
and maximum size 64 MiB. Each linked target reserves an 8 MiB stack placed before
data/heap storage. Checked source retains the 16-call ceiling and the existing
128 KiB explicit-storage plus 128 KiB spill allowance per source frame.
These are conservative admission bounds, not proof of final machine stack use.
An unexpected engine trap poisons the instance; it cannot continue as a
successful source result or trigger speculative cleanup through corrupted state.

The ordinary heap retains its existing checked limits and generation/view rules.
Source resource bytes are capped at 16 MiB, owner handles at 4096, source steps
at 10000000 and acknowledged output at 1 MiB. Heap view/work constants and
counted metadata/work limits are bound by the runtime contract fingerprint.
The loader cannot raise compiled ceilings through a sidecar or environment
variable. Allocation failure remains a defined failure even below logical
quotas; zero source-heap counters do not mean zero allocator, TLS or RSS use.

#### Checked code and runtime boundary

Reuse the checked source function ABI:
`i32 (context, [data, mask, guard] inputs, [result, mask, storage] outputs)`.
Each selected external entry uses the existing uniform wrapper ABI
`i32 (context, input_cells, output_cells)`, with Wasm32 pointers and bounded
64-bit scalar bit cells. Public source signatures contain only the five scalar
types and zero or one result. Root-public concrete declarations and root main
are the only package entry authorities. Imported/private/generated names do not
become entries by flattening, prefix spelling or a claimed digest.

`src/wasm_shared.rs::prepare_standalone` requires an original standalone
`CheckedProgram`, exact compiler SHA-256 and `(original function, public alias)`
selection. Explicit original private standalone functions may be selected;
default standalone selection uses `main`. A package-origin witness cannot use
this seam. `prepare_package` requires the captured `PackageSnapshot` and matching
`CheckedPackage`, authenticates original units/routes and root identity, and
checks the retained composite source hash and prepared physical contract.
Package defaults select root-public concrete declarations and root `main`.
Neither route promotes generated specializations or flattened imported names.
Selected non-scalar, loaned or multiple-result signatures fail explicitly.

Both CLI routes use `Artifact::llvm_ir()` for LLVM inspection,
`Artifact::contract_json()` for ABI inspection and `Artifact::write()` for the
linked `.wasm` plus matching `.web.json`. Output protections cover both files.
Package builds preserve the final basename in owned staging and recheck captured
filesystem freshness before installing outputs. No fabricated source snippet,
raw KIR certificate or caller-supplied hash replaces original-source authority.

Wasm callbacks use a distinct `khan_wasm_checked_` namespace, preserving the
checked native callback argument shapes for status/failure/span, enter/leave,
tick, ordinary values and shared operations. The generated source
mask/view/error control flow calls this namespace. The producer derives real
Wasm32 target layouts and emits checked bodies plus uniform wrappers; it does
not merely replace a native target triple. Native JIT callback names and ABI
identity remain unchanged.

Each executing Local realm or Atomic Worker has a private checked context
containing first-error, source/span, fuel, depth and result-publication state.
Immutable heap hooks lock the invocation heap for an individual operation;
no invocation-owned `&mut Heap` is refreshed concurrently across Workers.
The exclusive `checked_set_heap` helper remains for CPU owners satisfying its
exclusive-borrow contract. Both routes share `runtime/shared_checked.rs`'s
allocation-free close algorithm after all generated frames, loans, callbacks
and operation pins end.

CPU checked owners select `CheckedClosePolicy::DrainOwnedInventory`, preserving
their existing drain/free behavior and callback ABI. Wasm selects
`RetainInvocationOnError`: a failed/quarantined/extracting inventory, outstanding
pin or failed retirement stops close without speculative destruction or the
final ownership sweep. The complete invocation, heap hooks, artifact/code and
instance reservation remain retained until independent quiescence. A successful
close drains counted payload continuations, sweeps remaining controls and
unlinks the invocation before ordinary heap drain. This is one algorithm with
an owner-specific failure policy, not a new CPU ABI or second cleanup kernel.

Context creation allocates bounded scalar input/output cells and a fixed report.
Private lifecycle exports are context creation, input-cell address, output-cell
address, report address, finish and context drop. Creation takes bounded scalar
limits and input/output capacities, not host descriptor pointers. Failure
returns no context and a private bootstrap status. Successful finish closes
counted inventory before the ordinary heap and retains cells/report until drop.
Uncertain finish preserves the first diagnostic, sets report flag bit 1 and
clears output cells; context drop refuses to free that retained owner.
The loader publishes scalar results only after successful entry, finish and
context drop. Failed entry/cleanup cannot publish default or partial results.

The private compiled-Rust lifecycle self-check exercises this failure boundary
with valid test-owned scalar rows and a fallible callback armed after primary
R012. Both modes retain the context/report allocation, counted owner and charge
until whole-owner quiescence; the callback is not retried. Its real production
loader/Node Worker observations complement original-source execution but do not
claim that the test-only Rust entry came from the source compiler. See the
[checked lifecycle evidence scope](checked-jit.md#invocation-output-and-lifetime).

Private lifecycle signatures use Core Wasm types; `i32` addresses remain private:

```text
khan_wasm_context_new_v1(i64 steps, i32 depth, i32 resource_bytes,
  i32 handles, i32 output_bytes, i32 input_capacity, i32 output_capacity) -> i32
khan_wasm_context_inputs_v1(i32 context) -> i32
khan_wasm_context_outputs_v1(i32 context) -> i32
khan_wasm_context_report_v1(i32 context) -> i32
khan_wasm_context_finish_v1(i32 context) -> i32
khan_wasm_context_drop_v1(i32 context) -> i32
khan_wasm_bootstrap_status_v1() -> i32
khan_wasm_bootstrap_alloc_v1(i32 bytes, i32 alignment) -> i32
```

Creation capacities match the selected source signature and compiled ceilings;
output capacity never exceeds one. A zero creation result is failure, never an
empty successful context. Address getters designate live aligned bounded
allocations; finish returns final status without freeing them. Drop frees only
a finished context whose cleanup is certain. Bootstrap allocation is only for
bounded instance-lifetime stack/TLS storage, never source allocation or arbitrary
host pointers. Atomic additionally exposes only `__wasm_init_tls(i32) -> ()` and
the private `__tls_size`, `__tls_align`, `__stack_pointer` startup globals.

The report is version 1, size 64, alignment 8: version/status/source/start/end/
flags are six consecutive `u32` fields; UTF-8 error offset, steps, acknowledged
output bytes and live resource bytes are four `u64` fields; live owner and view
counts are the final two `u32` fields. Flag bit 0 means an error offset is present;
bit 1 means cleanup is uncertain; every other bit is zero. Preserve the first
typed diagnostic even when cleanup later becomes uncertain. The uncertainty
flag independently forbids reuse. Generated source ranges map virtual spans to
the dense original source ID and source-local start/end, including imported
package failures. The sidecar binds each original display name and source digest;
flattened helper names do not replace diagnostic authority. Successful context
drop ends report/cell validity.

Output uses one private import `khan_wasm_output_v1(i32 address, i32 length)
-> i32 status`. The host checks complete memory extent and output quota, copies
at most the existing 512-byte chunk, and acknowledges a synchronous callback.
No Rust heap/registry/output lock stays held across host output. Callback
failure returns status 104; it does not throw through a Rust frame. Only
complete acknowledged UTF-8 chunks enter output history. Same-instance reentry
is rejected before another source call starts.
Final linking retains this required typed import even when no selected entry
has a `host-io` effect. Linker garbage collection must not change the admission
contract for scalar-only original source or package selections.

#### Manifest, module and package identity

Schema 8 has exact fields: `schema_version`, `kind`, `abi_version`,
`language_profile`, `resource_mode`, `feature_set`, `target_contract`,
`source_contract_sha256`, `physical_layout_sha256`,
`runtime_fingerprint_sha256`, `memory`, `runtime_limits`, `sources`,
`functions`, and sidecar-only `module`. Unknown or duplicate fields reject.
`kind` is `khan-wasm-shared-package`, `language_profile` is
`shared-ownership-experiment-0`, and `resource_mode` is `compiled-rust-shared`.
ABI selection determines private `mvp` versus `atomics-bulk-memory`.

Nested records also have exact keys:

- `target_contract`: `triple`, `data_layout`, `little_endian`, `pointer_bits`,
  `count_bits`, `count_limit`, `handle_size`, `handle_alignment`, `family_mode`,
  `artifact_version`, `runtime_version`, `allocator_version`, `failure_version`.
- `memory`: `initial_pages`, `maximum_pages`, `shared`, `stack_bytes`.
- `runtime_limits`: `max_steps`, `max_call_depth`, `max_resource_bytes`,
  `max_resource_handles`, `max_output_bytes`; counted work is capped by the same
  admitted step limit and existing heap view/octet limits remain fixed.
- Each source: `id`, `name`, `sha256`; IDs form a dense original-source table.
- Each selected function: `export`, `inputs`, `outputs`, `callable`; callable is
  true and the actual export has the uniform three-address-to-status signature,
  not the source scalar signature. Source signatures govern bit-cell conversion.
- Sidecar `module`: `path`, `sha256`.

All digests are 64 lowercase hexadecimal characters. Limit/count fields are
bounded nonnegative JSON integers, not strings, floats or oversized numbers.
The immutable source contract and selected ABI fix values before runtime
allocation; nested records do not introduce optional aliases or fallback modes.

The target contract binds exact triple/DataLayout, endian, pointer/count widths
and ceiling, handle size/alignment, family mode and artifact/runtime/allocator/
failure versions. Physical layout identity binds the complete derived row/group
inventory and glue contract. Runtime fingerprint binds actual kernel, checked
lifecycle, heap/view and adapter sources, generated glue, Rust compiler/std
sources and dependency lock, target flags, linked runtime archive and linker.
Default no-atomics std is not an Atomic runtime, even when atomic Rust types
exist. `tools/build_shared_wasm_runtime.py` uses the already installed
`nightly-2026-08-01` and matching `rust-src` to rebuild the whole std/`panic_abort`
offline for each mode. Atomic flags enable real atomics/bulk memory and
local-exec TLS; Local rebuilds std under the MVP feature restrictions as well.
The builder installs no SDK component and caches its exact archive/provenance
under `target/shared-wasm-runtime`. Application-only feature flags or a
prebuilt std are not substitutes. The producer verifies archive, Clang and
linker identities around the actual link.

`source_contract_sha256` names the existing checked source/package contract,
which may include compiler, limits and physical route material. It is not
mislabelled as a route-independent graph hash. Canonical nominal/recursive type
identity remains unchanged. A claimed hash does not prove source provenance,
ownership correctness or root-public visibility; the producer still consumes
the original checked source witness and module-symbol authority.

`sources` binds the dense original source-ID/display-name/digest inventory used
by checked diagnostics. `functions` maps selected original names to uniform
entry exports and exact scalar input/output types. Unsupported selected public
signatures fail rather than silently disappearing or exporting resource tokens.
Internal borrowed results retain native tagged paths, masks and original strong
pins. They do not require a new external returned-handoff format: no borrowed
result or owner crosses this scalar boundary.

The embedded `khan.abi` record equals the sidecar except `module`; sidecar module
path is a safe basename and its SHA-256 covers the final bytes including the
embedded record. Snapshot inputs before asynchronous hashing. Existing Wasm
schemas 1–7, returned-handoff v2, source-package schema 7, lock 8 and canonical
semantic format 1 remain unchanged. Existing lock fields bind the distinct new
target ABI, limits and composite checked-source contract; adding a new hash
meaning does not justify silently changing an existing field's meaning.

#### Host authority and lifecycle

The separate `instantiateSharedPackage(input, bytes, {output} = {})` entry in
`web/wasm-shared-runtime.mjs` returns a frozen `call`/`snapshot`/`dispose` object;
calls and disposal return promises. It never exposes an instance, memory, table,
context pointer, token or callback address. Local calls execute
in the caller's realm with private memory; checked fuel is not wall-clock
preemption of arbitrary supplied Wasm. Atomic calls use one dedicated Worker
per instance and require actual shared-memory/browser isolation support.
One source call executes per instance; this contract adds no source task
spawner or public cross-Worker handle-transfer API.

`call(name, args)` resolves to the selected scalar result or `undefined`.
Each call receives a fresh context, per-call fuel/output limits and report.
After a recoverable checked failure, including explicit source R012, successful
cleanup permits a later call with a fresh context. Engine traps, status 125/126
or the cleanup-uncertain flag poison the instance instead. `snapshot` returns
an immutable last-report/state/reservation observation, never live addresses.
Disposal while executing rejects rather than freeing storage under a call.
Other states follow initializing, ready, executing, ready/poisoned, disposing,
disposed; no new call starts after disposal begins.

Binary admission bounds module bytes at 8 MiB and manifest bytes at 1 MiB.
There is exactly one memory with the selected fixed limits. Atomic memory is
the sole `env.memory` import; Local memory is defined privately. The only
function import is bounded output. No WASI, ambient functions, imported table
or imported global is admitted. There is at most one private `funcref` table,
with an explicit maximum no greater than 65536. The producer fixes its final
table maximum before hashing; it does not rely on absence of `table.grow`.
Exports are exactly the selected uniform entries and declared private lifecycle/
memory helpers, plus the required Atomic TLS/stack controls. Core signatures
must match the selected ABI. Engine validation is not source re-verification or
an independent audit of every claimed compiler feature.

Only the dedicated Atomic Worker instantiates its module and initializes shared
data. Before checked Rust calls, the engine allocates a separate aligned 8 MiB
Worker stack, updates `__stack_pointer`, allocates nonoverlapping TLS and calls
`__wasm_init_tls`. TLS size is bounded at 1 MiB and alignment at a power of two
no greater than 65536. Bootstrap stack/TLS allocations remain charged to the
fixed instance reservation for its lifetime. They are not source resource bytes
and are not recycled after abrupt Worker death. A successful source call does
not establish TLS destructor execution. The existing scalar copied-message
scheduler's `terminate()` call alone is not proof of shared-memory quiescence.

Atomic output acknowledgement uses a bounded private host control buffer,
separate from guest linear memory. The Worker copies a complete packet, waits
for its matching acknowledgement and returns the status to Rust; guest code
cannot forge that acknowledgement by writing its own memory. Reject asynchronous
output callbacks and consume their eventual rejection without treating a
promise as an acknowledgement. No Worker is granted ambient host calls.

Normal finish performs checked cleanup after entry returns and then publishes
an immutable report. The dedicated Worker acknowledges quiescence only after
all Wasm calls end, its message listener is removed, the engine is disabled and
module/memory references are detached. Disposal closes that Worker and releases
the host reservation only after this trusted acknowledgement or an independently
observed Node Worker exit. Neither path claims Rust TLS destructors ran.

An engine trap or cleanup uncertainty poisons the instance; no guessed Rust
cleanup follows an engine trap, including a trap during finish. Checked source
R012 remains a recoverable first-error path when cleanup succeeds. Disposal
rejects while a source call executes; this API supplies no cancellation or
wall-clock preemption. A missing disposal acknowledgement triggers uncertain
termination after five seconds. Browser `terminate()` supplies no exit proof,
so abrupt browser termination quarantines the full 64 MiB Atomic reservation
in a retained host set, even when the public state reaches `disposed`.
Trusted quiescence or independent exit evidence, not zero source counters,
authorizes reservation release. No forced mutex unlock, guessed payload
destruction, silent retry or reference fallback exists.

Focused evidence includes actual original-source standalone and locked-package
builds and Node consumers, with 19 scalar entries over the complete internal
Buffer/Text/Bytes, record/sum, recursive strong/weak and returned-loan closure.
Those checks cover resource quotas, step/depth limits, UTF-8 diagnostics,
recoverable failures and finish-trap poisoning. Four real Chrome 155 surfaces
exercise standalone/package × isolated/plain origins: isolated Atomic source
execution, confined Local graphs, synchronous output status 104, reentry refusal,
trusted quiescence and abrupt-browser full-reservation quarantine; plain origins
refuse Atomic while Local runs.

These observations are separate from earlier physical kernel probes and the
historical registry-70 seal. They do not claim current-wave full make, CI,
bootstrap, canary or quality-gate success. They do not qualify arbitrary Wasm,
general multi-Worker source publication, cancellation safety, total allocator/TLS
reclamation, broader targets or whole-plan/task/ADR/criterion completion.
