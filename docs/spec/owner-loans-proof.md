---
normative: false
language_profile: affine-ir-experiment-0
date: 2026-10-14
---

# Unbounded finite-support owner/loan proof

`proofs/OwnerLoans.lean` is a mechanized mathematical model for the heap owner/loan subset M01–M10 of [ownership-model.md](ownership-model.md). Two further modules extend it to handle tokens, returned-loan views and the diamond/loop control rules (see [Typed and control-flow modules](#typed-and-control-flow-modules)). It addresses the scoped proof milestone P003-T06 / K004-AC04 / K006-AC04. It does not complete the broader criteria, independently qualify the compiler, or prove native memory safety. The artifact's claims require successful checking with the pinned kernel; this specification is not a checker receipt.

## State, support, and guards

A `State` consists of two partial environments:

- `owners : Nat → Option Nat` maps owner places to abstract allocation identities;
- `loans : Nat → Option Loan` maps loan identifiers to an allocation identity and a shared/exclusive Boolean.

Natural-number identifiers have no fixed upper bound. `FiniteSupport` supplies finite lists containing every occupied place and loan identifier. These lists may include unused identifiers and duplicates. They are support witnesses, not fixed enumeration bounds or hidden limits. The proof applies to every finite-support environment, independent of the three-place/two-loan Rust experiment. Function-valued environments avoid dependence on a particular finite-map library. `Step` is a relational semantics, not a replacement compiler or an executable evaluator over infinite functions.

Each admitted operation has operational pre-state guards. No constructor assumes the post-state invariant. In particular:

- `Fresh` means no owner currently names the allocation identity;
- `NoLoan` means no current loan names that identity;
- `NoExclusive` means every loan naming that identity is shared;
- owner and loan destination vacancy means the corresponding lookup is `none`.

Allocate chooses any currently unused abstract identity. The Rust bounded model chooses its first unused label. This difference concerns label selection, not the guard or binding update. Allocation labels can be reused after retirement. Neither model represents historical handle generations or concrete address identity.

## Exact rule correspondence

| Rule | Lean `Step` constructor and update | Rust finite model and production operation |
|---|---|---|
| M01 | `allocate`: vacant place, fresh identity; install owner | `Model::transition`, `Op::Allocate { place, region: Region(0), capabilities }` |
| M02 | `move`: live source, vacant destination, `NoLoan`; clear source, install destination | `Op::Move { from, to }` |
| M03 | `read`: live owner, `NoExclusive`; unchanged state | `Op::Access { place, kind: AccessKind::Read }` |
| M04 | `write`: live owner, `NoLoan`; unchanged state | `Op::Access { place, kind: AccessKind::Write }` |
| M05 | `drop`: live owner, `NoLoan`; remove binding | `Op::Drop { place }` |
| M06 | `sharedBorrow`: live owner, vacant loan identifier, `NoExclusive`; install shared loan | `Op::Borrow { loan, place, kind: LoanKind::Shared, region: Region(0) }` |
| M07 | `exclusiveBorrow`: live owner, vacant loan identifier, `NoLoan`; install exclusive loan | `Op::Borrow { loan, place, kind: LoanKind::Exclusive, region: Region(0) }` |
| M08 | `loanRead`: live loan; unchanged state | `Op::AccessLoan { loan, kind: AccessKind::Read }` |
| M09 | `loanWrite`: live exclusive loan; unchanged state | `Op::AccessLoan { loan, kind: AccessKind::Write }` |
| M10 | `endLoan`: live loan; remove only that identifier | `Op::EndLoan { loan }` |
| Cleanup | End all supported loans, then drop all supported owners | `Model::cleanup`; production `Terminator::Return` and zero retained/returned allocation exit summary |

The Lean model abstracts payload values and initialization: a successful allocation introduces an initialized heap owner. Read/write describe admitted access obligations, not actual payload evaluation. Drop retires the abstract binding, not a physical destructor execution. Region, transfer/share capability, diagnostic wording, CFG operation origin, and exit-certificate encoding are not represented.

This table records reviewed correspondence, not a proved refinement relation. The existing Rust harness tests all bounded model edges against `ownership::verify` with one retained shortest witness per abstract state. There is no Lean proof that translates production Rust functions, source programs, or every concrete history into `Step`.

## Safety theorem inventory

`Invariant` contains precisely the three obligations:

1. `unique`: two live owner places naming the same allocation must be the same place (I1).
2. `live`: every live loan names an allocation with a live owner (I2).
3. `separate`: if one loan is exclusive, any loan naming the same allocation must have the same identifier (I3).

Environment lookup already supplies one binding per place/loan identifier. I3 permits multiple shared loans but forbids shared/exclusive overlap and multiple exclusive identifiers.

| Theorem | Statement |
|---|---|
| `empty_invariant` | Empty initial state satisfies I1–I3. |
| `clear_owner_preserves`, `insert_owner_preserves` | Guarded owner removal/insertion preserves all three obligations. |
| `insert_loan_preserves`, `clear_loan_preserves` | Compatible loan insertion and loan removal preserve all three obligations. |
| `preservation` | Every admitted M01–M10 transition preserves I1–I3. |
| `unique_live_owners` | Named I1 projection. |
| `live_owner_for_every_loan` | Named I2 projection. |
| `exclusive_shared_separation` | Named I3 projection. |
| `empty_finite`, `set_owner_finite`, `set_loan_finite`, `finite_preservation` | Initial support is finite, and every admitted transition preserves finiteness. |
| `reach_trans` | Finite transition reachability composes. |
| `reachable_invariant`, `reachable_finite` | Every state reached from empty has I1–I3 and finite support. |

`preservation` handles every `Step` constructor. Guards constrain actions, not the theorem's domain beyond the input invariant. The proof does not reduce the system to the bounded Rust state graph.

## Cleanup and progress

`Reach` is a finite sequence of admitted transitions, including the zero-step sequence. The cleanup proof inducts over support lists:

- `clear_loan_reachable` ends an occupied identifier; an already-empty identifier takes zero steps.
- `loans_cleanup` ends all supported loans without changing owners.
- `owners_cleanup` drops all supported owners once no loans remain.
- `cleanup_reaches_empty` composes both phases for any finite-support state.
- `reachable_cleanup` specializes this result to every state reached from empty.
- `cleanup_progress` proves that any nonempty state has an admitted EndLoan or Drop action.

Cleanup is an existence claim about an available finite cleanup schedule. It does not claim that arbitrary programs terminate, that schedulers choose cleanup, that allocation succeeds, or that a foreign destructor cannot fail. The cleanup theorem itself needs only finite support; safety along cleanup additionally follows from `preservation` when the starting state satisfies `Invariant`.

## Assumptions and exclusions

The proof uses Lean 4.36.0 with bundled `Std`, without mathlib or additional packages. The pinned compiler commit is `611c117bfaf7b7ae1cfcf246ce6fba31e8f509e9`. The downloaded archive SHA-256 is `7289597a44543246c9227b8cae501767e095ce17f6d448b95fc4a8dc97268f6d`. Publisher delivery uses HTTPS; independent archive signing and reproducible-toolchain verification are not established.

The trust boundary includes Lean's elaborator/kernel toolchain, its standard logical foundations, and the mathematical definitions chosen here. `#print axioms` inventories every named positive theorem and the passing negative-control witness lemmas. Standard Lean logical dependencies, if reported, must be retained in checker evidence. The file introduces no custom axioms and contains no `sorry`, `admit`, `unsafe`, `native_decide`, or trusted evaluation bypass. Neither the absence of extra axioms nor a successful checker invocation proves that the model is the compiler's semantics.

Excluded: source evaluation, payload type safety, initialization holes, partial records/paths, borrowed interface modes, lexical regions beyond heap, reborrows (views of views), shared payload borrows and guarded upgrade/unwrap outcomes, numeric reference counts, jobs/leases/completion, retained or quarantined allocations, joins of more than two predecessors and irreducible control flow, allocation failure, physical deallocation/destructors, raw pointers/generations, FFI, concurrency, weak memory, and device/browser execution. The compiler-minted returned-loan call contract, typed loan normalization at joins and native shared-family implementation work are not covered by these theorems.

## Exact parent checker commands

Run from the outer repository root. Positive checking must exit zero and emit theorem axiom inventories. The negative command must exit nonzero at `mutant_preserves_conflicting_state`, while its preceding witness lemmas elaborate successfully.

```sh
mkdir -p /buildspace/workspace/khan-offline-toolchains-2026-10-14/proof-build
/buildspace/workspace/khan-offline-toolchains-2026-12-10/lean436/lean-4.36.0-linux/bin/lean \
  -o /buildspace/workspace/khan-offline-toolchains-2026-10-14/proof-build/OwnerLoans.olean \
  khan/proofs/OwnerLoans.lean
LEAN_PATH=/buildspace/workspace/khan-offline-toolchains-2026-10-14/proof-build \
  /buildspace/workspace/khan-offline-toolchains-2026-12-10/lean436/lean-4.36.0-linux/bin/lean \
  khan/proofs/OwnerLoansConflictMutant.lean
```

The parent checked the corrected proof with Lean 4.35.0 at `--trust=0`, with warnings treated as errors and a 1024 MiB checker-memory ceiling. All 22 positive theorem inventories passed without `sorryAx` or custom axioms. The real conflict mutant failed only at its final preservation attempt with an unsolved `False` goal; its three witness lemmas passed. The printed standard logical dependencies were `propext`, `Quot.sound` and, for cleanup progress, `Classical.choice`.

Re-check on 2026-12-10 with Lean 4.36.0 (commit `611c117b…`, release archive sha256 `2b7ab1ed…` equal to the GitHub release digest, SDK identity of 18,261 files pinned in `proofs/toolchain.json`): `tools/check_ownership_proof.py` passed with the same options, 63 theorems proved (axioms limited to `propext`, `Quot.sound`, `Classical.choice`) and 5 mutants rejected; receipt `verification/receipts/owner-loans-proof-2026-12-10.json`. The 4.35.0 receipt `owner-loans-proof.json` is kept as history. The SDK identity file is produced by `tools/lean_sdk_identity.py`.

The repeatable `tools/check_ownership_proof.py` gate checks the exact executable and 7,638 captured SDK declaration/library identities before and after both runs, then records input hashes, theorem assumptions, strict commands, the compiled proof hash and the actual mutant diagnostic. The SDK identity manifest is retained in the private evidence store; its independent digest is recorded in `proofs/toolchain.json`. Host dynamic libraries and the kernel implementation remain trusted components; publisher HTTPS/digest verification is not independent signing or reproducible-toolchain qualification.

```sh
python3 khan/tools/check_ownership_proof.py \
  --lean /buildspace/workspace/khan-offline-toolchains-2026-12-10/lean436/lean-4.36.0-linux/bin/lean \
  --sdk-manifest .planning/implementation/recovery-2026-10-14/lean-sdk-input-identities.json \
  --output new-private-proof-evidence
```

The output directory must not exist. `make ownership-proof` exposes the same gate using explicitly selected `KHAN_LEAN`, `KHAN_LEAN_SDK_MANIFEST` and `KHAN_PROOF_OUTPUT` inputs. This trusted-local gate is not a sandbox for arbitrary Lean code. Its `proved` class applies only to the named mathematical statements; whole criteria and compiler refinement remain unqualified.

## Real guard-removal negative control

`proofs/OwnerLoansConflictMutant.lean` imports the positive artifact and defines `MutantStep`. Its added exclusive-borrow constructor differs from M07 by removing exactly `NoLoan`; owner liveness and loan-identifier vacancy remain required.

`before_invariant` establishes a valid state with owner place 0 naming allocation 0 and shared loan identifier 0. `mutant_admits_conflict` admits exclusive loan identifier 1 on that allocation. `after_not_invariant` proves the resulting state violates I3. The final declaration `mutant_preserves_conflicting_state` tries the positive insertion theorem without the missing guard, leaving an impossible compatibility obligation for that concrete shared/exclusive conflict.

The checker must reject that final theorem. An import failure, missing toolchain, parse error, or failure of the preceding witness lemmas does not count as the expected negative-control result. This artifact deliberately does not hide the error in `#guard_msgs`, replace rejection with a shell exit, or accept only a theorem saying the mutant is invalid.

## Typed and control-flow modules

`proofs/OwnerLoansTyped.lean` (namespace `OwnerLoans.Typed`) models T01–T06 and V01–V04 together with M01–M10 over typed owners. A state keeps three partial maps: `owners` (a kind — heap, strong or weak — and an allocation identity), `views` (a place holding the view of one loan) and `loans` (target, exclusive, view-backed). Its `Step` has 19 constructors: allocate, weakEmpty, move, read, write, viewRead, viewWrite, drop, handleDrop, borrow, loanRead, loanWrite, endLoan, strongNew, countOwned, countViewed, viewBorrow, viewMove and viewEnd. `Count` relates the three counting operations (strong to strong, strong to weak, weak to weak); `countOwned` reads an owner and `countViewed` reads a shared view of a token. `Invariant` adds to I1–I3 the obligations that every view names a view-backed loan, every view-backed loan has a view, a loan has at most one view, and no place holds both an owner and a view. Reborrows are not constructors: a view taken from a view has no `Step`.

| Theorem group | Statement |
|---|---|
| `clear_owner_preserves`, `insert_owner_preserves`, `insert_plain_loan_preserves`, `clear_plain_loan_preserves`, `insert_view_preserves`, `end_view_preserves`, `move_view_preserves` | Each guarded state update preserves the whole invariant. `move_view_preserves` allows the view's permission to weaken and never to strengthen. |
| `preservation` | Every admitted typed transition preserves the invariant. |
| `empty_finite`, `set_owner_finite`, `set_view_finite`, `set_loan_finite`, `finite_preservation` | Finite support, now over owners, views and loans, is preserved. |
| `reach_trans`, `reachable_invariant`, `reachable_finite` | Every state reached from empty has the invariant and finite support. |
| `end_view_reachable`, `views_cleanup`, `plain_loans_cleanup`, `owners_cleanup`, `cleanup_reaches_empty`, `reachable_cleanup` | Ending every view, then every plain loan, then dropping every owner reaches empty from any invariant state of finite support. |
| `cleanup_progress` | Every nonempty invariant state has an admitted cleanup step. |
| `unique_live_owners`, `live_owner_for_every_loan`, `exclusive_shared_separation`, `view_loan_agreement`, `one_occupant_per_place` | Named projections of the obligations. |

`proofs/OwnerLoansControl.lean` (namespace `OwnerLoans.Control`) adds loan provenance to the calculus: a `CLoan` also records its creating operation, and `toBase` forgets it. `Join armA armB z a b m` requires equal loans including creating operations and, at every place, either equal owners or two different identities created separately in the two arms (`armA`, `armB`) that no loan names, replaced in the merged state by a fresh identity `z p`. `Backedge header e` requires `e = header`, and `Covers recorded x` requires every owner and every loan to agree.

| Theorem | Statement |
|---|---|
| `join_invariant` | If the first arm is valid and the fresh identities are injective and distinct from every surviving identity, the joined state is valid. |
| `join_shape`, `join_loans`, `join_plan_applies` | The joined state occupies exactly the places and holds exactly the loans of both arms, so a cleanup plan written against it applies to both. |
| `join_finite`, `join_refl`, `toBase_loans_equal` | Finite support carries over; joining a state with itself needs no reconciliation; loan equality survives forgetting provenance. |
| `backedge_covers`, `covers_backedge` | A recorded header state covers an iteration end exactly when the backedge is exact. |
| `loop_header_fixed`, `loop_invariant_iterated`, `loop_exit_cleanup` | A body that returns to its header can be iterated any number of times, each iteration state is valid, and the header's cleanup empties the state at loop exit. |

These are statements over abstract states. They do not claim that the production verifier computes `Join` or `Backedge`; that correspondence is the bounded finite-model evidence of [the finite model](ownership-model.md).

### Negative controls for the new modules

Each new construct has its own import of the positive module, witness lemmas that must pass, and a final theorem that must fail with exactly one unsolved `False` goal on its own header line. `OwnerLoansTokenMutant.lean` removes `NoLoan` from the token drop and drops a loaned strong token, leaving a loan with no owner. `OwnerLoansViewMutant.lean` removes the compatibility guard from view creation and admits an exclusive view next to a shared loan. `OwnerLoansJoinMutant.lean` drops the two `Named` guards and joins two valid arms into a state whose only loan names an identity no owner has. `OwnerLoansLoopMutant.lean` accepts any valid end state at a backedge, so the recorded header no longer covers the iteration; its counterexample replaces every owner identity. The gate checks all four exactly like the original conflict mutant.

The same `tools/check_ownership_proof.py` gate checks the three positive modules in order (the later two import the compiled earlier ones), keeps the original receipt fields and adds an `extensions` list with the theorem inventories, compiled-module digests and mutant diagnostics. Its `proved` class applies only to the named statements above.
