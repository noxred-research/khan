---
normative: false
language_profile: lexical-octets-wasm-v1
date: 2026-11-14
---

# Browser CPU handoff (P009-T06)

This is the private implementation handoff from PLAN-P009 to PLAN-P010, PLAN-P011 and
PLAN-P013, with the retained receipts it rests on. It records what the safe CPU corpus did
in the real engines installed on one Linux host. It qualifies no browser: the P013-T01
matrix freeze has not consumed these runs, every run was headless on one host, and a
Wasm result says nothing about WebGPU or any GPU path (ADR-K019, ADR-K026).

## What ran

`khan/web/qualification/build-corpus.mjs` builds the corpus with the production CLI:

- every `khan/conformance/lexical-wasm-v1.json` case whose Wasm cell is a runtime
  observation (24 cases, built exactly as `tools/conformance.py` builds them). The
  25th case is a build-stage refusal (`NV003`) and is recorded as a compile-time case no
  browser can observe;
- the progressive feature-set web-dists (`khan.web.json`; see the [web package manifest](web-package-manifest.md)) of a scalar program (`mvp`, `simd128`, `threads`)
  and of the resource program `examples/buffers.kh` (`mvp`, `simd128`);
- three mutated baselines (SIMD opcode, atomics opcode, shared-memory flag) that the
  engine itself validates, so the loader's byte inspection is the only gate.

`khan/web/qualification/run-browsers.mjs` serves the corpus from a loopback server,
launches each engine on a page that runs `cpu-corpus-runner.mjs`, and receives the report by
`POST`. It needs no browser-automation package. Each engine runs two passes: a plain
origin and one served with `COOP: same-origin` and `COEP: require-corp`. Per pass the runner
records the executable probe results, `crossOriginIsolated`, and per case:

- every lexical case through the direct loader and through the dedicated-Worker scheduler,
  with stdout and trap code compared to the corpus expectation (55 cells per pass);
- real probe selection and a forced-scalar selection for each bundle, asserting that only
  the selected artifact was fetched;
- what the engine itself does with every artifact (`validate`, `instantiate`), independent
  of the probes;
- the three mutants against a scalar-only host.

Chromium builds run with `--headless=new --disable-gpu`, Firefox with `--headless`, Epiphany headed under `xvfb-run`; their
non-loopback traffic is routed to a dead proxy so it fails closed. Each receipt lists its
flags and none needed a feature flag.

## Receipts

`khan/evidence/web/cpu-handoff/index.json` lists the receipts and the unmeasured gates.
Each `<profile>.json` holds engine, version output, user agent, OS, flags, the compiler and
corpus hashes, the per-artifact SHA-256 of every lexical module, probe results and per-case
outcomes for both passes. The receipts are measurements of those exact builds on that host
and nothing else; they are not support-ledger `qualified` entries (K026-AC03) and are not a
minimum-version claim.

| Engine (build) | Plain origin selects | COOP/COEP origin selects | Cells passed per pass |
| --- | --- | --- | --- |
| Google Chrome 157.0.8103.78 (system) | `simd128` | `threads` | 55/55 |
| Chrome for Testing 158.0.8127.18 (Playwright chromium-1254) | `simd128` | `threads` | 55/55 |
| Microsoft Edge 157.0.4341.46 (system) | `simd128` | `threads` | 55/55 |
| Mozilla Firefox 160.0 (system) | `simd128` | `threads` | 55/55 |
| Mozilla Firefox 159.0 (Playwright firefox-1572) | `simd128` | `threads` | 55/55 |
| GNOME Web 50.6 on the system WebKitGTK (`AppleWebKit/605.1.15`) | `simd128` | `simd128` | 55/55 |

Observed, not assumed:

- Every engine's own `WebAssembly.validate` accepts the three mutated baselines; only the
  loader's byte inspection rejects them, in all 12 passes.
- WebKitGTK exposes no `SharedArrayBuffer` and fails the `memory64` probe even on an isolated
  origin, so the loader never selects `threads` there. That is the contract working, not a defect.
- The probes are stricter than the engine. Every engine instantiated the `threads` artifact
  when asked directly (`engine_admission`), including on a non-isolated origin and in WebKitGTK,
  so only the probe-gated loader keeps a non-isolated origin from loading shared memory.
- `memory64` probes true in Chromium and Firefox and false in WebKitGTK. No memory64
  artifact exists, so this changes no selection.
- Forced scalar selected `mvp` and fetched only `mvp` in every pass.

The engine table is only a summary; the receipts and the index are the record. Engines installed but not runnable
here, and every environment never run, are listed there as unmeasured gates: Safari on macOS,
iOS, Android, Windows and macOS hosts of Chrome/Edge/Firefox, other channels and versions,
production headers/CSP and Worker-creation failure, GPU adapters, performance and memory
pressure. The Playwright WebKitGTK bundle (webkit-2370) is an Ubuntu 24.04 build whose
`libicudata.so.74`, `libicui18n.so.74`, `libicuuc.so.74` and `libjpeg.so.8` are absent on this Fedora host, so it
did not launch (exit 127); its receipt is `unmeasured` and keeps the library names. Epiphany on the system
WebKitGTK is the WebKit-family measurement; it is neither Safari nor the Playwright build.

## Contract for P010 (WebGPU runtime)

- The CPU fallback is an *independently authored or generated* implementation. The Wasm
  corpus passing in an engine proves the CPU path only. It proves nothing about
  `navigator.gpu`, adapter limits, shaders or device loss; nothing in these receipts probes
  any of them.
- Selection stays K026's total ladder with reason codes. The feature-set loader's
  `selectFeatureSet` result (`feature_set`, `rejected[].missing`) is the CPU rung's
  evidence. It reads only executable probes and `crossOriginIsolated`; it takes no URL
  parameter, stored setting or caller claim. The demo's forced-scalar button is a
  labelled test mode, not an input.
- CPU fallback is never silent. When P010 falls back to a Wasm artifact it must report the
  selection and reason code itself; the loader's own `rejected` list is not that report.
- `GPUAdapterInfo.device/description`, raw numeric self-test output and uncoarsened timers
  stay absent from every CPU-only artifact (K021). The corpus imports only `env.khan_*`
  host functions and the optional shared memory.

## Contract for P011 (Workers and scheduling)

- The Worker scheduler (`createWorkerScheduler`, platform `browser`) ran all 24 lexical
  cases in each measured engine. It copies bytes, shares no memory and runs one dedicated
  Worker per job.
- The `threads` artifact is a single-instance module over a shared memory the loader
  creates. There is no thread-spawn runtime, task API or scheduler for it. A shared-memory
  scheduler is P011 work and needs its own K025 evidence; selecting `threads` is not a
  parallelism claim.
- `crossOriginIsolated` changed selection in every measured engine exactly as the loader
  contract says (isolated: `threads`; not isolated: `simd128`, never an attempt at shared
  memory). Worker-creation and CSP failure fallback (K025-AC02) did not run.

## Contract for P013 (matrix and support ledger)

- Consume the receipts as candidate input to the P013-T01 freeze; do not copy
  `observed-all-passed` into a support state. A `qualified` ledger entry needs the frozen
  environment profile, the artifact hash, the browser build, OS and test results of a run
  made against that freeze (K026-AC03, K019-AC01).
- Receipt fields map to ledger fields: `engine.version_output`/`user_agent` to browser
  build, `host` to OS/arch, `corpus.artifact_sha256` to artifact hash, `passes.*.counts` to
  pass/fail, `passes.*.flags` to the flag list (a run that needs a flag is `experimental`).
- `adapter kind` is deliberately absent: these runs have no GPU probe.
- Open gates for the matrix: Safari (macOS/iOS), Android Chrome, Windows, macOS, other
  versions and channels, production-header and CSP runs, and the `khan web doctor` isolation
  probe against a deployed origin.

## Private examples

- `khan/web/examples/cpu-handoff/node-loader.mjs`: validate and verify a web-dist, probe-gated
  selection, a direct call and a Worker call.
- `khan/web/examples/cpu-handoff/index.html` + `demo.mjs`: the scalar-fallback demo. Build a
  web-dist with `khan build prog.kh --target wasm32-web --wasm-feature-sets -o bundle`
  (the demo expects `add`), serve `khan/web/examples/cpu-handoff/` with the `bundle/` directory beside the
  page (and COOP/COEP headers to see `threads` selected), and use "Force scalar (test mode)" to watch the
  fallback load only the `mvp` module. The page imports the content-hashed loader through the manifest.

## Reproduce

```sh
cargo build --manifest-path khan/Cargo.toml --bin khan
node khan/web/qualification/build-corpus.mjs --khan <khan> --out khan/target/browser-cpu-handoff/corpus
node khan/web/qualification/run-browsers.mjs --corpus khan/target/browser-cpu-handoff/corpus --out khan/evidence/web/cpu-handoff
node --test --test-isolation=none khan/web/test/browser-cpu-handoff.test.mjs
```

`run-browsers.mjs` accepts `--only <profile-id>`. Receipts embed the compiler binary hash of
a debug build; rebuilding yields different bytes, so rerunning replaces the receipts rather
than verifying them.
