---
normative: true
language_profile: legacy
date: 2026-11-14
---

# Progressive CPU feature sets for `wasm32-web`

ADR-K019 and ADR-K025 require a conservative baseline plus separately packaged,
probe-gated optional artifacts. This contract covers the scalar and resource
schema 1 profiles (`scalar-wasm-0`, `resource-wasm-0`). Every other profile
builds the `mvp` baseline only. It is local, experimental and not browser
qualification: Node's engine executes the artifacts; no real-browser matrix
(P013-T01/P009-T06) has run against it.

## Feature sets

| Set | Compiler flags (after `-mcpu=mvp`) | May use | Must use | Selection requires |
| --- | --- | --- | --- | --- |
| `mvp` | none | nothing optional | none | none |
| `simd128` | `-msimd128` | `simd128` | none | probe `simd128` |
| `threads` | `-matomics -mbulk-memory -Wl,--shared-memory -Wl,--import-memory` | `atomics`, `bulk-memory`, `shared-memory` | `shared-memory` | probes `atomics`, `bulk-memory`, `shared-memory`; `crossOriginIsolated` is not `false` |

`memory64` has no emitter. `--wasm-feature-set memory64` and a manifest naming it
are refused with `F004`: a wasm64 data layout, `usize` width and ABI are not
specified, and no artifact exists to probe-gate. Relaxed SIMD, exception
handling, tail calls, GC/reference-type enrichments, multi-memory, extended
constants and every other proposal are recognized by the inspector and are in no
feature set, so they are rejected wherever they appear.

A `simd128` artifact is built with SIMD enabled but is not required to contain a
SIMD instruction: the Khan scalar programs in the fixtures do not vectorize, and
inspection reports what is actually present (none). Instruction-level detection
is proven by real clang-emitted vector code and by mutated modules instead.

The `threads` artifact imports `env.memory`, a shared memory with an explicit
maximum equal to the module's declared ceiling, and carries no start section.
The generic loader creates that memory, so one single-agent instance runs; the
scalar and resource ABI has no task or scheduler API, and no thread-spawn runtime
exists. A module whose data initialization needs a start function fails the build
with `F005`. The resource ABI has no `threads` artifact.

## Build

```sh
khan build prog.kh --target wasm32-web --wasm-feature-set simd128 -o prog.wasm
khan build prog.kh --target wasm32-web --wasm-feature-sets -o prog-dist
```

The first form writes one artifact and the usual `prog.web.json`, whose `feature_set` and embedded `khan.abi` record
name the set. The second writes a new web-dist directory (the output must not exist): `khan.web.json` plus
content-hashed `wasm/prog.<set>.<sha256-12>.wasm` for `mvp`, `simd128` and (scalar ABI only) `threads`, and the
loader assets, per the [web package manifest](web-package-manifest.md). The `features` section holds `requires`
(fixed by the table above and rejected if weakened) and `observed_features` (what the build-time inspector found in
the module bytes) per module; `package.modules[].abi` is the module's ABI record. Every artifact, including the
default baseline build and package builds, is inspected after linking and the build fails on any violation.

## Inspection

`khan::wasm_features::inspect` (Rust, build time) and `inspectModule`
(`web/wasm-features.mjs`, load time) decode a module's sections and every
instruction using one shared table, `web/wasm-opcodes.json`. They report these
optional proposals actually used: `simd128` (0xFD instructions and `v128`
types), `atomics` (0xFE), `shared-memory` and `memory64` (memory limits flags),
`bulk-memory` (0xFC 8-14, passive segments, data count), `nontrapping-fptoint`,
`sign-extension`, `multivalue`, `reference-types`, `exception-handling`,
`tail-call`, `mutable-globals`, `extended-const`, `multi-memory` and
`relaxed-simd`. Decoding follows immediates, so bytes inside constants or names
are not misread as opcodes. An opcode, value type, section, limits flag or
segment form outside the table is an error (`F010`/`F012`), never skipped. This
is a feature detector, not a validator: the engine still validates legality.

`verify` then requires: used features within the set's allowance (`F001`),
required features present (`F001`), no start section (`F005`), custom sections
only `khan.abi`, `name` and `target_features` (`F002`), no `target_features`
section in the baseline, and `target_features` entries within the set's names.
`name` is allowed only because current artifacts retain it; the release custom
section policy remains P009-T02/T01 work. The compiler `target_features` section
is evidence the instruction scan must agree with, not a feature detector.

## Selection and loading

`probeHost` runs executable probes: `WebAssembly.validate` of minimal modules
(`probes` in the table, one per feature) and, for shared memory, an actual
shared `WebAssembly.Memory` construction whose buffer is a `SharedArrayBuffer`.
`crossOriginIsolated` is read as `true`, `false`, or `null` when the host has no
such concept (Node). `selectFeatureSet` takes entries in the fixed preference
order `threads`, `simd128`, `mvp` and returns the first whose `requires` are all
satisfied, with every rejected entry and its missing requirements. The baseline
requires nothing, so selection always ends at the scalar artifact
deterministically. A host that is not cross-origin isolated therefore never
selects, loads or attempts shared memory.

`instantiateFeatureSet(featureView(manifest), loadBytes, options)` (or `loadWebPackage` from a web-dist) fetches bytes only for
candidates that probe as supported. It inspects the bytes, requires
`observed_features` to equal the inspected features and the module to satisfy
its set, then instantiates through `instantiatePackage`. Inspection failure is a
hard error for any candidate including the baseline, so a baseline that happens
to run on a SIMD-capable engine is still refused. A non-baseline candidate that
passes its probes but fails `WebAssembly.validate` falls back to the next entry.

`instantiatePackage` accepts `simd128` for schema 1 and `threads` only for the
`scalar-wasm-0` ABI. `threads` modules import their shared memory; the loader
creates it from the declared limits and checks the same memory ceiling.

## Evidence and limits

`khan/tests/wasm_features.rs` builds real bundles and mutants;
`khan/web/test/wasm-features.test.mjs` covers forced-missing probes, scalar
fallback, non-isolated deployment, engine-validation fallback, forged manifests
and mutated baselines, and cross-checks the two inspectors on the artifacts.
The opt-in `khan/web/test/wasm-features-browser.test.mjs`
(`KHAN_WASM_FEATURES_BROWSER=/path/to/chrome`) serves the bundle over loopback
and runs the loader in a flagless headless Chrome: without COOP/COEP headers
`crossOriginIsolated` is `false`, the shared-memory probe fails and `simd128`
runs; with `same-origin`/`require-corp` it is `true` and `threads` runs on a
real shared memory. When the variable is unset the test is skipped and the
browser behavior is unmeasured. This is one local Chrome build, not a
qualification matrix entry, and it does not show other browsers, a threaded
scheduler, SIMD speedup, the `khan web doctor` isolation probe against a real
deployment, or K025-AC02 Worker/CSP fallback. K019-AC02 and K025-AC01 remain
unverified.
