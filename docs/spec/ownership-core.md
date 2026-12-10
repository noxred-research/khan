---
normative: true
language_profile: affine-ir-experiment-0
date: 2026-10-11
---

# Abstract affine ownership verifier

`src/ownership.rs` implements a flow-sensitive verifier for an explicit resource IR. `verify(&OwnershipProgram, &VerificationLimits)` checks programs without interface resources; `verify_with_inputs` also checks explicit Owned, Shared and Exclusive parameter assumptions. Both return an immutable `ValidatedOwnershipProgram` or a diagnostic containing a stable code, block ID and operation index.

The [source buffer profile](resources.md) now lowers parser/type-checked `Buffer<i64>` programs into this verifier, and the reference interpreter executes their ownership/cleanup contracts. The same typed SSA now drives native LLVM and resource-Wasm code generation; [compiled buffers](buffer-backends.md) describe the opaque token/cleanup contract. This is partial P003 implementation evidence, not a guarantee for every proposed Khan feature. The verifier itself does not allocate actual memory, submit GPU work, create threads or prove a runtime implementation sound; asynchronous operations below remain abstract-IR-only.

The separate [shared-ownership contract](shared-ownership.md) specifies distinct
`LocalShared`/`LocalWeak` and `AtomicShared`/`AtomicWeak` families, explicit retain,
immutable payload access, two-phase destruction and count ordering. Its private
`shared-ownership-experiment-0` original-source pipeline now implements immutable
payload views and explicit tagged returned-payload relationships on its selected
reference, native LLVM/MLIR, checked-ORC, Wasm and package routes. Raw abstract
witnesses and earlier profiles do not inherit that execution authority. Source
CPU tasks/channels, GPU sharing and public C exposure remain separately gated.

Here, Shared/Exclusive interface modes still describe caller-owned loans;
private Rust `Rc`/`Arc` storage creates neither a source shared owner nor mutation
permission. Ordinary earlier synchronous profiles still reject borrowed results.
The separate [returned-loan experiment](returned-loans.md) implements explicit
input-owner relationships for its selected record/Buffer/immutable octet subset.
Shared-payload loans belong to the distinct sharing profile and do not reinterpret
the returned-loan experiment's older identities or ABI.

## Identity and state

`Place`, `Region`, `LoanId`, `JobId` and `BlockId` are distinct typed identifiers. Places hold allocation access/ownership bindings, not raw addresses. Allocation identity distinguishes interface inputs from operation results; operation results include block, operation index and result slot. The verifier tracks initialization, region and declared Transfer/Share capabilities and prevents another live allocation from reusing that identity. Reusing a place after its previous owner is dropped is allowed; this does not reuse the previous allocation identity. A loop may allocate/drop an allocation each iteration if the backedge returns to the same abstract state.

Interface inputs are explicit preconditions rather than fake Allocate operations. Owned inputs must be consumed or transferred out. Shared/Exclusive inputs remain caller-owned and cannot be consumed, dropped or returned as owners. Shared inputs cannot be written or reborrowed exclusively. Input assumptions are retained in the immutable certificate. The source pipeline verifies every closed-module callee body and establishes its argument contract at each call; a standalone abstract-IR witness does not establish that a foreign caller supplied truthful metadata.

Typed record roots have an aggregate obligation distinct from every constituent allocation. Their identity includes the authentic input, CFG operation or source-event origin; a record root is not an alias for its first buffer leaf. Record state retains its sealed shape, lifetime and logical initialization independently of leaf storage. Abstract PathTake, PathInit and PathReplace preserve this parent obligation when the first or all leaves move. These operations are verified in raw ownership IR and typed KIR; only separately admitted source profiles grant syntax and runtime execution.

Logical initialization covers Copy fields and empty subrecords as well as resource fields. A uniform full/empty state with bounded subtree exceptions avoids expanding shared Copy descriptor graphs. Checked record paths bind the exact nominal root and sealed type context; invalid fields and foreign handles reject. Initialization facts are immutable staged values, with charged traversal, scratch and simultaneous old/new metadata. Exact equality and hashing compare stored facts for checkpoints. Charged semantic equality, absence queries, subtree snapshots and subtree installation compare logical fields without changing that exact identity contract. Such comparisons cannot grant allocation, loan, source or loop authority. [Shape tests](../../tests/partial_shapes.rs) exercise these boundaries.

Loans and abstract job leases retain validated root-relative record paths. Different record siblings are disjoint; prefixes overlap descendants. Copy-storage footprints remain significant even with no buffer leaves. A failed job invalidates its written paths, and path-scoped reinitialization cannot restore another hole. Dropping an owner can leave only its leased constituent allocations and required root metadata retained. Scoped regions cannot close while these obligations remain. [Kernel tests](../../tests/partial_ownership.rs) cover path conflicts, Copy holes, selective retention and cumulative limits. These asynchronous paths remain abstract-IR-only.

`Region(0)` denotes runtime-owned heap storage, not a lexical caller stack. `BeginRegion` enters a nested lexical storage region. `EndRegion` must close the most recent region and is rejected while that region contains any retained allocation or a loan scoped to it. Root region zero cannot be explicitly ended. Scoped storage therefore cannot be freed while an abandoned asynchronous task may still access it.

Capabilities are inputs from trusted type lowering. The primitive buffer extension supplies its `i64` element capabilities; the separate authenticated type-context and sharing pipelines derive their declared supported capabilities and universal bounds. None of those facts alone grants source cross-thread publication. Abstract `Spawn` requires Share for read-only captures and Transfer for exclusive captures; atomic reference counting is not inferred to make arbitrary payloads Share. This verifier checks declared capability requirements, not a trait implementation or foreign library's truthfulness.

## Storage presence and atomic field transitions

Storage presence is distinct from readable initialization. A moved field is absent; a failed asynchronous output still has storage and ownership obligations. Reinitialize restores readability only for present storage. PathInit requires a wholly absent subtree, not merely an unreadable or partly initialized one. Copy fields and empty records participate in both masks.

PathTake requires a complete present field. It detaches owning leaves into an authenticated output obligation, marks the parent path absent, and retains the parent root, region and disjoint siblings. Copy outputs have no resource Place; typed KIR supplies their value/type authority. PathInit installs a complete unique compatible incoming owner into an absent slot. PathReplace requires a present initialized target and retires only its old subtree. Typed inputs retain exact sealed context; the legacy untyped Buffer allocation path is the explicit primitive fallback. Borrowed parents cannot be destructively updated without a separate restoration protocol.

All three operations preflight permissions, path/type/region, physical leaf uniqueness, output places, root quota and simultaneous original/candidate/mask metadata. Failed attempts preserve resource facts and successful source-event retirement; spent invocation work remains charged. Replacement retains parent declaration identity and disjoint loans/job footprints. These are abstract transitions, not promises that an allocator or foreign process can recover from arbitrary memory failure. [Kernel transitions](../../tests/partial_transitions.rs) and [subtree facts](../../tests/partial_subtrees.rs) exercise the production operations.

Typed KIR extraction defines both a new parent SSA version and a child value. Installation/replacement define a new parent version and consume their incoming owner once. Removing cleanup, reading an absent field, or reusing a consumed parent/incoming value rejects. A bounded iterative graph over actual phi-alias classes rejects any alias cycle containing a partial parent transition, including replay through intermediate block parameters. Genuine consuming predecessor moves support tested restored conditional results. [KIR cases](../../tests/partial_kir_transitions.rs) check both boundaries. Numeric root revisions, correlated branch masks and authentic replacement-backedge receipts remain required; ordinary exact backedge policy is not relaxed.

Abstract partial-record operations grant no backend authority by themselves. Separately admitted source profiles select their initialized native/MLIR/Wasm layouts, storage contracts and executable identities. Constant evaluation and older profile/cache routes retain their own explicit refusals; no source spelling or artifact ABI follows merely from these abstract operations.

## Operations

| Operation | State transition |
|---|---|
| Allocate | Create an initialized allocation and unique owner at an empty place in an active region. It represents allocation plus initialization, not uninitialized raw storage. |
| Move | Transfer the owner to an empty place; reject a moved/dropped source or any outstanding loan/lease. |
| Access | Check initialized storage and access compatibility. Reads may coexist with shared loans/read leases; writes require exclusivity. |
| PathTake | Extract a complete validated field into a child value and a new parent SSA/place version; leave a real absence and preserve the aggregate obligation. |
| PathInit | Install a complete incoming value into genuinely absent storage, after full atomic preflight. |
| PathReplace | Atomically install a complete incoming value into present initialized storage and retire only the old target obligations. |
| CheckLive | Validate availability of a deferred named reference. This grants no read, borrow, initialization or consumption permission; its subsequent operation must establish that permission. |
| AccessPath | Validate an owner-relative or view-relative record path and check its initialization and access compatibility. Copy fields and empty record storage have logical facts even when they contain no resource leaves. |
| Drop | Consume the owner. Lexical loans block drop. Asynchronous leases retain the allocation independently, so owner drop may defer release. This primitive models buffer storage, not arbitrary user destructors. |
| DropIfLive | Compiler-generated lexical cleanup: drop an owner if still present, otherwise do nothing. It does not relax explicit source accesses or drops. Borrowed inputs are not eligible for owner cleanup. |
| TransferOut | Consume an initialized, unloaned root-heap owner into the return set before cleanup. Borrowed inputs and scoped allocations cannot escape this way. |
| CallBoundary | Under a checked synchronous callee contract, consume unique owned arguments and introduce unique initialized result identities. A result may physically be a transferred argument; the abstract identity does not assert a new allocation. Foreign/dynamic-call contracts are not implemented by the source profile. |
| Borrow / EndLoan | Create or end a named shared/exclusive loan. Its region cannot outlive the allocation region. Conflicting loans and leases are rejected. |
| AccessLoan | Shared loans permit reads only; exclusive loans permit reads/writes. All subsequent acquisitions respect these outstanding permissions. |
| Submit / Spawn | Atomically acquire shared input and exclusive output leases after checking every operand. Duplicate exclusive operands and read/write overlap are rejected. Repeated identical read inputs share one allocation lease. |
| Complete | Consume a confirmed-success job, release its leases and mark outputs valid. The event's authenticity and actual device/thread completion are obligations of runtime lowering. |
| Fail, completion known | Release the job's leases and invalidate outputs. Explicit Reinitialize is required before reading those outputs. |
| Fail, completion unknown | Retain all leases and mark outputs invalid; resources remain quarantined. A later known-failed completion can release them. Complete cannot turn an uncertain failure into successful data. |
| Abandon | Consume only the user-visible job handle. It does not release leases, authorize host mutation or establish completion. Runtime completion operations may still settle the job by its identity. |
| Reinitialize | Restore valid initialized buffer contents only when no loan/lease conflicts; it cannot bypass a pending write or unknown completion. |

Job IDs are logical IR bindings, not raw reusable driver event numbers. A future runtime must associate completion with the correct submission generation. This verifier cannot authenticate a stale or forged external completion event from a driver callback; such a callback must not be lowered to Complete without the required evidence.

## Control flow and exits

A program has explicit basic blocks and Return, Goto or nondeterministic Branch terminators. All target blocks must exist and IDs are unique. Before verification, unreachable blocks must be removed; they are rejected rather than silently exempted from resource analysis.

The worklist records one incoming abstract state per block. Continuing backedges require exact owner, initialization, loan, job and region agreement. Acyclic joins may reconcile unique unaliased owner alternatives with matching ordered topology, initialization and capabilities. Compiler-lowered consuming result interfaces bind this correspondence to actual predecessor moves; surviving external identities and all loans, jobs and borrowed inputs remain exact. Raw abstract programs without those interfaces have a stricter fresh-owner correspondence. Irreducible cycles retain exact agreement. These rules admit the [tested whole-owning alternatives](../../tests/owning_joins.rs) without arbitrary renaming at loops or protected joins. The verifier does not prove termination or count dynamic loop iterations.

Return requires consumed or transferred-out owners, ended lexical loans, closed lexical regions, and completed or explicitly abandoned job handles. Shared/Exclusive interface inputs remain caller-owned at exit and must not have outstanding asynchronous leases. An abandoned job may retain owned root-heap allocations after Return; the exit summary separately reports retained allocations, returned allocations, pending jobs and quarantined jobs. This is intentional safe retention under the assumed runtime contract, not a promise of leak freedom or physical resource reclamation. An outstanding scoped allocation cannot take this exit because its lexical region cannot close.

## Diagnostics and verification budgets

| Code | Meaning |
|---|---|
| O001 / O002 | Invalid CFG structure / unreachable block |
| O100 | Uninitialized, moved, dropped or ended owner/loan |
| O101 | Conflicting loan/access/lease or overlapping exclusive arguments |
| O102 | Invalid region lifetime, ordering or escaping resource |
| O103 | Duplicate live identifier, overwritten owner or reused retained allocation |
| O104 | Invalid output needs explicit reinitialization |
| O105 | Invalid job lifecycle or unsupported success transition |
| O106 | Missing cross-thread payload capability |
| O107 | Attempt to consume, drop or return a borrowed interface input |
| O200 | Join/backedge resource-state disagreement |
| O201 | Unclosed resource at Return |
| O300 | Deterministic verification budget exhausted |

Defaults for the standalone verifier: 4,096 blocks, 100,000 verification work units, 4,096 live allocations, 4,096 loans, 4,096 pending jobs and 128 active regions including the root. Static operations and operands, CFG reconciliation, and actual record-path validation, initialization queries and updates share one cumulative work allowance per verifier invocation. Forking a cursor does not reset this allowance. Path-work accounting is excluded from semantic state equality and fingerprints; exhaustion preserves resource facts and source-event history while retaining the spent work. Source cursor actions also charge their existing cumulative action and metadata-copy budgets before publication. Input counts are checked against the live-resource budget. Source lowering supplies its compilation step/stack budgets for the corresponding verifier limits. Counts use checked arithmetic. The limits bound this verifier's accepted IR workload; they are not a process-memory sandbox.

Tests in `tests/ownership.rs` cover moves, double drop, shared/exclusive aliases, nested regions, escaping loans, two submissions sharing reads, overlapping writers, abandoned jobs, retained allocation release, unknown-completion quarantine, output reinitialization, cross-thread capabilities, joins, loop backedges and resource budgets. `tests/resources.rs` additionally exercises source calls, explicit input assumptions, returned owners, conditional cleanup and borrowed-input escape rejection through the real pipeline. The sealed certificate has a compile-fail forgery test. These executed cases are implementation evidence for the implemented subset, not a mechanized proof or full P003 completion.

The [finite heap-owner/loan correspondence model](ownership-model.md) explores
637 bounded straight-line states and 14,635 typed states (handle tokens and
returned-loan views), runs branch/join and loop programs over every
straight-line state, and compares every modeled action, join and backedge with
this production verifier, including a mutation canary for each construct. It
contributes tested bounded correspondence only; its explicit exclusions leave
the broader formal model and independent proof/review milestone open.
