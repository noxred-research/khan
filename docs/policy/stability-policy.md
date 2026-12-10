# Stability policy (Proposed)

**Status:** Proposed · **Date:** 2026-11-14 · **Task:** P008-T06 · **Derived from:** ADR-K019, ADR-K020, ADR-K026, ADR-K028, ADR-K033 (all Proposed), the launch manifest (internal design record)
**Acceptance:** none. This document becomes policy only through the sign-off process in the ADR acceptance and sign-off policy (internal governance record). It records intended rules and the measured state they start from; it promises nothing today.

## Current state (measured 2026-11-14, not a promise)

Khan is a private, unreleased candidate. The task ledger records 83 tasks in progress, 13 not started and 0 verified; the evidence registry (revision 78) covers 9 of 144 criteria partially and none completely; the semantics audit counts 1,484 rules implemented and tested, 46 implemented without a test, 9 divergent, 2 claimed but unimplemented and 211 proposal-only. Every release target in the two private candidate manifests is `experimental`. **No interface below is stable today**, and the rules that follow take effect for a surface only when that surface is qualified and the policy is accepted.

## Surfaces and the versioned identity each carries

| Surface | Versioned identity | Today | Intended compatibility rule once qualified |
|---|---|---|---|
| Source language | language profile id (for example `legacy`, `*-experiment-0`) | eight experimental profiles plus Legacy; none qualified | a profile never changes meaning in place; a change is a new profile id |
| Native C ABI (K019, P002) | ABI version in generated headers | experimental | additive changes only within a major ABI version |
| Browser/JS ABI (K020) | browser ABI version, independent of the native C ABI | experimental `scalar-wasm-0`, `resource-wasm-0`, `common32-wasm-v1` | see JS bindings below |
| Web package manifest `khan.web.json` (K028) | `schema_version` and ABI/feature-set fields | experimental | current and immediately previous schema accepted for a transition release; unknown versions rejected |
| Release manifest, release index, detached signature, trust store, install record (K033, P014) | `schema_version` | schema 1 (install record schema 2) | same current-plus-previous window; migration fixtures published with every change |
| Bytecode image (K030) | profile id and format version in the image header | experimental `common32-experiment-0` | a verified image is pinned by digest; format changes are new profile ids |
| WGSL and reflection packages | ABI version (`elementwise-wgsl-0`, `common32-gpu-v1`) | experimental | as the browser ABI |
| CLI, diagnostics | diagnostic codes | experimental | codes are never reused for a different meaning; removal follows deprecation |

## JS bindings (ADR-K020)

1. The browser ABI is versioned independently from the native C ABI; a JS-visible change never silently rides a C ABI release.
2. Public exports return copies. A scoped memory-view API exists only with a documented revocation mechanism and host obligations; it is a separately labelled surface and is not covered by the default compatibility rule.
3. Handles are opaque and generation-checked; disposal is explicit; a stale handle is rejected, never reinterpreted. These behaviours are part of the ABI, so changing them is a breaking change.
4. Which calls return promises is part of the ABI. A synchronous import never suspends the Wasm stack.
5. The runtime-support package name, scope and publication policy require an owner decision before P016; the unscoped npm name `khan` is taken (checked 2026-10-09). No name is reserved and nothing is published during the private period. Publication, when approved, uses npm trusted publishing from a hosted job only.
6. Generated declarations (`.d.ts`) are a derived artifact of the ABI version; a declaration change without an ABI change is a defect.

## Artifact formats (ADR-K028, ADR-K033)

1. Artifacts are content-addressed: object keys follow `releases/<release_id>/<target_id>/<name>@sha256-<digest>`; an existing key is never overwritten with different bytes.
2. Release Wasm and WGSL carry no debug information, source-map reference or external debug section unless the release manifest lists a public debug artifact; debug artifacts have their own build id.
3. A web-dist file above 25 MiB is served from the artifact store, not as a static asset.
4. Every release artifact is built twice under different environments and must be bit-for-bit identical for the profile it claims (measured for the x86_64 Linux release build at two commits on 2026-11-14; see `khan/docs/spec/release-qualification.md`). A profile without that evidence makes no reproducibility claim.
5. A manifest describes bytes only. It makes no performance, support or safety statement beyond the declared `unsupported`/`experimental`/`qualified` state of each target.

## What counts as a breaking change

A change is breaking if a program, artifact or consumer that was valid under a surface's current version is rejected, behaves differently, or is read differently under the new version. That includes a changed default, a tightened validator, a changed trap or error class, a renamed export, a removed diagnostic code and a changed serialization.

## Reservation to break compatibility

Compatibility is broken, including within a series, whenever a soundness or security defect requires it. The break is recorded in the release notes and in the release policy and overrides every compatibility window and deprecation period. A compatibility rule never overrides a safety or authentication check.

## Deprecation

1. **Announce.** A deprecation is announced in the release notes of release N (template: [release-notes-template.md](release-notes-template.md)) with the replacement, the earliest removal release and the reason.
2. **Warn.** From release N the tool emits a diagnostic that names the replacement; a deprecated surface keeps working and keeps its tests.
3. **Remove.** Removal happens no earlier than the second release after N and no earlier than 180 days after the announcement, whichever is later. A removal is announced again.
4. **Exceptions.** A soundness or security defect may shorten or skip these steps; the release notes then say so explicitly.
5. **Experimental surfaces.** Surfaces labelled `experimental` may change or disappear without a deprecation period. The release notes still list the change.

These numbers are Proposed starting values chosen for review, not measured quantities.

## Not claimed

No stability, no long-term support, no API freeze, no migration guarantee and no semantic-versioning promise exists today. A reader must not infer any of them from this document.
