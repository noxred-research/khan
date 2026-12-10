---
normative: true
language_profile: legacy
date: 2026-11-14
---

# Browser host authorities and async imports (P009-T05)

ADR-K021 requires default-deny host authorities, an approved-import list and adapter/timer information held
as separate authorities. This contract covers a separate host world, `khan-web-host-v1`, implemented by
`khan/web/host-authorities.mjs`, `host-bridge.mjs` and `host-worker.mjs`. It is local and experimental, and
it does not change the existing `env.khan_*` scalar/resource loaders, which still admit only their own imports.

## Authority manifest

The host world is the `khan-web-host-v1` value of `package.world` in the web package manifest `khan.web.json`
([web package manifest](web-package-manifest.md)); there is no separate host manifest format. The `authorities`
section holds `target` (`cpu-only` or `webgpu`), `granted`, `approved_imports` (registry names) and one
configuration section per authority that needs one; `resources.host_limits` holds `max_steps`, `timeout_ms` and
`max_pending`; the module is `package.modules[0].file`. `validateWebManifest` owns structure and section
configuration (codes `M0xx`); this world adds the registry rules below.

| Authority | Imports | Configuration |
| --- | --- | --- |
| `console.write` | `console_write` | none |
| `dom.text` | `dom_set_text` | `dom.slots`: element ids, written only as `textContent` |
| `storage.session` | `storage_get`, `storage_set` | `storage {max_bytes, max_keys}`; per-instance memory |
| `fetch.get` | `fetch_start`, `async_status`, `async_result`, `async_cancel`, `async_release` | `fetch {origins, max_bytes, max_requests, timeout_ms}` |
| `clock.coarse` | `clock_coarse_ms` | `clock.resolution_ms` (at least 100) |
| `random.fill` | `random_fill` | `random.max_bytes` |
| `webgpu.compute` | `gpu_compute_granted` | none |
| `webgpu.adapter-kind` | `gpu_adapter_kind` | none |
| `webgpu.coarse-adapter-info` | `gpu_coarse_vendor`, `gpu_coarse_architecture` | none |

`webgpu.compute`, `webgpu.adapter-kind` and `webgpu.coarse-adapter-info` are three separate authorities.
`webgpu.compute` here is only a host decision flag: no WebGPU dispatch is reachable from a Khan module until
PLAN-P010 attaches imports to it. A `cpu-only` target cannot hold any `webgpu.*` authority (`H004`).
A section without its authority and an authority without its section are refused (`M009`); unknown fields,
authorities and limits are refused (`M002`/`M009`/`M001`). A `cpu-only` target cannot hold any `webgpu.*` authority
(`M010` in the host world, `M009` in the env-ABI world).

## Default-deny

`validateHostPackage(manifest, bytes)` reads the module's real import section and refuses, before any
instantiation:

- an import outside module `khan_host`, an imported memory/table/global, an import absent from the registry
  or with a signature different from it (`H001`);
- an import the manifest does not approve (`H002`);
- an approved import whose authority the manifest does not grant (`H003`);
- the names in the forbidden list, even when a manifest approves them (`H001`): `gpu_adapter_device`,
  `gpu_adapter_description`, `gpu_adapter_info(_raw)`, `selftest_raw`, `selftest_output`,
  `numeric_selftest_output`, `clock_raw`, `clock_ns`, `performance_now`, `timestamp_query`,
  `gpu_timestamp_query`, `fetch_any`, `eval`, `dom_query_selector`, `dom_inner_html`, `storage_local`,
  `cookie_get`. No registry entry can reach `GPUAdapterInfo.device` or `.description`, raw numeric self-test
  output, an uncoarsened timer or timestamp-query results.

The import object given to the engine contains only granted functions, so an ungranted function is also absent
at link time, and the engine's own import list must equal the validated list (`H002`). The module digest is
checked (`H007`) and a module must export a private `memory`, `khan_input_ptr`, `khan_begin` and `khan_step`
(`H008`). This is a trusted-wrapper boundary: it constrains the Khan instance through its imports. A Worker
keeps its ambient browser authority; enforcement is the approved import set, the origin and CORS rules of the
browser, and the host code, not syntax.

## Explicit async state machine

A module drives itself with `khan_step() -> i32`: `0` done, `1` waiting on a pending host request, `2` more work.
`fetch_start(url)` returns a handle or a negative code; `async_status` returns `0` pending, `1` ready, `2` failed,
`3` cancelled; `async_result` copies the body (or returns the failure code) and `async_release` frees the handle.
The host awaits pending requests only between steps, yields to the event loop between `2` steps, and bounds
steps, wall time and pending requests (`H011`). A module that waits with nothing pending is a deadlock (`H012`).
Completion never enters the module re-entrantly, and no engine suspension feature is used: JSPI is not required
and the browser receipts record only whether `WebAssembly.Suspending`/`promising` exist.

Negative import results: `-1` denied/bad argument, `-2` bounds, `-3` limit exceeded, `-4` unsupported/missing,
`-10` network or CORS failure, `-11` non-2xx status, `-12` body too large, `-13` timeout, `-14` request not ready.

Fetch is GET only with `credentials: omit`, `redirect: error`, `cache: no-store` and no referrer. The URL is
resolved against the host base URL and must be an exact `origin` of `fetch.origins` with no credentials; any other
origin or scheme is denied (`-1`) before any network access, and a redirect, including to an ungranted origin,
fails closed. The browser's CORS rules still apply to a granted origin.

## Adapter data

`coarsenAdapterInfo(info)` is the only way adapter data reaches an instance. It reads exactly `isFallbackAdapter`,
`vendor` and `architecture` and returns a frozen `{kind, vendor, architecture}`: `kind` is `fallback-software`,
`hardware` or `unreported` (ADR-K026), strings outside `[a-z0-9][a-z0-9._-]{0,31}` become empty. It never reads
`device` or `description`. An instance given adapter data with any other key, kind or shape is refused (`H006`).
`gpu_adapter_kind` and `gpu_coarse_*` exist only under their own authorities.

## Worker and main-realm bridge

`runInHostWorker` validates the package before creating a Worker, then runs the module in a dedicated Worker.
`dom` and `console` effects reach the main realm as messages that the main realm re-validates (declared slot,
size and count budgets, `H013`); adapter data is forwarded only when the manifest grants an adapter authority.
DOM text is written with `textContent` by the page's hook, never as HTML.

## Component and WASI mismatch diagnostics

The `khan-web-host-v1` loader loads core modules only. It refuses, with actionable messages: a component-model binary
(`C001`), a core module importing `wasi_*`/`wasi:` interfaces (`C002`), and a manifest whose `package.world` is not
`khan-web-host-v1` (`C003`). Declared worlds, adapter names and versions are not trusted without a pinned adapter; the
messages now point to the separate component adapter experiment below.

## Separate pinned component adapter experiment (K021-AC02)

`khan/web/component-adapter.mjs` is **not** part of the host-world loader. It runs one Khan scalar artifact wrapped as
a component with a declared world and refuses everything else with the same `C001`/`C002`/`C003` codes.

| Piece | Pin (`khan/web/component/pins.json`; installed outside the repository) |
| --- | --- |
| wasmtime | 51.0.1 (`af889753a 2026-12-04`), release asset digest verified against the GitHub release digest, binary sha256 recorded |
| wasm-tools | 1.264.0 (`9929c14cf 2026-12-02`), same |
| jco | 1.43.0 with jco-transpile 0.25.0 and `npm install --ignore-scripts`; tarball sha256, lockfile sha256 and registry integrity recorded; preview2-shim 0.32.0 is installed but no generated file uses it |
| interface | WIT package `khan:scalar@0.1.0` (`khan/web/component/wit/khan-scalar.wit`, sha256 pinned): worlds `adder` (no imports) and `metered-adder` (exactly `khan:scalar/meter@0.1.0`) |
| WASI | no sample world imports WASI; the mismatch fixture imports `wasi:random/random@0.2.12` |

`component/build.mjs` builds the real artifact (`khan build --target wasm32-web` of `fn add(a i64, b i64) -> i64`) and
embeds the compiler's bytes unchanged as the first core module of each component (the component is assembled from text
by `wasm-tools parse`, then the module section is replaced by the compiler's own bytes; the test checks the embedded
module digest). `khan.component.json` (`khan-component-package`) records the declared world and WIT digest, the component
digest, the embedded artifact digest and the jco output files with digests. `jco transpile` runs with
`--instantiation async --no-wasi-shim --no-nodejs-compat --no-typescript`.

`validateComponentPackage` refuses before any glue runs: a world, WIT digest, adapter route, jco version or option list
that is not the pinned one (`C003`); a component import outside the declared world, whatever its name (`C002`, WASI
named as such); an export set different from the declared one (`C003`); a digest mismatch of the component, of the
embedded Khan artifact or of any adapter file (`H007`). `instantiateComponentPackage` passes the glue only the declared
interface functions (a host import for an undeclared interface, a missing declared function or an extra function is
refused), compiles the core Wasm from the verified bytes and returns the declared export functions only.

Observed (`khan/evidence/web/component/adapter-receipt.json`, one Linux host): wasmtime 51.0.1 with default flags runs
`add(40, 2)` = 42, `add(-5, 3)` = -2, `add(0, 0)` = 0 on the `adder` component; it refuses the `metered-adder` component
because the `khan:scalar/meter` import has no implementation in its linker; `wasm-tools component targets` accepts
`adder` and `metered-adder` for their worlds and refuses the WASI sample. Through jco in Node the adapter returns the same
values with zero imports and counts exactly one `tick` per call on `metered-adder`. wasmtime itself **does** link the
`wasi:random` import of the mismatch sample (exit 0, 42): the declared-world check, not the engine, is what keeps that
component from running. `wasm-tools component targets` accepts the `extra-export` sample, which the adapter refuses
(`C003`): it requires the exact export set. The same packages run in the browser through the same adapter (see below).
`khan/web/test/component-adapter.test.mjs` covers all of this plus truncated and bit-flipped component input.

## Deployment policy, embedded frames and plugin isolation (K021-AC03/AC04)

`khan/web/host-authority-world.policy.json` is the policy file (CSP, CORS, Permissions-Policy, `frame-ancestors`, CSP
`sandbox`); [host-authority-security.md](host-authority-security.md) states it, the trusted wrappers, host interference and
the same-origin script limits. `qualification/run-host-policy.mjs` serves a per-run release package with the packaged copy
of that file, renders every header from the packaged bytes and records the shipped hash, the packaged hash and the
`SHA256SUMS` line; `host-bridge.mjs` now holds the shared message validator (`createBridge`) and the plugin-frame channel
(`createPluginChannel`). Per engine it measures the shipped policy and nine weakened variants, each of which must be
detected. Receipts: `khan/evidence/web/host-world/`.

Observed (policy file SHA-256 `3282b1a190625df7a29b9ba3a44282d18fc37c36519af413ba1ba828ed057511`, equal in the
repository file, the packaged copy and the `SHA256SUMS` line; six engines on one Linux host, loopback HTTP): the shipped
policy meets all 67 expectations in Chrome 157, Edge 157, Chrome for Testing 158, Firefox 160, Firefox 159 and GNOME Web
50.6, every response header equals the header set rendered from the packaged file, and the never-granted origin received
zero probe requests. In every engine the component samples run through the adapter in the page (`add(40, 2)` = 42, one
`tick` on `metered-adder`, `C002`/`C003` for the four mismatch samples), the sandboxed plugin frame (opaque origin) is refused
`parent.document`, `top.location`, parent DOM writes, `localStorage`, `document.cookie`, IndexedDB, every fetch, popups,
Workers, `eval` and service-worker registration, its hostile bridge messages are refused with `H013` and its markup write
lands as text, a same-origin control frame reaches the parent (the documented limit), and both the host document and the
plugin document are blocked when framed from an other-origin page. Chromium-family engines expose the document policy API
(`document.featurePolicy`, 19 of the 20 denied features supported) and report none allowed; Firefox and GNOME Web expose
no such API, so the Permissions-Policy variant is `mutant-unobservable` there (the other eight variants are detected in
all six engines, nine in the Chromium family). GNOME Web is not Safari, and Playwright WebKit 2370 cannot start (missing
ICU/libjpeg) and is `unmeasured`.

Findings from the runs that changed the policy: a Worker takes its CSP from its own script response, so static assets
carry it too (`mutant-assets-without-csp` shows the bypass); Firefox and WebKitGTK apply a Worker response's
`worker-src`/`child-src` to loading that Worker's own module graph, so the Worker set has no `worker-src 'none'`; a Worker
whose JSON module import carries `nosniff` stalls in Firefox and fails in GNOME Web, so JSON responses are a separate
header set; a same-origin frame can navigate the host, so the probe changes the host's hash instead of its location.

## Evidence and limits

`khan/web/test/host-authorities.test.mjs` covers the async fetch state machine, origin default-deny without any
request reaching the ungranted origin, redirect, size, status, timeout, cancel and budget cases, the separation of
the three GPU authorities, compute-only manifests, forbidden imports, the DOM/console/fetch Worker bridge, the
mismatch diagnostics and a compiler-built cpu-only artifact. `khan/web/qualification/run-browsers.mjs --suite
authority` ran the same scenarios in real engines; receipts are under `khan/evidence/web/host-authority/`.

Observed in 12 passes (six engines, plain and COOP/COEP origins; the Playwright WebKitGTK bundle did not launch):
14/14 scenarios each, zero requests to the ungranted origin, the granted origin without CORS headers fails closed
(`-10`) in every engine, and a redirect to the ungranted origin is not followed. The page stayed responsive during
the pending request (timer ticks between steps). The browser run found and fixed a real defect: the module
privacy check referenced `SharedArrayBuffer`, which does not exist on non-isolated origins. No engine returned a
WebGPU adapter in this headless environment (`navigator.gpu` present in Chromium builds, absent in Firefox and
WebKitGTK), so every adapter kind was `unreported` with empty vendor and architecture; real adapter strings were
never observed. `WebAssembly.Suspending`/`promising` existence is recorded only.

Not shown: Worker-creation failure fallback (K025-AC02), real WebGPU dispatch, or a Khan source feature that emits
these imports. The host-world fixtures are clang-built C modules that drive the contract, not Khan compiler output; only
the component sample embeds compiler output. No production CDN or Cloudflare header was served, only a loopback Node
server. K021-AC01/02/03/04/05 and K025-AC02 remain unverified: nothing here is a qualification, an approval of the
pinned tools as dependencies, or a publication.
