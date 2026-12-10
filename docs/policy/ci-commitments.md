# Ongoing CI commitments (Proposed)

**Status:** Proposed · **Date:** 2026-11-14 · **Task:** P008-T06 · **Derived from:** ADR-K029, ADR-K033, `khan/ci/policy.json`, the repository `Makefile`
**Acceptance:** none; see the ADR acceptance and sign-off policy (internal governance record).

## Measured starting point

The private correctness workflows (`khan/ci/workflows/*`) have never run on a hosted runner: `khan/ci/policy.json` records `remote_qualification: not-performed` and the workflows require operator-provisioned exact tools. Everything below that is labelled "today" was executed locally with `make` targets or the named tools, not by hosted CI. CI results are not evidence by themselves (ADR-K033): evidence is the stored run record with commands, environment class, raw outputs and digests.

## Commitments (Proposed)

### Every change
| Gate | Today (local) |
|---|---|
| Formatting, strict Clippy, locked offline compiler tests | `make compiler` |
| VM, Wasm host, GPU VM generation and Naga validation, browser compiler, QuickJS | `make vm vm-wasm vm-gpu browser-compiler quickjs` |
| Conformance corpus and WGSL tests | `make conformance wgsl` |
| Web, site, infrastructure and artifact Worker tests | `make web site infrastructure artifact-worker` |
| Tooling tests including release, governance, benchmark and study tooling; workflow policy scan | `make tooling` |
| Documentation graph and checksums | `make docs` |
| Workflow policy: no tag-triggered publish step, every third-party action pinned by commit SHA, no unpinned downloaded executable | `python3 khan/tools/release_policy.py .` |

### Every release candidate
1. Two clean builds under different paths, users, locale, time zone and job counts; the artifacts must be bit-for-bit identical, and a difference is explained section by section before packaging (`release.py repro`, `release.py package`).
2. Signed manifest verification against an independently delivered trust store, then every artifact byte (`release.py verify`).
3. Offline install, upgrade, rollback and uninstall rehearsal in scratch prefixes with negative steps (`release_rehearsal.py`).
4. Clean-image run of an AOT fixture with `ldd` free of compiler and LLVM libraries (`release_clean_run.py`, K012-AC01).
5. Benchmark protocols preregistered before collection, run on the declared environments, with controls and retained failed attempts (`vm_promotion.py`, `web_bench.py`).
6. Semantics audit re-run; every divergent or untested rule is listed in the release notes.
7. Publication audit re-run over the export; every audit surface reports zero open blockers before a launch dossier can be ready.

### Scheduled and hardware
Hardware GPU, browser and cross-device jobs run on operator-controlled private runners, never on workflows that can publish. A scheduled job records the device, driver and browser build; results from fake, software or native-wgpu adapters never satisfy a criterion that names real-browser hardware (K029-AC06).

## Evidence accounting

Each run record states discovered, executed, passed, failed, skipped and vacuous counts and the environment class of every environment. `executed = 0`, a skipped required suite or a surviving seeded canary leaves the profile ledger state `unsupported`. A flaky test is quarantined only by a recorded, owned, dated entry; it is never silently retried to green.

## Release workflow constraints

A release or promotion workflow declares a dependency on the qualification report digest, runs only from a protected ref, uses third-party actions pinned by commit SHA and downloads no unpinned executable that processes release artifacts. Before P016-T06 no repository may contain a tag-triggered publish step; the policy scan fails otherwise. Signing and promotion credentials live outside writer-controlled CI.

## What CI does not promise

CI does not prove soundness, timing independence, secrecy or hardware coverage beyond the environments it names; it does not qualify a profile by passing; it does not replace review. These commitments describe intended gates and today's local execution, not a service level.
