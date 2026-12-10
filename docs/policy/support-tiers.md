# Support tiers and OS matrix (Proposed RFC)

**Status:** Proposed · **Date:** 2026-11-14 · **Task:** P008-T06 · **Closes the open RFC row** "Support tiers and OS matrix" named in PLAN-P002 and the glossary, as a proposal only
**Acceptance:** none; see the ADR acceptance and sign-off policy (internal governance record).

"Tier" means exactly one thing in Khan: a maintenance commitment defined here. It is distinct from a support *state* (`unsupported`, `experimental`, `qualified`), which describes an environment profile in a release manifest (ADR-K026).

## Definitions (Proposed)

| Tier | Commitment | Evidence required to hold it |
|---|---|---|
| Tier 1 | built, tested and measured on every change in CI on the named profile; regressions block release; a security fix is backported to the current release | profile ledger state `qualified`; zero skipped required suites; executed > 0; hardware or browser results from real devices (fake and software adapters never count) |
| Tier 2 | built on every change; tests run on a schedule; regressions are tracked, not blocking; best-effort fixes | profile state `experimental` with a recorded run per release |
| Tier 3 | accepted contributions only; no CI commitment; no fix promise | none; the profile is labelled `unsupported` for claims |

A profile cannot be Tier 1 or Tier 2 while its manifest state is `unsupported`, and a tier never overrides a manifest state.

## Current assignment: none

No profile holds a tier today. Assigning one is an owner decision recorded through a sign-off; this document proposes the matrix and the evidence bar, it does not assign.

| Profile | Measured state (2026-11-14) | Proposed tier on qualification |
|---|---|---|
| x86_64 Linux (glibc) native CPU | release binaries reproduced bit for bit at two commits; AOT fixture runs in a five-file clean image; no qualified profile | Tier 1 candidate |
| NVIDIA GPU, Linux (RTX 5090) | staged kernel ports and Chrome WebGPU benchmarks on one device; no qualification | Tier 2 candidate |
| Chrome (Linux x86_64) WebAssembly | experimental common32 CPU, lexical Wasm, offline source compiler profiles; benchmarks in Node and Chrome | Tier 2 candidate |
| Chrome WebGPU on a physical adapter | experimental GPU VM and elementwise WGSL; one adapter | Tier 2 candidate |
| Firefox, Safari, mobile browsers | recorded as `not-run` | Tier 3 until run |
| AMD GPU (HIP/ROCm) | code paths exist; no AMD device was available for execution evidence | Tier 3 until a device run exists |
| macOS, Windows | not validated; ABI, link and runtime validation have not been performed | not claimed |

## Rules

1. A tier is granted per environment profile id (exact OS, architecture, engine or adapter class), never per brand.
2. Hardware-dependent claims need hardware results; a missing device leaves the profile at Tier 3 or unclaimed, never at a hopeful label.
3. Losing the required evidence for two consecutive releases demotes the profile one tier, announced in release notes.
4. CUDA and ROCm redistribution rights and the licenses of any bundled component are checked per artifact before a tier that ships those artifacts is announced.
