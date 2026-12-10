# Web package budgets and lifecycle measurement (P013-T05)

This slice measures the real web-dists built by the production CLI against **declared budgets**
in seven locally installed browser engines: compressed payload, start and compile latency,
memory and Workers, main-thread responsiveness, hidden-tab behaviour and offline start
(K028-AC02, K028-AC03, K028-AC04, K025-AC04). It qualifies nothing: every receipt says
`qualification: "not-qualified"` and `publication_authorized: false`.

The budgets in `khan/web/qualification/budgets-v1.json` are **local execution-ticket-style
budgets authored by this lane for the local fixture app on this host**. They are not
product-approved release budgets. Thresholds were fixed before the recorded run (one
exploratory Chrome run calibrated them; its output is not retained). A miss is retained as
`over-budget`; values are never tuned afterwards (a change means a new `budgets-v2.json`).
The SHA-256 of `budgets-v1.json` (`0945dccf78eb49bf0f343eac14370f84ffbdef7b91bf29e279a98005694fd939`)
is in every receipt.

## What is exercised

| Area | Method | Domain named in the receipt |
|---|---|---|
| Compressed payload | Loopback server negotiates `Accept-Encoding` (brotli q11, else gzip 9, else identity; each file precompressed once) and counts the response-body bytes it actually sends per URL, per engine, per selected feature set. First view = `khan.web.json` + selected Wasm + the loader ES-module graph + the Worker file and the modules the Worker realm fetches again (a Worker has its own module map). Static sum of all dist files is also reported. | `wire-bytes` (bodies only, plain loopback http, no headers or TLS) |
| Start / compile | In-page `performance.now()` around `import(loader)` + `loadWebPackage` (fetch, verify, compile, instantiate). Fresh-browser: first document of a new browser launch, N = 6 launches per pass. Fresh-document: 30 new same-origin iframes in a running browser (own realm and module map, `no-store`). Warm: 30 repeat loads in one document. `WebAssembly.compile(bytes)` and `WebAssembly.instantiate(module, imports)` for each of the three modules, 1 first + 30 warm samples. | `wall-clock` |
| Memory | Declared Wasm memory minimum/maximum read byte-level from the memory/import sections and compared with `Memory.buffer.byteLength` after instantiation; `performance.memory` (Chromium, quantised); `performance.measureUserAgentSpecificMemory()` (needs cross-origin isolation); summed `Pss` of every process in the browser process group read from `/proc/<pid>/smaps_rollup` by the Node runner at the document request, `page-ready` and `after-work`. | `wasm-linear-memory`, `js-heap`, `ua-specific-memory`, `process-tree-pss` (never substituted for each other) |
| Workers | `Worker` constructor instrumented in the page: count, maximum live, construct to first message, `runInWorker` end to end, 30 jobs. | `worker-count`, `wall-clock` |
| UI responsiveness | Main-thread ticker (`setInterval` 4 ms plus `requestAnimationFrame` gaps) while (i) loading 30 times, (ii) `spin(400000000n)` (about 1.1 s Wasm CPU) on the **main** thread, (iii) the same through `runInWorker`. (ii) is the control: its max gap must be at least 500 ms or the metric could not detect blocking. 3 runs each. | `main-thread-gap` |
| Hidden tab | Chromium family through the Chrome DevTools Protocol (`Target.createTarget`, `Target.activateTarget`, `Runtime.evaluate`), Firefox through WebDriver BiDi (`browsingContext.create` of a second tab, `browsingContext.activate`, `script.evaluate`). Both headed under xvfb so visibility is real. Same probes visible and hidden: 5 s of a 100 ms `setInterval`, 3 Worker spins, 10 `loadWebPackage` calls. Rows are `unmeasured` unless the tab reported `hidden` for the whole phase. | `visibility`, `wall-clock` |
| Offline | Real dist `a` through `khan/web/web-dist-offline.mjs` and the unmodified `offline-cache.mjs`, `offline-client.mjs`, `offline-service-worker.mjs`: 15 online starts, 5 clean registrations and `stage()` calls (server counts staged bytes), then 15 starts with the server refusing every release URL (503) so every byte must come from CacheStorage. Start = iframe `src` to the boot module reporting `add(40,2)=42`. | `wire-bytes`, `wall-clock`, `request-count` |

Statistics: nearest-rank percentile (`ceil(p/100*n)`), min/median/p95/max, empty or non-finite
samples rejected. The observed minimum non-zero `performance.now()` delta of every engine is
in the receipt (Chromium 0.1 ms, Firefox and WebKit 1 ms, so sub-millisecond compile times
read as 0 or one tick there). Host load (`/proc/loadavg` before and after, `nproc` = 24) is in
every receipt; all results are labelled `shared-host-noisy`. Pass `plain` is a normal
loopback origin; pass `isolated` adds COOP `same-origin` and COEP `require-corp`, which
selects the `threads` feature set where `SharedArrayBuffer` exists.

## Rerun

```
export PATH=/home/me/.nvm/versions/node/v24.18.0/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin
# dists: node khan/web/qualification/build-dists.mjs --khan /tmp/khan-tgt-WebQual/debug/khan --out /tmp/webqual/qd
node khan/web/qualification/run-measure.mjs --dists /tmp/webqual/qd --out khan/evidence/web/budgets
# one engine / no hidden-tab / no offline / rebuild only the index from the receipts:
#   --only system-chrome   --skip-hidden   --skip-offline   --index-only
cd khan/web && node --test --test-isolation=none test/budgets.test.mjs
```

A full run takes about ten minutes. Files: `qualification/{budgets-v1.json, measure-lib.mjs,
measure-server.mjs, measure-page.mjs, measure-offline.mjs, measure-offline-page.mjs,
run-measure.mjs, hidden-tab-cdp.mjs, hidden-tab-bidi.mjs, hidden-tab-drivers.mjs}`; receipts
in `khan/evidence/web/budgets/<engine>.json` (verdict rows) with raw samples in
`<engine>.samples.json`, plus `index.json`.

## Results (one run, 54 budget rows per engine: 23 per page pass x 2, 3 hidden, 5 offline)

| engine | version | status | within | over | unmeasured |
|---|---|---|---|---|---|
| system-chrome | Google Chrome 157.0.8103.78 | measured | 51 | 0 | 3 |
| system-edge | Microsoft Edge 157.0.4341.46 | measured | 51 | 0 | 3 |
| playwright-chromium-1254 | Google Chrome for Testing 158.0.8127.18 | measured | 51 | 1 | 2 |
| system-firefox | Mozilla Firefox 160.0 | measured | 45 | 3 | 6 |
| playwright-firefox-1572 | Mozilla Firefox 159.0 | measured | 42 | 3 | 9 |
| system-epiphany | GNOME Web 50.6 (WebKitGTK) | measured | 43 | 0 | 11 |
| playwright-webkit-2370 | not launchable | unmeasured | 0 | 0 | 54 |

Payload (first view, response-body bytes sent; identical in all engines that negotiate br):
simd128 129 885 B (44 requests, 458 205 B identity), mvp 129 867 B, threads (isolated)
129 949 B. All 28 dist files: 273 375 B identity, 87 061 B gzip 9, 76 897 B brotli 11.
Epiphany negotiates only gzip: 146 589 B.

Start, compile and responsiveness (medians of per-pass statistics are in the samples files;
the table shows the budgeted statistic, plain pass, ms):

| engine | fresh browser (max of 6) | fresh document p95 | warm load p95 | worker first message p95 | loading max gap | worker-spin max gap | main-spin max gap (control) |
|---|---|---|---|---|---|---|---|
| system-chrome | 22.7 | 17.2 | 1.8 | 17.9 | 5.9 | 6.6 | 1113.6 |
| system-edge | 27.0 | 17.1 | 1.9 | 23.2 | 5.6 | 7.5 | 1101.4 |
| playwright-chromium-1254 | 35.1 | 23.1 | 12.4 | 18.2 | 4.3 | 8.8 | 1177 |
| system-firefox | 100 | 80 | 19 | 33 | 7 | 9 | 1166 |
| playwright-firefox-1572 | 267 | 72 | 26 | 78 | 7 | 12 | 1142 |
| system-epiphany | 42 | 27 | 8 | 22 | 10 | 10 | 1157 |

The worker route keeps the main thread within 4-12 ms gaps while the same spin on the main
thread blocks it for 1.1-1.25 s, in every engine and both passes (the control row is
`within-budget` everywhere it ran).

Memory: declared Wasm maximum 16 777 216 B (the manifest `wasm32-web-default` profile) in all
modules; observed `Memory.buffer.byteLength` 2 097 152 B; max live Workers 1 (33 created
in a pass). JS heap after work 2.4-4.8 MB (Chromium only). `measureUserAgentSpecificMemory`
about 8.46 MB (Chromium, isolated pass only).

Hidden tab (5 s of a 100 ms interval; visible/hidden tick counts):

| engine | ticks visible/hidden | Worker spin hidden / visible (median ratio) | hidden `loadWebPackage` p95 ms |
|---|---|---|---|
| system-chrome | 50 / 6 | 1.02 | 6.4 |
| system-edge | 50 / 6 | 1.03 | 6.2 |
| playwright-chromium-1254 | 50 / 6 | 1.03 | 6.4 |
| system-firefox | 49 / 5 | 1.02 | 8 |

Timers in a hidden tab are throttled to about 1 Hz in Chromium and Firefox, yet the Worker spin
finishes unslowed and the correct value is returned.

Offline (release of 30 files, 278 510 B staged per `stage()`):

| engine | stage p95 ms | online start p50 / p95 ms | offline start p50 / p95 ms | requests reaching the server while offline |
|---|---|---|---|---|
| system-chrome | 43.3 | 13 / 24.5 | 92.2 / 158.7 | 0 |
| system-edge | 79.9 | 34.9 / 68.2 | 107.1 / 199.9 | 0 |
| playwright-chromium-1254 | 103.8 | 26.6 / 58.1 | 326.2 / **616.9** | 0 |
| system-firefox | 129 | 28 / 61 | 200 / **544** | 0 |
| playwright-firefox-1572 | 253 | 86 / 383 | 449 / **679** | 0 |
| system-epiphany | 373 | 129 / 181 | 375 / 469 | 0 |

## Findings (retained, not tuned away)

- `over-budget` `instantiate.mvp.warm_ms` (max 5 ms, p95): system-firefox 6 (plain) and 5.12
  (isolated); playwright-firefox 6 and 5.42. Firefox's timer resolution is 1 ms, so the figure is
  quantised; it is still a miss against the declared budget.
- `over-budget` `offline.start_p95_ms` (max 500 ms): system-firefox 544, playwright-chromium-1254
  616.9, playwright-firefox 679. Every offline response re-verifies size and SHA-256 of
  the cached bytes, so an offline start is 3-10 times slower than the online one; the
  same run under lower load stayed inside the budget in system-chrome and system-edge.
- Epiphany (WebKitGTK 50.6) advertises no `br` over plain http, so `payload.first_view_br_bytes`
  is `unmeasured: engine negotiated gzip instead of br` (146 589 B observed with gzip is in the
  receipt, not compared against a brotli budget). Its isolated pass reports
  `crossOriginIsolated: true` with `SharedArrayBuffer` absent, so it selects `simd128`, not `threads`.
- `memory.process_tree_pss_delta_kb` (growth from the document request to after the work) is
  `unmeasured` wherever summed PSS fell between the two samples (browser start-up transients
  and process exits dominate; every pass of Chrome, Edge, both Firefox builds and Epiphany, and the isolated pass of Playwright Chromium). A first
  recorded run of this lane, discarded because of it, had counted such falls as negative
  "growth" and passed them; the runner now reports them as `unmeasured` with the two sums. The
  receipt additionally carries an informational, non-budget `process_tree_pss_growth_during_work`
  (page-ready to after-work): Chromium +22 to +35 MB, Edge +27 MB (-48 MB isolated, falls), Firefox
  +254 to +271 (system) and +76 to +89 MB (Playwright), Epiphany -25 and +57 MB. PSS is a coarse
  process-tree figure on a shared host and is not attributable to Wasm.
- `memory.js_heap_used_after_work_bytes` is `unmeasured` in Firefox and WebKit
  (`performance.memory` absent); `memory.ua_specific_bytes` is `unmeasured` outside the
  Chromium isolated pass.
- playwright-firefox-1572 hidden tab: `hidden-tab drive failed: browsingContext.create timed out
  after 90 s` (the system Firefox 160 completed the same BiDi drive). It is `unmeasured`.
- playwright-webkit-2370: every pass `unmeasured` with `launch failure: {"exit":127,"signal":null}`
  (missing `libicu` shared objects, listed in the receipt as `missing_shared_libraries`).
- `staged_bytes` was 278 451 B in the exploratory run and 278 510 B in the recorded run; the
  budget rationale quotes the former. [INFERENCE] the offline adapter (owned by another lane) changed
  by 59 B in between; the 300 000 B threshold is unaffected.
- Epiphany's stage p95 (373 ms) and offline start (375 / 469 ms) were within budget but are
  the slowest of the service-worker-capable engines.

## Unmeasured (explicit gates in `index.json`)

- **Developer effort / task study** (P013-T05 usability): needs human participants; none
  took part. No number exists.
- LCP, INP and CLS real-user metrics; GPU and WebGPU; mobile and low-end devices; CPU or
  network throttling (loopback http only, transfer time is not representative); Safari on macOS,
  iOS, Android and Windows hosts; other browser versions and channels.
- WebKit hidden tab (no automation endpoint for WebKitGTK here) and Playwright Firefox 159
  hidden tab (drive failure above).
- Page freeze/resume/discard lifecycle and intensive timer throttling after minutes hidden: the
  hidden phase lasts seconds. Lifecycle events are recorded but none fired.
- Memory pressure and OOM, long-session leaks (sessions last seconds).
- HTTP header bytes, TLS and HTTP/2 framing in the payload (response bodies only).
- Playwright WebKit (`libicu` missing): all sections.
