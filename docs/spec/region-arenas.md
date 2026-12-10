---
normative: false
status: proposed-design
date: 2026-11-14
---

# Region arenas, promotion and unsafe capabilities — proposed contract

This document specifies the proposed region (arena) storage facility of ADR-K005 and its
K005-AC02 criterion, and the executable Rust host component that implements the runtime half:
`runtime/region_arena.rs`, published as `khan::shared_runtime::region`, with the closed-carrier
promotion in `runtime/shared_payload.rs`. It is **Proposed**, not accepted: no ADR changes state.
It does not enable Khan source regions, syntax, KIR instructions or any backend ABI. Source
admission needs the checker patch listed in [Source boundary](#source-boundary). Nothing here
completes P003, K004, K005 or the original goal, and "tested" below means local runtime evidence only.

The design is deliberately conservative. Where a Rust-level guarantee (a borrow, a trait bound, a
`const` assertion) can reject a misuse at compile time, it does; every escape from that guarantee is
an explicit, audited, `unsafe` or lifetime-erasing capability. It reuses, and does not redo, the
[local/atomic Shared and Weak runtime](shared-runtime.md); the
[abstract region verifier](ownership-core.md#identity-and-state) is the correspondence model.

## 1. Vocabulary

| Term | Meaning |
|---|---|
| Region | One `Region` value: chunked bump storage plus an ordered destructor list. Not `Send`, not `Sync`. |
| Arena value | A value placed in a region. It is initialized at placement and destroyed at most once. |
| Arena loan | A reference (`&`, `&mut`) to an arena value. Its lifetime is a borrow of the region. |
| Registration order | The order in which a destructor-bearing value was registered (placement; for an uninitialized slot, initialization). |
| Generation | A counter incremented by `reset`. A raw loan records the generation it was issued in. |
| Promotion | Copying an arena value into independently owned storage (heap, `Box`, shared handle). |
| Capability | An operation that erases a region bound or relies on a caller-supplied proof. §6. |

## 2. Allocation classes

The safe surface admits exactly three kinds of placement. A value is never moved after placement:
chunks are never reallocated, so an arena loan is stable until the region is reset or dropped.

| Class | API | Bound | Destructor |
|---|---|---|---|
| Owning | `alloc`, `try_alloc` | `T: 'static` | registered iff `T` has drop glue |
| Pod | `alloc_pod`, `try_alloc_pod` | `T: 'r` (may borrow the region) and **no drop glue**, a compile-time assertion | none exists |
| Slot | `alloc_uninit` then `UninitSlot::write` | `T: 'static` | registered when the slot is initialized |

**Why two classes.** Values are destroyed in reverse registration order, so a destructor can only
safely read values registered *before* it. Rust cannot express that for a value holding loans of its own
region (a `Cell` can back-patch a reference to a later value). The rule therefore removes the problem:
a value with a destructor may not hold any region loan (`'static`), and a value that holds region
loans (including cycles through `Cell`) may not have a destructor. The remaining combination, a
destructor that borrows the region, is the `BorrowingDestructor` capability (§6).

**Limits and failure.** `RegionLimits` bounds chunk bytes, objects (including zero-sized ones), and
retained audit records; defaults are 64 MiB, 1,048,576 objects and 1,024 records, with a 4,096-byte chunk
preference. `try_*` checks state and every quota, and reserves storage and the destructor-list entry
**before** the value moves in; a refusal returns `Rejected { error, value }` with the value
unchanged and undestroyed. Errors are `ObjectQuota`, `ByteQuota`, `Allocation`, `Destroying`,
`InvalidLimits` (zero ceiling), plus the capability errors in §6. The infallible `alloc`/`alloc_pod`
follow the SH-19 policy: refusal is a terminal trap (stderr `region arena: quota-exhausted` or
`region arena: allocation-failure`, process abort), the incoming value is forgotten rather than
destroyed, and no earlier destructor runs.

## 3. Escaping loans reject (K005-AC02, first half)

| # | Rule | Rejected at | Evidence |
|---|---|---|---|
| E1 | A loan does not outlive its region (scope end, early drop, move of the region) | compile time (E0597, E0505) | `tests/region_arena.rs::escaping_loans_…` cases `loan_outlives_region`, `region_dropped_under_loan`, `region_moved_under_loan` |
| E2 | `reset` requires `&mut Region`, so no loan survives it | compile time (E0502) | `reset_under_loan` |
| E3 | A loan cannot be returned out of the scope that owns the region, nor stored in a longer-lived collection | compile time (E0515, E0597) | `returned_from_function`, `stored_in_longer_lived_collection` |
| E4 | A loan (or any non-`'static` borrow) cannot be placed in an owning value | compile time (E0597) | `loan_into_owning_value`, `borrowed_local_into_owning_value` |
| E5 | A value with drop glue cannot take the pod path | compile time (E0080, post-monomorphization assertion) | `drop_glue_requires_the_pod_path` |
| E6 | A borrowing value cannot be promoted: `Promote: 'static` | compile time (E0478) | `promote_of_a_borrowing_value` |
| E7 | A region, a raw loan and every value in the region stay on one thread (`!Send`, `!Sync`) | compile time (E0277) | `region_is_not_send`, `region_is_not_sync`, `raw_loan_is_not_send` |
| E8 | A raw loan from another region, or from before a `reset`, never resolves | run time (`ForeignLoan`, `StaleLoan`) | unit test `raw_loans_are_audited_checked_and_die_with_their_generation` |
| E9 | Capabilities that rely on a proof require `unsafe` | compile time (E0133) | `resolve_requires_unsafe`, `borrowing_destructor_requires_unsafe`, `assume_init_requires_unsafe` |

The cases are compiled with the actual `rustc`; a case counts only when the error code matches.
**Correspondence with the abstract verifier.** The model in [ownership-core](ownership-core.md)
(`BeginRegion`/`EndRegion`, scoped `Allocate`, `Borrow` with a region, `TransferOut`) already rejects the
same escapes with `O102` (loan claiming a longer-lived region, region closed over retained storage,
scoped storage transferred out) and `O101` (storage destroyed under a live loan).
`abstract_region_verifier_rejects_the_same_escapes_the_runtime_rejects` runs these through the public
verifier next to the legal promotion sequence (read the scoped value; allocate a root-heap owner; drop
the scoped owner; end the region; transfer out only the heap owner). It is a consistency check of two
independent artifacts, not a proof that they agree on every program.

## 4. Promotion (K005-AC02, second half)

`Promote` is the single promotion trait: `trait Promote: Sized + 'static { fn promote(&self) -> Self }`.
The helpers `promote`, `promote_boxed`, `promote_shared` (`LocalShared`) and `promote_atomic`
(`AtomicShared`, `Send + Sync`) apply it to a loan.

| # | Rule |
|---|---|
| P1 | **Exact copy.** The result is equal to the source. Scalars are copied bit for bit (NaN payloads and signed zero included); text, byte and buffer contents, element order, tuple/array/option shape are reproduced; the copy has its own storage and shares no mutable state with the source. |
| P2 | **Independence.** Mutating or destroying the source (including region `reset` and drop) never changes the copy; the copy's destructor runs exactly once, when its new owner drops it. The region still destroys the original exactly once. |
| P3 | **No borrow survives.** `'static` makes a promoted value unable to hold a region loan (E6). |
| P4 | **Shared handles retain.** Promoting a `LocalShared`, `LocalWeak`, `AtomicShared`, `AtomicWeak` (or the closed-carrier `LocalStrong`, `LocalWeak`, `AtomicLocalStrong`, `AtomicLocalWeak`, `AtomicStrong`, `AtomicWeak`) retains it: the copy names the identical payload and keeps it alive after the region is gone. Handles are never duplicated without a count and never stolen from the arena slot. |
| P5 | **Closed carriers.** `Payload::promote(limits)` deep-copies an immutable `shared_payload` tree: schema identities, scalar bits, text/bytes/buffers, aggregate shape and active variant tag are reproduced and every shared edge is retained. Admission against `Limits` precedes the first allocation. Traversal is iterative (verified on a 30,000-deep record chain with a 256 KiB stack). A refusal (`NodeLimit`, `ByteLimit`, `Allocation`, …) leaves no copy, releases every retain already made and leaves the source unchanged. |
| P6 | **Cost model.** Promotion is a copy, O(size of the value); it never moves the arena original and never invalidates loans of it. |
| P7 | **Failure.** `Promote::promote` is infallible and follows the SH-19 allocation policy of the host allocator; the closed-carrier form returns a typed error. An implementation must not recurse without bound. |

Only types with an explicit `Promote` implementation are promotable: scalars, `bool`, `char`, `()`, `String`,
`Vec`, `Box`, `Option`, arrays, tuples up to four, the host shared/weak handles and the closed-carrier handles.
`Clone` is deliberately not used: a `Clone` that is not a structural copy, or that captures a loan, would
make "promotion" unsound. A user type opts in by implementing `Promote` for a `'static` type.

## 5. Destruction order, reset and cycles (K005-AC01/AC03 contribution)

| # | Rule |
|---|---|
| D1 | Every registered value is destroyed **at most once**, and exactly once when control reaches region drop or `reset` without an abort. |
| D2 | **Order.** Values are destroyed in **reverse registration order**. A value placed by `alloc` registers at placement; a slot registers at `write`/`assume_init`; pod values and values without drop glue register nothing. |
| D3 | **State.** While destructors run the region is `Destroying`: every allocation and capability is refused (`Destroying`). |
| D4 | **Unwind.** A destructor that unwinds aborts the process (`region arena: destructor-failure`); remaining destructors do not run, no storage is freed early, and nothing is retried (SH-18). |
| D5 | **Reset.** `reset(&mut self)` runs D2, keeps the first chunk, frees the rest, zeroes object counts, increments the generation and reopens the region. Retained audit records stay. No destructor runs twice. |
| D6 | **Drop.** Region drop runs D2 and then frees every chunk. Storage is released only after the last destructor returned. |
| D7 | **Not guaranteed** after abort, process exit, nontermination, `mem::forget` of the region or intentional leak; memory safety must not depend on it (K005 boundary). |
| W1 | A shared handle placed in a region is one strong or weak obligation destroyed at its registration slot (D2). Its payload is destroyed there only if that was the last strong handle, by the existing two-phase rule (SH-17); otherwise the payload outlives the region. |
| W2 | A **Weak** edge breaks a cycle: dropping the arena's strong handle destroys the payload and every payload reachable only through it, and every outstanding `upgrade` returns `None`. |
| W3 | A **strong** cycle is not collected, with or without a region: after the region dies, the payloads stay alive until the cycle is broken explicitly. This is the documented safe leak (SH-20); the region does not break cycles and a region never destroys a shared payload other than by releasing its own handle. |
| W4 | Dead weak control blocks follow the existing implicit-weak rule; the region adds none. |

Evidence: unit tests `destruction_is_reverse_registration_order_exactly_once`,
`reset_destroys_in_order_reuses_storage_and_advances_the_generation`,
`a_final_release_destroys_its_payload_at_the_handles_place_in_the_order`,
`weak_edges_break_cycles_and_strong_cycles_survive_the_region_until_broken`,
`a_destroying_region_refuses_storage_and_capabilities`, and the child-process test
`a_destructor_that_unwinds_aborts_without_resuming_cleanup`.

## 6. Unsafe capabilities and audit hooks

Every capability is explicit at the call site, carries a caller-supplied static `site` label, and writes
an `AuditRecord { sequence, region, generation, capability, site }` **before** it acts. A refused or
failing attempt is recorded too; a state error (`Destroying`) is refused before recording. Sequences start
at zero and never reset, even across `reset`. The log is bounded by `max_audit_records`: a use that would
overflow it is **refused** (`AuditQuota`), never performed unaudited. An optional synchronous hook
(`set_audit_hook`) observes each retained record before the capability acts; the hook must not call
`set_audit_hook`. Safe operations are never audited.

| Capability | Entry point | Unsafe? | What the caller promises or loses | Runtime check |
|---|---|---|---|---|
| `RawEscape` | `Region::escape_raw` | safe, audited | The returned `RawLoan` carries no lifetime, so E1–E3 no longer apply to it. | Address must lie in this region's used storage (`ForeignLoan`); zero-sized values are refused (`ZeroSized`). |
| `RawResolve` | `unsafe Region::resolve` | `unsafe` | The loan came from `escape_raw::<T>` of a live `T`, and no `&mut` to it is live or used. | Region identity (`ForeignLoan`) and generation (`StaleLoan`); region must be open. |
| `UninitStorage` | `unsafe UninitSlot::assume_init` | `unsafe` | The storage behind `as_mut_ptr` holds a fully initialized valid `T`. | Registration is reserved at `alloc_uninit`, so initialization cannot fail or reorder the list; an unused slot destroys nothing. |
| `BorrowingDestructor` | `unsafe Region::alloc_borrowing` | `unsafe` | `T`'s destructor reads no region value allocated after `T`, no storage after it is freed, and does not re-enter the region. | Re-entry sees `Destroying`. |

`RawLoan` is `Copy` and `!Send`; it grants no access by itself, and the pointer it holds derives from the
chunk allocation, not from the shared borrow it came from. Using a raw loan to read while a `&mut` of the
same value is live is undefined behavior; the capability list is the audit surface for that obligation.

## 7. Verification evidence and limits

* `runtime/region_arena_tests.rs` (15 unit tests; the standalone harness compiles
  `runtime/shared_ownership.rs` alone) and `tests/region_arena.rs` (9 tests: 16 actual-`rustc` rejection cases and
  a passing control, two child-process terminal traps, the abstract-verifier correspondence, closed-carrier promotion
  exactness and depth, audit coverage).
* Miri (`nightly-2026-08-01`, strict provenance, with and without tree borrows, default leak check) passes all 15
  unit tests, including the Weak-cycle, reset, uninitialized-slot and raw-loan cases.
* This is local, single-process, single-thread evidence. It does not qualify an allocator, a sanitizer matrix, a
  target or a platform, and it covers no concurrent schedule: regions are thread-confined by construction.

## Source boundary

The runtime does not admit source-level regions. The reserved checker/KIR/ownership files (owned by the CPU
agents) need the following **exact patch** before a Khan source profile can use it; none was made here:

1. `check/**` and `check.rs`: a profile flag and word forms for a lexical region scope (`region { … }`), arena allocation
   inside it, a promotion word that requires a `Promote`-capable (closed, loan-free) type, and the capability words,
   each rejected without an explicit effect row entry (`unsafe-contract`).
2. `kir.rs`/`kir_bottom.rs`: instructions `RegionBegin`, `RegionAlloc`, `RegionPromote`, `RegionEnd` carrying a region
   identity, mapped one-to-one onto the existing abstract `BeginRegion`, scoped `Allocate`, a root-heap `Allocate` after a
   read `Access`, and `EndRegion`.
3. `ownership.rs`: no new rule is required for E1–E4 and legal promotion (the cases in §3 already hold); it needs
   the `Borrow` region argument to be derived from the lexical region instead of caller-supplied, and a
   source-level mapping of D2 (reverse order cleanup of region-scoped owners, already the rule for lexical owners).
4. `eval.rs`, native, Wasm and MLIR routes stay unchanged until a dedicated ABI for region values is specified;
   nothing here defines one.
