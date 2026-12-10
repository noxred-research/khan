# Formal rule-to-fixture gate and soundness dossier

Scope: ownership verifier rules (P003-T06, P001-T04) and the review-ready claim, threat and finding register (P008-T03). Everything here is **tested** or **argued** bookkeeping over existing evidence, except the Lean statements, whose `proved` class is owned by `proofs/` and `tools/check_ownership_proof.py`. Nothing here qualifies the compiler, authorizes publication or stands in for the independent reviewer.

| File | Purpose |
|---|---|
| `rule-fixture-index.json` | One entry per rule row of `docs/spec/ownership-model.md` (M01-M10, handle-token T01-T06, view V01-V04, join J01, loop backedge L01, terminal cleanup) and per operation and diagnostic row of `docs/spec/ownership-core.md`. Each covered entry lists covered constructs, trusted components (`T*`), exclusions (`X*`), stage correspondence and compiler fixtures. |
| `dossier.json` | Claims (`tested`, `argued` or `proved`), threats, a finding register with regression links, and the review record. |
| `check_rule_fixtures.py` | The gate. Fails on any unindexed specification row, missing or ignored fixture, absent marker, missing stage symbol, stale proof or model identity, Lean/theorem inventory drift, unquoted finding, or inconsistent claim class. |
| `test_rule_fixtures.py` | Mutation tests: each guard rejects a doctored copy of the real inputs. |
| `receipts/` | Dated observations from `tools/ownership_model.py` and `tools/check_ownership_proof.py`, checked against the index pins. |

## Stage correspondence

For each model rule the index binds, and the gate verifies against the checked-in sources: the specification row, the finite-model operation in `examples/ownership_model.rs`, the independent replica rule in `tools/ownership_model.py`, the production `Op`/`Terminator` variant in `src/ownership.rs`, the Lean `Step` constructor, definitions and theorems in `proofs/OwnerLoans.lean`, `OwnerLoansTyped.lean` and `OwnerLoansControl.lean`, and executable fixtures. The returned-loan join J02 has no Lean statement and must cite the proof-scope exclusion instead of a Lean stage. Operations outside the finite models (paths, jobs, calls, transfers) must cite a model-scope exclusion instead of a model stage.

A **fixture** is an executable `#[test]` (not `#[ignore]`) in `tests/*.rs`. Its `markers` must appear in the comment-stripped function body; this shows the test exercises the construct, not that it is sufficient. `--run` executes every distinct fixture through `cargo test --exact` and fails on a failed, ignored or vacuous run.

## Commands

From `khan/`:

```sh
python3 verification/check_rule_fixtures.py                      # index and dossier
python3 verification/check_rule_fixtures.py --run                # also execute every fixture
python3 verification/check_rule_fixtures.py --release            # fails while blockers or signature are open
python3 verification/check_rule_fixtures.py \
  --model-receipt <ownership_model.py output> --proof-receipt <check_ownership_proof.py receipt.json>
python3 -m unittest verification.test_rule_fixtures
```

`tools/ownership_model.py` also runs independent, separately written replicas of the straight-line, typed (handle tokens and returned-loan views) and control-flow systems from the rule table. They must reproduce the compiled states, transition, skipped-reborrow, join and backedge denominators exactly, give every rule at least one accepted and one rejected case, and detect the conflicting-loan mutant; the gate also requires each of the four new-construct canaries to be killed by production verification. The replicas do not call the production verifier.

## Dossier rules

* Every claim and finding carries exactly one class. `argued` never closes an acceptance criterion and never uses theorem/proof wording; `proved` needs the pinned checker's theorem inventory.
* A finding is a release blocker until `closed`; closing needs a regression fixture (an indexed compiler fixture or a named Python test) and a recorded resolution. Every finding quotes real repository text, and the gate verifies the quote.
* The review stays `unsigned` until a named reviewer who is not an author signs the dossier digest (`dossier_digest` in the gate). The gate checks structure and digest coverage only; it never reports the signature as authenticated.
