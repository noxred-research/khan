---
normative: false
status: implemented-private-experimental-subset
date: 2026-10-15
---

# Explicit returned loans: private experimental subset and remaining design

Every borrowed result explicitly identifies an input-owner relationship. Local, private, exported, generic and recursive declarations follow the same rule. The separate `returned-loans-experiment-0` profile now implements the whole Buffer, whole owning-record, nominal field and immutable whole Text/Bytes subset described below. Default and earlier profiles retain their rejection of borrowed results. The broader rules remain proposed; implementation does not establish independent approval, full-language qualification or a soundness proof.

The [buffer profile](resources.md), [owning-record profile](owning-records.md) and [Text/Bytes views](text-views.md) remain separately gated. Internal Rust reference counting is runtime storage machinery, not a source `Shared` type. `LoanId`, `LoanKind::Shared` and `InputKind::Shared` describe borrowing permissions, not source shared-owner types.

Rule IDs `RL001`–`RL028` identify contracts and fixtures; some also appear in diagnostics. Shared-family `payload`, general regions and unsupported host/device boundaries remain design obligations, not enabled behavior. Section 8 distinguishes implemented seams from open admission and review gates.

## 1. Interface grammar and binding

### RL001 — Explicit result relationships everywhere

Each borrowed result has its own permission, source input and structural path. An unannotated non-Copy result remains an **owned** result. Missing annotations never become inferred borrowed results, including in private helpers, unused declarations, recursion, mutual recursion, specialization or code after a trap. `word ... infer` cannot infer a borrowed result; use a written signature instead. Ordinary Copy result inference remains separate.

The initial contract selects exactly one input and one path for each borrowed result. It does not express “either input”, unions of paths, local allocations, static/global storage, hidden captures or a loan derived from a consumed input. A caller never examines the callee body to learn a relationship. All signatures resolve before checking bodies, so recursion uses the written contract without a provisional inferred lifetime.

### RL002 — Proposed syntax extends existing signatures

This grammar uses the existing `fn name(in name Type)` order, comma-separated parameters/results, stack-order `word` signatures and trailing `effects [...]`. Result items, explicit borrowed word inputs and `field.borrow` are parsed only under `returned-loans-experiment-0`; other profiles do not gain this syntax or authority.

```ebnf
result_item      = type | ("in" | "inout"), owner_path, type ;
results          = result_item
                 | "(", [ result_item, { ",", result_item }, [ "," ] ], ")" ;
owner_path       = input_reference, { ".", path_segment } ;
word_input       = type | ("in" | "inout" | "take"), type ;
word             = "word", identifier, "[", { word_input }, "--",
                   { result_item }, "]", [ effects ], block ;
field_borrow     = "field.borrow", record_type, field_name, ("in" | "inout") ;
```

`type`, identifiers, generic applications and effects retain their existing profile grammar. No colon-style parameters, lifetime apostrophes, `&T`, `Loan<T>`, `Shared<T>`, arrow binding, early-return statement or new exception syntax is implied. Bare non-Copy word inputs retain consuming mode; bare Copy inputs retain value mode. Explicit `in`/`inout` word inputs designate borrowing only for supported non-Copy types. `out` remains disabled. A bare non-Copy word input cannot be the source of a borrowed result.

Proposed whole-input accessors:

```khan check profile=returned-loans-experiment-0
fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn edit(inout b Buffer<i64>) -> inout b Buffer<i64> effects [] { b }
fn read_only(inout b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
word view_stack [in Buffer<i64> -- in arg0 Buffer<i64>] effects [] { }
```

For `fn`, inputs enter named bindings, not the operand stack. For `word`, inputs enter the stack in signature order, lowest first. The empty `view_stack` body forwards its borrowed stack input; it does not create an owner.

Mixed result order and projection example:

```khan check profile=returned-loans-experiment-0
record Pair { left Buffer<i64>, right Buffer<i64> }
record Outer { pair Pair, marker i64 }
fn left(in o Outer) -> in o.pair.left Buffer<i64> effects [] {
    o field.borrow Outer pair in field.borrow Pair left in
}
fn left_and_marker(in o Outer) -> (in o.pair.left Buffer<i64>, i64) effects [] {
    o field.borrow Outer pair in field.borrow Pair left in
    o field.get Outer marker
}
fn pass(take b Buffer<i64>) -> Buffer<i64> effects [] { b }
```

`pass` stays an owned transfer. The two results of `left_and_marker` are view then scalar, lowest first. The relationship does not generate the projection body or select a field automatically.

### RL003 — Input names bind to stable ordinals

For `fn`, resolve the leading input reference to an exact declared parameter before module/local renaming. Parameter names remain subject to existing uniqueness and no-shadowing rules. A path root is not an import alias, local binding, field name, declaration name or runtime string. A dotted parameter name is forbidden in a declaration with returned loans: `o.pair` must not compete with parameter `o` plus field `pair`. This restriction is proposed, since existing identifiers otherwise admit dots.

For a `word`, reserve `argN` only in relationship position, where N is a canonical unsigned decimal zero-based input ordinal: `arg0`, `arg1`, and so on, without leading zeros. No ordinal is skipped for Copy inputs. For example, `[i64 in Outer -- in arg1.pair.left Buffer<i64>]` binds the second input. `arg2`, `arg01`, a negative ordinal or an input name not in the signature rejects. This does not introduce an `argN` operand instruction.

Normalize each borrowed output to `(output ordinal, input ordinal, permission, validated path, result type)`. Bare types normalize to Copy-value or owned-result entries, as derived from the sealed type context. Output ordinals count **all** outputs. Renaming a parameter and its annotation together preserves this normalized relationship; reordering inputs without updating the relationship changes it. Names and spans remain diagnostic metadata, never ownership identity.

### RL004 — Modes, result types and permission lattice

A relationship source must be a supported non-Copy `in` or `inout` input. `take`, implicit consuming word mode and Copy-value inputs cannot supply it. The exact projected type must equal the declared result type in the same validated type context. A nominally different but shape-identical record is not interchangeable.

The permission order is `exclusive >= shared`; no conversion goes upward. Owners may lend either permission when otherwise unencumbered. An `in` input can return only `in`. An `inout` input can return `in` or `inout`. Neither borrowed result carries ownership, supports consumption, or supplies owner cleanup authority. The lattice governs access, not Transfer/Share capabilities, initialization, storage existence or allocation lifetime.

The first proposed executable surface covers whole `Buffer<i64>` and supported whole owning-record inputs, and validated owner-bearing record-field projections. Whole owned Text/Bytes may participate only when their own profile is composed with this extension; such results are immutable. Copy fields still use `field.get`; `in p.x i64` does not create a reference to a Copy parameter or field. Other families require an explicit reviewed composition, not fallback classification as scalar data.

## 2. Structural paths and source operations

### RL005 — Supported path steps

The empty path borrows the complete input object. Each ordinary path segment resolves to one field of the exact nominal record descriptor reached by the previous step. Relationship metadata stores explicit `RecordField(field ordinal)` steps, authenticated against the declaring nominal/context identity, not physical byte offsets or strings interpreted at runtime. Internal lexical record projection paths remain field-only indices. Nested paths retain the original root and compose with the actual caller argument's existing path.

For proposed shared-owner composition, `SharedPayload { family }` is a distinct metadata tag crossing a strong `LocalShared<T>` or `AtomicShared<T>` descriptor into its immutable T payload. Current source contracts and executable consumers reject this tag for every strong or weak family; raw AST metadata cannot enable it. An ordinary record field named `payload` still resolves to `RecordField`, without reserved-name reinterpretation. Future shared-family source syntax and authentication remain design obligations, not enabled behavior.

Examples of supported proposed relationships are `b`, `o.pair.left`, `h.payload` and `h.payload.pair.left`. Indexing, arithmetic, buffer elements, dynamic field selection, union/variant payloads, raw pointer dereference, array/range projections and address-space conversion are not path steps. Existing lexical Text/Bytes range views do not become returnable through a whole-object annotation; their extents need a separate contract. Prefixes overlap descendants; different nominal record sibling subtrees are disjoint. Distinct reference-counted handles do **not** imply disjoint payload allocations.

### RL006 — Visibility and initialization

Resolve paths under the defining declaration's module authority. Every reached descriptor and field must exist, and each selected subtree must be present and initialized at acquisition, use and successful return. A hole, unreadable failed-job output or stale parent SSA version cannot support a result. The source input contract still requires complete initialization on entry; a returning `inout` input remains initialized under its established interface obligations.

An exported relationship exposes its result type, source input type and named path. This proposal requires every named record step in that exported path to be public through the existing direct-import rules. A private accessor cannot export a relationship naming its private field. Opaque private projection identities are not silently invented; a later design could add them. Generic paths undergo the same visibility checks before and after substitution. Module aliases, equal hashes or source spans grant no additional field authority.

### RL007 — A retained field projection is explicit

The proposed `field.borrow Record field in/inout` consumes a receiver operand and produces an affine view of the selected executable owner-bearing field. It performs the same nominal, path, initialization, permission and alias checks as `field.with`, but the result is not confined to a block supplied by that instruction. A named receiver stays bound. A receiver that is already a view reborrows from its authentic loan.

For a temporary intermediate view, a nested projection keeps its ancestor control obligations hidden until the child ends. For a named parent view, the parent binding remains live and subject to child suspension. Neither case allocates payload storage or creates a new owner identity. The final returned relationship must match the fully composed original-input path.

Existing `field.with`, `text.slice.with` and `bytes.slice.with` retain their lexical no-escape rules. No result annotation promotes their lexical projections. A caller may use a returned view inside such a scope, but cannot keep its child after that scope ends. `field.borrow` does not authorize a borrowed result from a local/temporary owner or extend that owner's lifetime.

### RL008 — Affine view bindings and operations

A proposed retained view may occupy the operand stack or a `let` binding. Binding it transfers its **loan control**, not its payload or owner. Rebinding through `let` invalidates the old view binding. Named uses supply deferred view references to authorized read/write or borrowed-call operations, as named owners do today; mentioning the name does not clone control.

`dup` and `over` cannot duplicate even a shared view. Two shared results may deliberately establish two separately checked shared loans. `drop` on a retained view ends its loan only; `buffer.drop`, owner-specific drops, `take`, packing into records/variants, retaining a reference count from a view, scalar casts, comparison and raw host conversion reject. A temporary view ends after its consuming read/write when no descendant or result retains it. A bound view ends at lexical scope cleanup or explicit `drop`; this proposal does not depend on nonlexical last-use shortening.

At a borrowed function result, a deferred reference to the exact annotated `in`/`inout` input may be materialized as a result loan. An existing view may transfer its control into that slot when its provenance and permission match. A narrower actual path cannot masquerade as a whole-root result, and a wider path cannot masquerade as a field. An exclusive view may be permanently weakened to a shared result. It does not regain exclusive permission later.

## 3. Calls, retained lifetimes and suspension

### RL009 — Call preflight and publication

A call validates every argument, mode, result relationship, destination and alias conflict before consuming inputs or publishing result controls. Distinct `take` inputs remain unique and explicitly moved. Shared arguments may repeat; exclusive/shared or exclusive/exclusive overlapping arguments reject exactly as in current calls. A callee body cannot infer that two distinct interface inputs alias simply because a particular caller passes the same owner.

Instantiate a result's relationship by composing its written path with the caller argument's authenticated root/path and parent loan. The resulting view uses that actual root; it is **not** a fresh `CallBoundary` allocation. Owned results remain distinct logical transfer identities under the existing owned-result contract. No returned owner may secretly alias borrowed storage.

Call-wide `in`/`inout` loans protect the full arguments while the callee runs. On successful return, atomically replace those transient obligations with exactly the declared returned footprints and caller-parent edges. Authenticate each callee result first, preserve protection throughout replacement, publish all results together, then release remaining transient loans. This narrowly preserves field loans after the full-root call ends; it does not retain an unnecessary whole-root exclusive lock. Callee-local projection ancestors may be collapsed only in this checked handoff, with the same composed path, permission and caller ancestry. A user instruction or raw flag cannot perform that collapse.

### RL010 — Lifetime is bounded by actual caller owners and parents

A returned view's lifetime is contained in the live actual owner's region and every caller-side ancestor loan's lifetime. An input descriptor or signature lifetime is not a new allocation lifetime. The caller chooses a lexical destination satisfying those constraints; no explicit lifetime binder is required in this first proposal.

The call source must be a named live owner or an authenticated live view with a surviving owner/parent. `1 buffer.new view` rejects instead of inventing a hidden owner with an extended lifetime, even if its result would be read immediately. A wrapper receiving an `in`/`inout` parameter may forward a child only through its own explicit input-relative result annotation. Returning a borrow of a local allocation, `take` input, hidden retained handle or captured/global storage rejects. Independently allocated **owned** results stay legal.

At normal callee exit, local loans end except those authenticated for result handoff. Owned locals clean up normally. Borrowed interface storage is neither dropped nor transferred out. The caller must end each result before its owner region or any surviving parent ends. No view may escape by binding into an outer scope whose owner/parent cannot survive.

### RL011 — Parent suspension is path- and permission-sensitive

Shared child loans permit overlapping shared reads. They block overlapping mutation, exclusive acquisition, move, field extraction/replacement and destruction. Exclusive children block all overlapping parent/sibling reads, writes and competing loans, except access through that child or a lawful descendant. Disjoint record sibling operations remain permitted.

An exclusive parent reborrowed as shared cannot write the overlapping path until every shared child ends. An exclusive child suspends overlapping parent access until it ends. The parent cannot end, move its control, or escape while a child depends on it. Ending a child restores only the parent's original permission; ending the last child does not strengthen a shared parent. Ending an ancestor before a descendant rejects.

A whole-object move/drop overlaps every field and therefore rejects while any child remains. Partial sibling operations follow the existing [partial-record rules](partial-records.md), including initialization and restoration receipts; returned loans do not weaken those rules. Parent suspension and retained loans survive synchronous nested calls and are checked again after return, not erased by a call boundary.

### RL012 — Multiple results preserve independent obligations

All borrowed results instantiate before commit. Two shared outputs may overlap and keep independent loan controls. Overlapping exclusive outputs, or an exclusive output overlapping a shared output, reject even if results have different names or output ordinals. Disjoint exclusive field results may coexist.

Dropping one shared output does not release another. An owned result cannot own the borrowed root or any borrowed constituent. Caller result-slot permutations may move view controls but cannot duplicate, merge or rename their root/path/permission/parent facts. Returning a view and an owning record containing that view is not representable by this contract.

## 4. Control flow and exits

### RL013 — Joins retain exact borrowed provenance

An acyclic join may reconcile mutually exclusive loan creations into one result control only when every live predecessor supplies the same actual root identity, validated path, permission, parent ancestry, region constraints and initialized facts. Fresh branch-local loan IDs may normalize to the actual destination SSA result slot; the projector derives that normalization from genuine predecessor arguments, never source spans or user metadata. Branch-local controls not selected into the destination must end on their own predecessor.

After normalization, all outstanding unrelated owners, loans, suspension, regions and jobs still agree. Returning a loan on only one continuing branch, choosing different inputs/fields or ending a parent on one branch rejects. Exclusive and shared alternatives do not implicitly join: explicitly weaken to shared on both predecessors when a shared result is intended. Owned-result permutation receipts do not authorize borrowed-root permutation.

A nonreturning trap predecessor contributes no successful result, but its cleanup remains checked. Dead/omitted source undergoes the same relationship and ownership checks from authentic checkpoints; a trap is not permission to omit an annotation or forge a projection.

### RL014 — Backedges preserve carried loans exactly

A continuing backedge preserves the loop header's actual owner identities, paths, permission, parent edges, initialization, retained-loan set and suspension. A view created before the loop may be read or lawfully mutated each iteration while remaining the same carried loan. SSA aliases preserve that identity without creating controls.

A fresh result loan created inside an iteration must end before the backedge unless it is the unchanged authenticated header loan itself. A new loan to the same allocation/path does not replace an old carried loan merely because its fields compare equal. Consuming the old carried view and substituting a fresh result rejects; growing outstanding loans per iteration rejects. Borrowing and ending an iteration-local child is legal. An edge permanently leaving the loop may transfer a lawful child to the enclosing scope if its actual owner/parents outlive that scope and all exit obligations hold. Natural and irreducible cycles cannot use acyclic join normalization to reset loan identity.

### RL015 — Success, traps and error cleanup

Successful return requires all nonresult local loans ended, local regions closed, owned cleanup settled and each borrowed slot authenticated. Perform handoff before callee cleanup would end its result's transient ancestors. The caller publishes no result on failure. This proposal adds no recoverable exception/error syntax, early-return syntax, transactional memory guarantee or user destructor protocol.

On argument preparation, runtime budget failure, bounds failure, explicit trap or nested failure, end newly acquired child loans before parents. Restore the caller's preexisting parent permissions after new children end. Preserve already-written output/data. Incoming consuming owners still have exactly one cleanup responsibility after an actual move; failed preflight has no ownership mutation. If result-control reservation fails, publish no partial result set, end tentative loans and clean all unreturned owned results in established ownership-event order.

Reference execution must unwind all failed frames without keeping a view of dead storage. Native terminal failure may drain resources and terminate as its existing contract specifies; that is not language-level unwinding. Wasm trap poisoning must clear instance-local result/view controls before retiring their owners. An adapter that cannot authenticate loan cleanup must reject the interface, not leak an apparently safe result handle.

### RL016 — Escape rejection is exhaustive for the selected surface

Reject storing a view in an owner, self-referential record, variant payload, closure/capture, global, REPL/JIT persistent binding, asynchronous job, channel, thread, Worker message, GPU launch or host return. A reference count does not exempt an escape. Unsupported foreign/dynamic call targets cannot claim a relationship without a separately authenticated contract. Integer/token serialization cannot carry loan authority. Only lexical use, lawful synchronous borrowed calls and explicitly annotated input-relative result forwarding are admitted here.

## 5. Generics, modules and separately compiled identity

### RL017 — Universal checking precedes instantiation

Generic declarations preserve borrowed result metadata alongside symbolic input/output types. Check every template under exactly its written bounds, including unused templates. Resolve fixed record projections symbolically using the same constructor catalogue and module authority. Substitute types without changing input/output ordinals, path meaning or permission, and check every concrete specialization again through KIR.

Current Copy/Numeric/Integer binders imply Copy. They cannot become borrowed storage sources or prove general ownership, mutation, Transfer or Share. A generic template may borrow a fixed Buffer-containing field of a record whose other fields depend on a Copy binder. For example, the proposed extension permits:

```khan check profile=returned-loans-experiment-0
record Tagged generic [T] where [T Copy] { data Buffer<i64>, tag T }
word tagged_view generic [T] where [T Copy]
    [in Tagged[T] -- in arg0.data Buffer<i64>] effects [] {
    field.borrow Tagged[T] data in
}
```

A relationship through unknown non-Copy T is not justified by trying a Buffer specialization. Future general ownership/capability bounds require their own derivation and interface encoding. Loan metadata cannot disappear when a Copy-implied binder is erased into the existing zero-resource ownership representation. Row-polymorphic returned-loan interfaces are outside this initial contract: an arbitrary row prefix changes concrete input positions. Reject them rather than guessing an ordinal mapping or accepting a loan rooted in an unnamed inferred row value.

### RL018 — Module interfaces preserve authority

Carry normalized relationships through module renaming, imported signatures, generic template witnesses, specialization and public-symbol maps. Original names serve source resolution only. Definition checking authenticates the relationship under the defining unit's authority; caller checking uses that verified interface and its authorized direct import. Function visibility does not create an annotation exception.

Existing nominal identity remains defining-unit SHA-256 plus original record/constructor identity, field order and ground substitutions. Descriptor/context identity and source witness authority remain distinct from equal semantic hashes. Repeated aliases to one defining unit share an interface; unrelated shape-identical records or duplicated source identities cannot supply its paths. Existing M006 nominal limitations are not changed by this proposal.

### RL019 — Separately compiled interfaces need versioned canonical contracts

Current packages compile captured source graphs; they do not load an arbitrary object file and trust its claimed loans. A future separately compiled interface must bind the following complete record: contract version, selected source profile, defining-unit and declaration identity, ordered input types/modes, ordered result categories/types, every normalized relationship, nominal/type graph identity, symbolic bounds/substitutions, declared effects, visibility and target/address-space ABI. Use canonical type hashes, not process-local descriptor indices or renamed function names as persistent type identity.

The current relationship component uses domain `khan-returned-loans\0v2\0`, a little-endian u64 result count, then entries in output order. Entry tags are 0 Copy value, 1 owner, 2 shared view and 3 exclusive view. Each entry includes its canonical result-type hash. View entries additionally include a little-endian u64 input ordinal, input-type hash, little-endian u64 step count, and ordered tagged steps. Each supported record-field step preserves the declaring-record tag byte 0 and declaring-type hash, then encodes the path-step tag byte 0 and little-endian u64 field ordinal: 42 bytes per step. Whole-input paths have zero steps. `SharedPayload` is a distinct raw relationship tag, not a record field; all local/atomic strong/weak shared-payload steps reject before successful encoding. No shared-payload serialization is admitted. Hash the complete bounded encoding with SHA-256 and include its digest in the containing interface identity; separately hash/bind the other fields above under that interface format's version. No Rust `Hash`, source-span hash or count alone is sufficient.

Current source-package locks select relationship contract `khan-returned-loans-v2`. Their relationship inventory uses domain `khan-returned-loans-package-relationships\0v2\0`; old relationship labels and digests cannot stand in for this contract. This identity cutover does not change the nominal storage layout `returned-loans-records-v1` or reference target `reference-returned-loans-0`.

Recompute relationships from validated signatures/descriptors and compare complete canonical contracts when linking. Old profiles/interfaces cannot reinterpret owner outputs as loans. Unknown/missing/duplicate/truncated relationship entries, mismatched indices/types/permissions, incompatible target ABIs or changed effects/visibility reject before execution. Compiler/toolchain identity and source/package snapshots still bind the executable artifact. A content digest does not authenticate a publisher or unsafe implementation.

A versioned lock/artifact/cache contract must precede admission. Do not silently add this encoding to old Copy/owning lock identities or make an existing cache entry reusable. The precise containing interface/lock schema number is an integration decision; it does not alter the required relationship encoding or permit an unversioned implementation.

## 6. Verification and runtime trust boundaries

### RL020 — KIR carries semantic categories, not decorative claims

Type alone is insufficient: a view of `Buffer<i64>` is not a Buffer owner. KIR needs independently verified value-category/provenance facts, result descriptors and explicit retained-loan creation, transfer, weakening, ending and call-handoff semantics. These are required semantic surfaces, not names of existing APIs.

Derive each loan root from actual input SSA values, validated field steps and genuine reborrow edges. Calls instantiate the actual target's verified result contract. Return verifies actual operands against each result descriptor. A loan result never uses BufferMove/OwnerMove, Allocate, TransferOut or owned-result `CallBoundary` authority. An owner result still requires actual consuming moves. Region and parent edges cannot be inferred solely from source names or caller annotations.

### RL021 — Hostile constructed IR gets full reverification

Raw KIR verification must validate result-descriptor completeness, ordinal bounds, result type/category, input modes, field/payload steps, exact sealed context, profile admission and all bodies, including unused and recursive bodies. Ordinary SSA checks still validate definitions, dominance, CFG edge shapes, return shapes and instruction types. A well-typed pointer/token is not a verified view.

Reject fabricated parents, duplicate/live reused loan IDs, ended or suspended authority, permission escalation, local/take-backed results, forged field indices, stale partial-parent versions, hidden owner operands, missing end operations, early owner cleanup and forged handoff/result categories. Replacing a result annotation without updating real instructions cannot pass. Unreachable or omitted code follows existing validation policy, not exemption through “never called”.

The shared ownership kernel must track retained results and their explicit input-relative exit summary. Source checkpoints, cursor forks, exact equality, fingerprints and omitted-source replay include those facts and parent suspension. Fresh context construction during raw reverification discards source-invocation/private receipt authority. A supplied `SourceInterface`, “checked” flag, digest, span or restored-path receipt cannot mint result authority. Transformed KIR must reverify; a previous certificate does not authorize a changed contract.

### RL022 — Bounded atomic accounting

Charge signature/result/path traversal, symbolic substitution, CFG loan normalization, parent-chain walks, simultaneous preflight/candidate state and runtime view controls to cumulative bounded ledgers. Count hidden ancestors and all retained results against live-loan/control limits. Paths and parent chains must have bounded depth; acyclic descriptor sharing cannot justify unbounded occurrence expansion. Failed validation preserves ownership state but does not refund spent work.

Use checked counts/size arithmetic and fallible reservation before publication. Quota exhaustion rejects or traps under the existing failure model; it must not omit a relationship, drop a conflict, publish one result of a failed batch or classify an unsupported value as Copy. Existing payload, stack, frame, instruction and output quotas remain active. Logical quotas do not claim a physical-memory sandbox.

### RL023 — Shared ownership composition keeps permission separate

The separate proposed sharing design selects `LocalShared<T>`/`LocalWeak<T>` and `AtomicShared<T>`/`AtomicWeak<T>`, not a general currently executable `Shared<T>`. `-> in h.payload T` retains an explicit shared caller-side loan of the originating strong handle and the reached payload/path. Returned views cannot come from a weak handle directly. Successful upgrade must first establish a live strong owner; a local upgrade inside the callee cannot become the source of an input-relative result.

While that result lives, moving/dropping the originating handle or consuming it for unwrap rejects. Shared read operations such as explicit retain/downgrade remain permitted when the sharing contract admits them. Another strong handle may drop independently; the loaned originating handle still prevents payload destruction. Dropping a view releases no strong count itself. No exclusive payload view is available, even with `inout` on the handle or a current count of one. Copy payload reads produce values rather than returned Copy-storage loans under RL004.

Different strong handles may refer to the same payload; counts and handle names cannot prove disjointness. Atomic counts grant neither payload Share/Transfer nor cross-thread permission to a lexical result. Interior/shared mutation and self-referential shared payloads remain separate, unapproved contracts. This document imposes the loan side of sharing composition; it does not implement reference counting or weak upgrade.

### RL024 — Native and unsafe foreign boundaries

The first admission target is checked synchronous Khan-to-Khan calls. No public Rust `Value` carrier, C import/export, raw native token API or dynamic foreign callback may expose or accept a returned loan under current ABIs. Native/LLVM/MLIR lowering must distinguish view access controls from owner tokens, preserve parent generations and emit checked handoff/end/cleanup operations. Reusing an owned i64 token without its retained permission/lifetime control is not an ABI implementation.

A future safe foreign adapter needs pinned owner storage, explicit loan/control lifetime, generation-safe handle identity, revocation/cleanup on every exit, reentrancy restrictions and a caller contract preventing incompatible access. An unsafe callee's signature alone does not prove its implementation obeys those rules. Unsupported foreign or backend routes must reject before user effects, rather than copy payloads or allocate fake owners to make the signature appear supported. Scalar-only unsafe C operations may coexist only under their existing unsafe noninterference obligations.

### RL025 — Browser and Worker boundaries

Existing production Node resource bindings expose scalar entrypoints, not public loan handles. Internal Wasm support would require a new versioned embedded/sidecar manifest contract and private generation-safe view table. A JS object, BigInt owner token, TypedArray, DataView or linear-memory pointer is not a loan certificate. Never expose raw payload memory that JS may retain, mutate or detach after the lexical loan ends.

Reentrant host calls, memory growth/detachment, callbacks, cancellation, instance poisoning/disposal and traps need explicit adapter rules before admission. No returned view crosses `postMessage`, structured clone, a Worker boundary, Promise/await suspension or host callback retention in this contract. Transfer of an owned message has a separate lifetime and is not view forwarding. Local Node evidence cannot qualify real-browser behavior; a hostile JavaScript host remains outside the ordinary safe-code guarantee.

### RL026 — GPU, async and concurrency boundaries

A synchronous host returned loan cannot escape into Submit/Spawn, a GPU command queue or an abandoned job. Device-address-space views, `gpu.in`/`gpu.inout`, job completion and host/device mapping require separately specified leases tied to authentic submission generations. A device view cannot be presented as a host Buffer or assumed readable because a function returned.

Host mutation remains blocked until completion is known and incompatible leases end; unknown failure retains quarantine. Atomic shared ownership cannot erase that requirement. Dropping/forgetting a job or view does not establish device completion. This proposal supplies neither GPU source syntax nor thread/async lifetime admission and does not relax the existing abstract ownership verifier's borrowed-input escape rejection.

## 7. Independent semantic scenarios

### RL027 — Future conformance must assert external behavior

These are proposed semantic scenarios, **not executed tests**. Build fixtures from each scenario's stated input, acceptance/rejection and output/cleanup facts. Do not use another compiler path or copied resource certificate as the sole oracle. A rule may need several fixtures, and a fixture may exercise several rules. Existing rejection fixtures remain unchanged until an explicitly selected extension is implemented.

Complete proposed positive source scenario:

```khan profile=returned-loans-experiment-0
fn view(in b Buffer<i64>) -> in b Buffer<i64> effects [] { b }
fn main() effects [allocation trap host-io] {
    1 buffer.new let b
    b 0 7 buffer.set
    b view let v
    v 0 buffer.get println
    v drop
    b 0 9 buffer.set
    b 0 buffer.get println
}
```

```output
7
9
```

Expected output is exactly `7\n9\n`. `v drop` frees no Buffer; b stays live until main cleanup. Removing `v drop` while keeping the write rejects under lexical binding lifetime. The explicit experimental profile accepts this signature; ordinary profiles still reject it.

| Scenario | Independent expected behavior | Rules |
|---|---|---|
| Root shared result; read then explicitly end | Accept; selected element equals original value; no new payload allocation and no owner drop at view end | RL004, RL008–RL010 |
| Root exclusive result; write via result, end, read via owner | Accept; owner sees written element; one terminal payload destruction | RL004, RL011 |
| Exclusive input returns shared result | Accept; result can read, cannot write; parent write resumes only after result ends | RL004, RL011 |
| Bare owner result from `take` or local allocation | Existing owned transfer remains legal; exactly one live owner after return | RL001, RL020 |
| Local/private borrowed return omits relationship | Reject as attempted owned return of borrowed input; no local inference exception | RL001 |
| Exported, recursive or mutually recursive body omits relationship | Reject, including unused declaration; recursion cannot infer it later | RL001, RL021 |
| Written root refers to unknown local, `take`, Copy or nonexistent input | Reject before call execution | RL003–RL004 |
| Word `[i64 in Outer -- in arg1.pair.left Buffer<i64>]` | Accept if body forwards that field; first Copy input still occupies ordinal 0 | RL002–RL003 |
| Word annotation uses `arg01` or out-of-range `arg2` | Reject; no canonicalization that silently changes the input | RL003 |
| Dotted parameter name competes with relationship path | Reject declaration; no longest-prefix guessing | RL003 |
| Body returns right field under a left-field annotation | Reject even when both fields have identical Buffer type/length | RL005, RL008 |
| Shape-identical foreign nominal record or forged context | Reject; shape/hash equality alone grants no projection authority | RL004, RL018, RL021 |
| Two shared outputs from same input/path | Accept; ending first leaves second valid and still blocks owner mutation/drop | RL012 |
| Exclusive plus shared outputs overlap | Reject atomically; no partial result publication | RL009, RL012 |
| Two exclusive results select different Pair fields | Accept; write each independently, then end both before whole drop | RL005, RL011–RL012 |
| Exclusive left result; read Copy marker or mutate disjoint right | Accept if actual validated paths are disjoint and initialization permits access | RL005–RL006, RL011 |
| Exclusive left result; read/mutate left via parent or move/drop whole record | Reject while result lives | RL011 |
| Exclusive view supplies nested shared result | Accept; parent write rejects until child ends; parent remains exclusive afterward | RL010–RL011 |
| End/move parent while child lives | Reject; ending child first restores original parent access only | RL011 |
| Bind view to new name; use old name | New binding valid; old binding rejects; no payload move/count change | RL008 |
| `dup`, `over`, `take`, packing or `buffer.drop` applied to a view | Reject; generic `drop` ends only the view | RL008, RL016 |
| Borrow local/temporary owner, including `1 buffer.new view` | Reject; no hidden lifetime extension, even for immediate read | RL010 |
| Return an existing lexical `field.with` or range view | Reject; annotation does not promote lexical controls or invent extent metadata | RL005, RL007 |
| Both branches create a result from the same root/path/permission/parent | Accept authenticated destination normalization; one live result after join | RL013 |
| Branches choose distinct inputs or left versus right | Reject even when actual sample data/addresses compare equal | RL001, RL013 |
| One branch weakens exclusive result; other stays exclusive | Reject unless both supply explicit shared results | RL013 |
| Carry pre-loop view unchanged and read each iteration | Accept; stable loan identity, bounded active-control count | RL014 |
| Create and end an iteration-local result each time | Accept; no outstanding child at continuing backedge | RL014 |
| Replace carried result with fresh result to same path | Reject; no loan-ID reset through loop SSA/branch normalization | RL014 |
| Trap after write through view in nested call | No result published; prior write/output persists; new loans end and owners clean exactly once | RL015 |
| Fail preflight/result-control quota on second of two results | No partial result set or ownership mutation; work remains charged | RL009, RL015, RL022 |
| Valid fixed Buffer projection in unused Copy-bounded generic | Accept universal proof; concrete instances repeat KIR checks | RL017 |
| Unknown T treated as borrowable only after sample Buffer specialization | Reject template; written bounds are insufficient | RL017 |
| Public relationship names private field or hidden result type | Reject interface despite valid private body projection | RL006, RL018 |
| Link old owner-output interface against new view-output implementation | Reject before execution; contract/category/profile/ABI identity differs | RL019 |
| Construct raw KIR with owner Move/TransferOut for borrowed output | Reject; typed operand equality is insufficient | RL020–RL021 |
| Forge parent, ordinal, step, ended loan, category or source span | Reject raw verification; no “checked” metadata bypass | RL021 |
| Returned Shared payload view; retain/downgrade original handle | Accept only sharing-approved shared reads; handle remains loaned | RL023 |
| Drop/move/unwrap originating Shared handle or request exclusive payload result | Reject; counts never grant permission | RL023 |
| Other Shared handle drops while result lives | Payload remains alive through originating loaned handle; view reads remain valid | RL023 |
| Weak input directly supplies payload result | Reject; no live strong owner relationship | RL023 |
| Host/C/JS return, Worker send, async spawn or GPU capture of view | Reject unsupported boundary before publication/effects | RL016, RL024–RL026 |

## 8. Current seams, admission gates and decisions

### RL028 — No surface becomes enabled by this document

The following seams now implement the explicitly selected private subset. These are source and runtime capabilities, not qualification evidence:

| Seam | Implemented contract and remaining boundary |
|---|---|
| AST, parser and signatures | [`ast.rs`](../../src/ast.rs), [`parser.rs`](../../src/parser.rs) and [`check.rs`](../../src/check.rs) retain result modes, exact input ordinals and validated paths. Borrowed word inputs and `field.borrow` require the explicit profile. |
| KIR and raw gate | [`kir.rs`](../../src/kir.rs) represents borrow/move/end and handoff, verifies result categories and source interfaces, and authenticates borrowed branch outputs without promoting owners or weakening root/path identity. |
| Resource kernel and omitted source | [`resources.rs`](../../src/resources.rs), [`ownership.rs`](../../src/ownership.rs) and [`dead_resources.rs`](../../src/dead_resources.rs) preserve result provenance, parent suspension, disjoint paths, cleanup and exact loop-carried controls. Diverging alternatives cannot erase the continuing branch's affine obligations. |
| Generic/module authority | [`generics.rs`](../../src/generics.rs) and [`modules.rs`](../../src/modules.rs) preserve declared relationships, public path visibility, universal template checks and actual import authority. General ownership binders remain excluded. |
| Package identity | [`returned_loan_identity.rs`](../../src/returned_loan_identity.rs) and [`package.rs`](../../src/package.rs) bind normalized relationships into profile-specific contracts and source-package locks. This is not a separately qualified foreign binary-linking protocol. |
| Reference execution | [`eval.rs`](../../src/eval.rs) uses affine controls distinct from owners. Weak target storage grants no lifetime or cleanup authority. Cross-root alias checks inspect the current initialized subtree, so detached fields leave the footprint and newly installed fields enter it. The allocation-free membership walk charges work and rejects depth beyond 128. |
| Native and MLIR | `returned-loans-native-v2` and `returned-loans-mlir-v2` select [`native.rs`](../../src/native.rs), [`mlir.rs`](../../src/mlir.rs) and the native runtime's retained controls, atomic result handoff, record synchronization and terminal cleanup. CLI staging includes every required runtime module; the MLIR path runs pinned LLVM22.1.8 tools, not a fallback. |
| Wasm and safe host envelope | Schema7 `returned-loans-wasm-v2` requires nested `returned_contract.version = 2` and binds descriptor layout and relationship hashes. Old ABI names or version1 reject even when the manifest and embedded record agree. [`wasm-runtime.mjs`](../../web/wasm-runtime.mjs) exposes only call/snapshot/dispose; views never become public host values. [`returned-consumer.mjs`](../../web/returned-consumer.mjs) requires zero owner/root/view resources after a scalar entry. |

Native and Wasm processing use `khan_returned_handoff_v2`. Handoff path length counts steps, not wire cells. Each record-field step occupies two i64 wire cells, `[0, field ordinal]`; tag 1 reserves shared payload and all nonzero tags reject before any owner/control mutation. Readers must validate the whole bounded transaction before committing authority changes. Existing path, work and transaction ceilings remain unchanged; size/work calculations charge both cells per step. Unrelated returned borrow/end/tick/record and octet symbols remain unchanged, as does `returned-loans-records-v1` storage. There is no old-handoff fallback or ABI shim.

Scoped execution has exercised source/KIR/dead-source/identity/package/reference consumers and actual native/MLIR/Wasm code. Two standalone examples produce exactly `7\n9\n` and `11\n22\n` through reference, native LLVM, selected text-MLIR and production Wasm loading. Backend tests additionally observe zero terminal resource counters and whole-record partial-field restoration. These runs are not a real-browser returned-loan matrix, independent review, full rule coverage, public ABI or whole-compiler qualification.

The tagged-path migration also executes an independent source with an ordinary
field named `payload`, nested projections, exclusive-to-shared weakening and two
input origins. Reference, actual native LLVM, pinned text-MLIR and the production
Wasm host print `31\n37\n0\n53\n`; native and Wasm consumers observe zero retained
controls/storage. One actual Chrome155 observation runs standalone, mixed Buffer/
Text/scalar and locked-package modules and rejects stale ABI, relationship version
and processing-import cases before output. The mixed module uses 32 supported
imports. Schema7 derives its declaration bound from its complete exact signature
inventory; older schema bounds and unknown/duplicate/signature rejection stay
unchanged. These are scoped observations, not broader browser qualification.

Ground and symbolic signature inputs are borrowed during result parsing; no
per-output full input conversion is required. Before reserving tagged path
storage, standalone parsing cumulatively charges root matching, both segment
visits, actual step bytes and field lookup through the existing bounded work
currency. Module/recovery parsing uses its existing counter. No independent
metadata ceiling or larger default budget is added. KIR call lowering borrows
signature relationships rather than deep-copying paths. Reference calls precharge
result inventory scans, including None slots, before callee effects.

Reference execution admits every function/structured-block frame against
`min(RunLimits.max_control_frames, 128)` before entering the frame. The independent
call-depth and step budgets still apply. Exhaustion reports R101 and unwinds
existing owner/loan guards; it does not grant an extra frame or extend a view.
An actual nested-I/O program rejects with a one-frame budget and releases its
eight-byte buffer once; a two-frame budget prints `7\n` and releases once.

The separate non-executable shared-affine verifier now checks immutable strong
payload result paths and readonly forwarding of actual payload views. Sealed
typed projections preserve exact original input ordinals, selected payload
chains, parent controls and caller regions. Source exits use canonical
`source_returned_borrows` facts rather than duplicating generic exit summaries.
This proof boundary accepts constructed authenticated typed KIR only; it does not
enable the proposed payload spelling or executable handoff tag. See
[shared ownership section 1.6](shared-ownership.md#16-source-bound-returned-payload-loans-and-readonly-forwarding).

Still required: executable Shared/Weak payload composition, general regions,
returned ranges, variant/device projections, async/Worker/GPU/FFI transfers,
richer host adapters, full rule-to-fixture coverage, independent review and
broader target qualification. Existing lexical view profiles remain separate.
No source sharing or concurrency syntax is enabled by this extension.

That list describes this extension's own profile boundary, not the absence of
separately admitted implementations. The distinct
[`shared-ownership-experiment-0` contract](shared-ownership.md#18-private-executable-source-sharing)
implements its supported Shared/Weak payload composition, explicit tagged
strong-payload loans and joint-case source lifetime summaries on its selected
routes. Those capabilities do not widen `returned-loans-experiment-0`,
schema7, its native/MLIR v2 contracts or any foreign/async interface.

The owner has selected universal explicit relationships, not approved every detail above. Review must decide the proposed result spelling and borrowed-word grammar; `field.borrow` versus another explicit retained projection form; the no-dotted-parameter restriction; strict public-field exposure rather than opaque private paths; lexical rather than inferred last-use cleanup; and the containing profile/interface/lock/ABI version. These are explicit adoption decisions, not unspecified ownership behavior: this document gives one complete conservative choice for each.

General regions, references to Copy storage, dynamically chosen input/path relationships, returned ranges, variant/device projections, general non-Copy binder bounds, shared mutation, self-referential owners, custom destructors, recoverable exceptions and foreign/async returned-loan protocols require additional reviewed contracts. They must remain rejected rather than guessed. Implementation admission requires positive/negative source and hostile-IR fixtures with independent expected behavior, checked cleanup and target-specific evidence; design selection alone changes none of the current profile guarantees.
