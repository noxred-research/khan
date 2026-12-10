---
normative: false
language_profile: affine-ir-experiment-0
date: 2026-10-14
---

# Finite heap-owner and loan correspondence model

`examples/ownership_model.rs` independently defines a finite transition system and compares every explored action with the production `ownership::verify` entry point. It is a local, executable contribution to P003-T06. It is **tested bounded correspondence**, not an unbounded progress/preservation proof, independent approval, source-language soundness, or runtime memory safety qualification.

## State and rules

The model has three owner-binding places, three reusable abstract allocation labels, two loan identifiers, and the heap region only. A place is empty or names one allocation. A loan is absent or records an allocation and shared/exclusive permission. Allocation labels represent current storage identity; reuse after destruction does not assert that concrete addresses or production operation identities repeat.

| Rule | Precondition | Transition |
|---|---|---|
| M01 Allocate | Destination empty; unused allocation label available | Introduce one initialized heap owner. |
| M02 Move | Source owns storage; destination empty; no loan on storage | Remove source binding and install the same allocation at destination. |
| M03 Owner read | Live owner; no exclusive loan on storage | State unchanged. |
| M04 Owner write | Live owner; no loan on storage | State unchanged. |
| M05 Drop | Live owner; no loan on storage | Remove binding and retire the allocation. |
| M06 Shared borrow | Live owner; loan identifier empty; no exclusive loan | Add a shared loan to that allocation. |
| M07 Exclusive borrow | Live owner; loan identifier empty; no loan on allocation | Add one exclusive loan. |
| M08 Loan read | Loan exists | State unchanged. |
| M09 Loan write | Exclusive loan exists | State unchanged. |
| M10 End loan | Loan exists | Remove only the loan obligation. |
| T01 Strong creation | Typed heap owner at the source; destination empty; no loan on the source | Consume the owner and install one fresh strong handle token at the destination. |
| T02 Weak creation | Destination empty; unused allocation label available | Install one fresh empty weak handle token. |
| T03 Strong retain | Strong token, owned or read through a shared view, with no exclusive loan; destination empty | Install a fresh strong token; the source is unchanged. |
| T04 Strong downgrade | Same source condition as T03; destination empty | Install a fresh weak token; the source is unchanged. |
| T05 Weak retain | Weak token, owned or read through a shared view, with no exclusive loan; destination empty | Install a fresh weak token; the source is unchanged. |
| T06 Handle drop | Strong or weak token; no loan on it | Remove the token binding. |
| V01 View borrow | Live owner (not itself a view); loan identifier empty; destination empty; permission compatible as M06/M07 | Add a view-backed loan and bind its view to the destination place. |
| V02 View move | View at the source; destination empty; requested permission no stronger than the view's | Move the view to the destination; the loan takes the requested permission. |
| V03 View end | View at the place | Remove the view and its loan. |
| V04 View access | View at the place | Reads always succeed; writes need an exclusive view. |
| J01 Acyclic join | Both diamond arms accept; loans agree exactly, including the operation that created each; owners agree or were created separately in the two arms and are unnamed by any loan | The merged state has the shared loans and owners; reconciled owners get a fresh join identity. |
| J02 Returned-loan join | Two arms each return a borrow of a parameter through a call, both name the same root with the same permission, and the pair is no weaker than the declared result; an `edit` arm needs a writable parameter | One result control for the join, even when the arms created their loans through different calls; a different root or permission rejects. |
| L01 Loop backedge | Loop body accepts; its end state equals the header state exactly, including every owner and loan origin | The header state is unchanged. |

The rules are exercised by three finite systems that share one rule table. The **straight-line** graph (M01–M10 over legacy heap owners) is the original model. The **typed** graph runs M02–M10 over typed owners that may also be strong/weak handle tokens (T01–T06) or views of owners (V01–V04); tokens and views occupy the same three places. The **control-flow** programs (J01, L01) hang branch/join diamonds and loop backedges off every straight-line state. Origins matter only for J01 and L01: an owner or loan is identified by the block and operation of the operation that created it, so reuse of an abstract label after destruction never aliases two owners.

Views are the borrowed-result controls of [returned loans](returned-loans.md): a view carries its own loan, is accessed and moved through its place, and is ended through its place. Tokens are the affine strong/weak bindings of the [Local sharing family](shared-ownership.md). The model tracks tokens and views as affine bindings; it states nothing about numeric reference counts, payload storage or the authenticated call contract that mints a returned loan.

Rejected actions have no model successor. The model does not reproduce diagnostic wording or implement a second interpreter for production KIR. Its rules do not depend on the verifier's implementation, private state, or diagnostic codes.

### Invariant and finite statements

I1: no two owner bindings name the same allocation.

I2: each live loan names an allocation with a live owner.

I3: an allocation with an exclusive loan has exactly one live loan.

The initial state satisfies I1–I3. For every model-accepted transition in the closed reachable state graph, the checker verifies that its successor satisfies I1–I3. Every reachable state can terminate by ending all loans and then dropping all owners. This cleanup sequence is legal by M10 and M05; therefore a nonempty valid state has an enabled cleanup action. This is the modeled progress statement, not a promise that arbitrary source programs terminate or that resource allocation succeeds.

The bounds are part of the statement. Exhaustive closure of this finite graph cannot prove the statements for arbitrary numbers of owners/loans, records, threads or executions. The allocation-label abstraction also excludes historical handle generations, raw addresses and external callbacks.

## Production correspondence

Breadth-first search retains one deterministic shortest action witness for each distinct model state. For each of 39 actions at each state, it constructs a real `OwnershipProgram` with:

1. the retained witness;
2. the candidate action;
3. model-derived loan-ending and owner-dropping cleanup;
4. a real `Return` terminator.

For a model-accepted action, production verification must succeed with exactly one block-zero exit and no retained or returned allocations after cleanup. An absent exit cannot satisfy the check vacuously. The checker also runs a model-derived cleanup path from every reachable state and requires the same empty exit. For a model-rejected action, production verification must reject **at that candidate's operation index**, not merely fail later during cleanup. An earlier witness failure, a later cleanup failure, acceptance disagreement, invariant failure or exhausted exploration budget fails the run.

This checks every finite model edge against its retained witness, not all concrete histories reaching an abstract state. Production allocation identities bind CFG operation origins; correspondence here relies on a single straight-line witness with fresh operation positions and no runtime identity reuse. There are no fabricated interface inputs or authenticated completion events.

| Model rule | Production operation | Existing semantic reference |
|---|---|---|
| M01 | `Allocate` | [ownership identity and state](ownership-core.md#identity-and-state) |
| M02 | `Move` | [ownership operations](ownership-core.md#operations) |
| M03–M04 | `Access` | [ownership operations](ownership-core.md#operations) |
| M05 | `Drop` | [ownership operations](ownership-core.md#operations) |
| M06–M07 | `Borrow` | [ownership operations](ownership-core.md#operations) |
| M08–M09 | `AccessLoan` | [ownership operations](ownership-core.md#operations) |
| M10 | `EndLoan` | [ownership operations](ownership-core.md#operations) |
| T01 | `SharedNew` | [shared ownership](shared-ownership.md) |
| T02 | `WeakEmpty` | [shared ownership](shared-ownership.md) |
| T03 | `SharedRetain` | [shared ownership](shared-ownership.md) |
| T04 | `SharedDowngrade` | [shared ownership](shared-ownership.md) |
| T05 | `WeakRetain` | [shared ownership](shared-ownership.md) |
| T06 | `SharedDrop` | [shared ownership](shared-ownership.md) |
| V01 | `ViewBorrow` | [returned loans](returned-loans.md) |
| V02 | `ViewMove` | [returned loans](returned-loans.md) |
| V03 | `EndView` | [returned loans](returned-loans.md) |
| V04 | `Access` | [returned loans](returned-loans.md) |
| J01 | `Terminator::Branch` / `Terminator::Goto` join | [control flow and exits](ownership-core.md#control-flow-and-exits) |
| J02 | `BindReturnedEdges`, observed through `compile_with_profile` | [returned loans](returned-loans.md) |
| L01 | natural-loop `Terminator::Goto` backedge | [control flow and exits](ownership-core.md#control-flow-and-exits) |
| Terminal cleanup | `Return` / `ExitSummary` | [control flow and exits](ownership-core.md#control-flow-and-exits) |

## Typed and control-flow correspondence

**Typed graph.** The same breadth-first construction runs over typed owners (`AllocateTyped` Buffer owners), strong/weak Local-family tokens and views, with 147 actions per state: the 39 straight-line actions, token creation, retain, downgrade, weak retain and drop, view borrow, move and end, and three always-rejected count operations that carry the Atomic family's shapes. A borrow or view borrow whose source place holds a view is a reborrow and is a **skipped** action, counted separately and neither accepted nor rejected. Every non-skipped transition is checked against `ownership::verify` with the same acceptance and operation-index rule as above, plus a model-derived cleanup that ends views, then loans, then drops owners. The Atomic family is not a state dimension; one sequence of creation, retain, downgrade, weak retain and drop must verify under both families, and each count operation in it must be rejected at its own index when given the other family's shape.

**Control-flow programs.** For every straight-line state, the checker builds four-block programs around the retained witness: a diamond (`Branch` to two arms, both `Goto` a join block that ends the loans and drops the owners) and a natural loop (a header `Branch` to a body that `Goto`s the header, or to an exit that cleans up). Arms and bodies are the distinct canonical outcomes of at most two accepted actions, one shortest sequence per outcome. Diamond joins pair every outcome of at most one action with every other such outcome, and pair longer outcomes with the empty arm and with themselves; every loop body outcome is tried. One rejected action per rule family is placed first in each arm and in each loop body and must be rejected in that block at operation 0. J01 accepts a join exactly when loans, including the operation that created each, agree and every owner either agrees or was created separately in the two arms without being named by a loan; L01 accepts a backedge exactly when the end state equals the header state including origins, so replacing a loop-carried allocation or re-borrowing the same loan is rejected. A rejected join or backedge must fail with O200.

**Returned-loan joins.** The compiler-minted call contracts (`CallReturnedLoans`, `BindReturnedEdges`) cannot be constructed outside the crate, so J02 is compared at the source level. For every combination of two parameters (`in` or `inout`), a declared result (either parameter, shared or exclusive) and two branch arms (either parameter through `view`, `read_only` or `edit`), the 576 generated `choose` functions must be accepted or rejected by `compile_with_profile(ReturnedLoansExperiment0)` exactly as the rule predicts: 28 are accepted (8 of them join loans created through different calls, which a raw join would reject, and 4 return an exclusive pair as a shared result) and 548 are rejected. This covers one returned borrow and two branches only.

Observed local production-verifier run on 2026-11-14, with the pre-existing graph unchanged:

| Measurement | Straight-line (unchanged) | Typed | Control flow |
|---|---:|---:|---:|
| Reachable states | 637 | 14,635 | 637 prefix states |
| Actions per state | 39 | 147 | n/a |
| Accepted transitions | 6,141 | 163,824 | 7,636 joins; 637 backedges |
| Rejected transitions | 18,702 | 1,908,033 | 56,133 joins; 15,534 backedges |
| Skipped reborrow actions | n/a | 79,488 | n/a |
| Arm and loop-body rejections | n/a | n/a | 10,950 arm; 5,475 body |
| Joins that reconcile fresh owners | n/a | n/a | 2,175 |
| Maximum retained witness length | 7 | 8 | 7 |
| State ceiling | 10,000 | 200,000 | n/a |

The straight-line numbers are the previous pins and did not change because the typed graph is a separate closure; the new pins are the typed and control-flow columns. A one-off exhaustive run that paired every outcome of at most two actions with every other (instead of the bound above) checked 7,636 accepted and 495,615 rejected joins with no disagreement; that larger run is not part of the gate because its extra programs only repeat rejected combinations.

## Commands and negative control

From the compiler repository root:

```sh
cargo run --locked --offline --example ownership_model
cargo run --locked --offline --example ownership_model -- --canary-allow-conflicting-loans
cargo run --locked --offline --example ownership_model -- --canary-allow-renamed-join-loans
cargo run --locked --offline --example ownership_model -- --canary-allow-loop-carried-replacement
cargo run --locked --offline --example ownership_model -- --canary-allow-retain-through-exclusive-loan
cargo run --locked --offline --example ownership_model -- --canary-allow-write-through-shared-view
```

The normal command exits zero only after reachable-state closure and all correspondence checks. The canary removes the model's loan-conflict admission guard; it **must exit nonzero** when the shipped production verifier rejects the admitted conflicting loan. Each new construct has its own deliberate model mutant that must also exit nonzero: the renamed-join canary accepts joins whose loans differ only in the operation that created them (production O200), the loop canary accepts a backedge that replaces a carried allocation (O200), the retain canary lets a strong token be retained through an exclusive loan (O101), and the view canary lets a shared view be written (O101). These are model mutants, not modified production verifiers or proof checkers.

`tools/ownership_model.py --binary <executable>` requires the declared three-place/two-loan bounds, all 39 straight-line and 147 typed actions per state, exact transition denominators and cleanup progress at every state, runs every canary, and requires its independent replicas of all three systems (straight-line, typed and control-flow) to equal the compiled counts exactly. The compiled executable reports its model/verifier source snapshots; the gate rejects stale source identities and rechecks executable, model, verifier and gate bytes after execution. These identities do not authenticate the complete Rust dependency/link/toolchain provenance.

The same tool also builds an independent replica from the rule table and requires its accepted and rejected transitions to equal the compiled model's exactly. Rule-to-fixture coverage is gated separately by `khan/verification/check_rule_fixtures.py` (`make rule-fixtures`): every rule row must name real compiler fixtures, production and proof stage symbols, and current model and proof digests.

Observed local production-verifier run on 2026-10-15:

| Measurement | Value |
|---|---:|
| Reachable states | 637 |
| Actions per state | 39 |
| Accepted transitions | 6,141 |
| Rejected transitions | 18,702 |
| Cleanup-progress states checked | 637 |
| Maximum retained witness length | 7 |
| State ceiling | 10,000 |

The canary reaches a shared loan followed by an exclusive loan on the same allocation. Production verification rejects the latter with O101 at operation index 2, and the model harness reports `MODEL_MISMATCH`. Parent recovery receipts retain command, output and exact input hashes. This observation does not qualify all ownership criteria.

## Explicit exclusions and remaining P003-T06 work

Excluded: borrowed interface modes, lexical regions, jobs and leases, retained/quarantined completion, typed record paths and initialization holes, reborrows (a view or loan taken from a view; skipped actions above), the authenticated returned-loan call contract and its result-slot edge normalization, shared payload borrows and the guarded upgrade and unwrap outcomes, numeric reference counts and hidden payload destruction, Atomic-family tokens beyond the one symmetry sequence, nested and irreducible control flow and joins of more than two predecessors, source semantics, actual allocation and destruction, FFI, browser/device execution, concurrency and weak memory. Raw control-flow evidence uses abstract programs, so raw J01 is stricter than the typed projector's normalization of branch-local loan identifiers; that normalization is compared only through J02's source-level cases, not for several results, nested paths or loops.

The broader model must cover each newly admitted construct and its implementation correspondence. A named independent review or a pinned mechanized checker with recorded assumptions remains necessary for the plan's full proof/review milestone. This executable artifact is not that sign-off, and its bounded checks must never be relabeled `proved`.
