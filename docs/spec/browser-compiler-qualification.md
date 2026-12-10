---
normative: false
language_profile: legacy-common32-source-v1
date: 2026-11-14
---

# Browser-local source compiler offline matrix (P012-T03)

This records what the pinned private browser-local source compiler (`khan-source-common32-v1`) and the separate pinned
common32 CPU VM did in each real browser engine installed on one Linux host, with the network removed after a verified
preload, together with externally observed process memory. It qualifies no browser, no operating system and no release. The
source language is the Legacy `i32`/`bool` postfix subset the compiler accepts (no helper calls, no floats, no `i64`/`u32`,
no text, effects or memory); GPU and full-language behavior are outside it. The compiler and VM artifacts are described in
[Common VM Wasm](common-vm-wasm.md); nothing here changes them.

The receipts are measurements of those exact builds, on a host that was running many other agent jobs at the same time
(1-minute load average 22.2-55.8 across the retained receipts, recorded in each). Latency and memory carry that load. None of it
is a performance budget, a support-ledger `qualified` state or a minimum-version claim.

## What ran

`khan/vm/web/source-qualification-run.mjs` drives every installed engine through `source-qualification-page.html`. Both Wasm
modules are fetched from a loopback origin, re-hashed in the page and passed to the unchanged production
`source-worker-host.mjs` / `source-loader.mjs`, which verify the compiler module pin, the producer identity and the VM module
pin before any source is accepted. `source-qualification-lib.mjs` (browser-safe) holds the corpus runner and the oracles;
`source-qualification-host.mjs` holds the harness (origin, network witness, `/proc` sampler, engine launcher); both are
also exercised by Node tests in `source-test.mjs`.

Corpus (`source-qualification-corpus.json`): 35 programs with 144 run cases and 23 out-of-subset programs. Expected results
come from independent JavaScript oracles (`ORACLES` in the library), not from the compiler or the VM: wrapping `i32`
arithmetic, truncating signed division and remainder, signed comparisons, arithmetic right shift, `bool` operations,
branches, loops, stack words, literal extremes, and the three VM fault classes with the numbers from
`khan/vm/schema/instructions.json` (1 divide by zero, 2 divide overflow, 3 shift count). Two programs run through fuel
exhaustion and resume (`loop-100000-resume`: 268 resumes observed; `loop-9-single-step-fuel`: fuel 1). `source-65536-bytes`
is exactly the 65 536-byte source ceiling. A Node negative control swaps one oracle for a wrong one and requires every case to
be reported failed, so the comparison is shown to bite.

The 23 out-of-subset programs are compiled through the same Worker and must be rejected without an image:
`unsupported_source` (float result and parameter, `i64`, helper call, absent entry, empty source), `E0003` token limit
(5000 adds), `E0100`, `E0103` (`u32`), `E0104` (nesting 40), `E0105`, `E0201`, `E0203`, `E0204`, `E0205`, `E0206`, `TX001`
(text), `I903` (effects), `declaration_limits` (the image producer's register bound), plus two host-side refusals before any
compiler work (65 537 bytes, an unpaired surrogate). After a diagnostic, a `run` must be refused (`run order`); after a
host-side refusal the earlier good compile must still be the only runnable image and yield its own output. The rejection
codes and the register boundary were observed from the shipped artifact on this tree and are regression pins, not an
independent specification. One boundary worth knowing: a straight chain of `1i32 +` terms compiles at 31 adds and is
rejected at 32 (`declaration_limits`), so this compiler admits only very small programs.

## Offline protocol

1. The page fetches `/__plan.json`, the corpus and both artifacts, hashes the bytes with `crypto.subtle` and refuses any
   difference from the pins the harness derived from the shipped manifests (which the harness re-hashed itself). Gzip delivery
   sends the pinned compressed artifact with `Content-Encoding: gzip`; the page still verifies the decoded bytes.
2. The production Worker instantiates both modules. Three loader refusals run next, while the network still exists, because a
   new Worker has to fetch its script: wrong compiler pin, wrong producer identity, wrong VM pin. Each must reject.
3. The page waits 4 s, then POSTs `/__ready`. That is the last network use. The harness answers, then closes the loopback
   listener and every connection and rebinds the same port to a witness that refuses everything and records each connection
   attempt. Chromium engines also get `Network.emulateNetworkConditions` offline on the page and on every auto-attached worker
   target, and the harness records every `Network.requestWillBeSent` event from the page and its workers.
4. The page issues control fetches until three in a row fail. A control that is answered fails the run.
5. Idle control (3 s), then the window: 20 rounds of the whole corpus, each case compiled and run through the Worker. Then
   `dispose()` and a 3 s settle. The final report is read through CDP (Chromium) or posted to the witness (others); the report is
   the only request the witness accepts.

Receipts count, after the seal and excluding the control probes: witness requests, witness connections that sent nothing,
CDP request events, and new main-thread resource timing entries (recorded by name). Every completed receipt shows zero in all
four (the CDP figure applies to the Chromium engines only). One receipt, `playwright-firefox-1572.gzip.json`, has one new
resource entry after the seal: it is `/__control/<nonce>/2`, the late timing entry of the third control fetch, started 7 ms
before the seal was recorded. What this does not show: Firefox and WebKit cannot distinguish "attempted and blocked" from "not
attempted" except through the witness; the witness only sees loopback, and Epiphany had no dead proxy configured for non-loopback
traffic (Chromium and Firefox route it to a dead proxy at `127.0.0.1:9`); resource timing entries are main-thread only. Firefox
retried each refused control fetch (20-30 control probes per run), all control URLs.

## Process memory

The harness samples `/proc/<pid>/status` (`VmRSS`, `VmHWM`) and `/proc/<pid>/smaps_rollup` (`Pss`) every 100 ms for the engine's
whole process tree (never the Xvfb server) and aligns the samples with the page's phase timestamps. PSS divides shared pages
among processes and is the figure used here; RSS and `VmHWM` (peak since the process started, not since the window) are in the
receipts. The sealed idle period is a no-work control: a window excess counts as attributable only when a single process rises
above its own idle median by more than twice its idle movement (`excessExceedsTwiceIdleSpread`). The Worker shares a
content/renderer process with the page, so the process delta is the Worker plus main-thread garbage, not a Worker-only number.

Unavailable or unreconciled, stated rather than inferred:

- `performance.measureUserAgentSpecificMemory` exists only in Chromium and needs the cross-origin isolation the harness
  origin provides. It reports 1.48 MB before and 2.99-3.00 MB after the window (JavaScript, DOM and shared types). The
  operating-system delta of the Chromium renderer is 81-95 MB of PSS. Nothing reconciles the two; the receipts keep both.
  Gecko and WebKit have no such API (recorded as unavailable).
- A Wasm instance's linear-memory high water (2.9 MB peak, 256 MiB ceiling) is a different quantity from process memory and is
  reported as such by the compiler artifact itself.
- A process that exits between listing and reading (`ESRCH`) leaves that sample without a total; one receipt lists the reason
  (`system-edge.identity.json`).
- No OS memory is attributed to the Worker alone, and reclamation after a hard Worker termination is not claimed. The settled
  figure is the whole tree after a normal `dispose()` and 3 s, nothing more.

## Results

Each configuration ran once in the final matrix (20 rounds). A passing receipt has 2 880 run cases and 460 rejections all
matched (counts are summed over the 20 rounds). Latency is wall time per case seen by the page (compile; run including every
resume), in milliseconds as p50/p95/max over 2 820 cases (the 65 536-byte and 100 000-step cases are excluded and reported
separately in the receipts). Timer resolution observed by the page: 0.005 ms Chromium, 0.02 ms Gecko and WebKit.

| Engine | Delivery | Status | Wire (compiler) | Preload → worker ready | Compile | Run |
| --- | --- | --- | --- | --- | --- | --- |
| Chrome 157.0.8103.78 | identity | passed | 14.95 MB | 290 ms → 166 ms | 0.37/1.13/16.4 | 0.64/2.33/12.1 |
| Chrome 157.0.8103.78 | gzip | passed | 3.31 MB | 161 ms → 53 ms | 0.72/2.61/24.3 | 1.18/4.94/27.8 |
| Edge 157.0.4341.46 | identity | passed | 14.95 MB | 214 ms → 76 ms | 1.13/4.34/26.4 | 1.94/7.64/24.5 |
| Edge 157.0.4341.46 | gzip | passed | 3.31 MB | 228 ms → 75 ms | 0.50/1.30/37.3 | 0.81/2.87/11.8 |
| Chrome for Testing 158.0.8127.18 | identity | passed | 14.95 MB | 254 ms → 103 ms | 0.25/0.56/20.1 | 0.48/1.16/9.4 |
| Chrome for Testing 158.0.8127.18 | gzip | passed | 3.31 MB | 259 ms → 136 ms | 0.49/1.35/20.0 | 0.81/2.76/12.7 |
| Firefox 160.0 | identity | passed | 14.95 MB | 476 ms → 299 ms | 0.78/2.80/14.6 | 2.12/9.60/40.5 |
| Firefox 160.0 | gzip | passed | 3.31 MB | 248 ms → 144 ms | 0.64/1.70/10.8 | 1.94/6.44/25.8 |
| Firefox 159.0 (Playwright) | identity | passed | 14.95 MB | 354 ms → 212 ms | 0.48/1.44/9.0 | 1.20/4.16/21.2 |
| Firefox 159.0 (Playwright) | gzip | passed | 3.31 MB | 336 ms → 207 ms | 1.08/2.50/12.2 | 2.26/8.72/26.8 |
| GNOME Web 50.6 (WebKitGTK) | identity | passed | 14.95 MB | 233 ms → 76 ms | 0.74/1.94/10.8 | 2.72/6.40/36.9 |
| GNOME Web 50.6 (WebKitGTK) | gzip | passed | 3.31 MB | 260 ms → 89 ms | 0.80/2.10/9.3 | 2.82/7.54/23.3 |
| Playwright WebKit 2370 | both | **unmeasured** | - | - | engine cannot start: missing `libicudata.so.74`, `libicui18n.so.74`, `libicuuc.so.74`, `libjpeg.so.8` | |

The VM module is 153 316 bytes raw (60 347 gzip, 60 647 on the wire with headers); the table's wire column is the compiler artifact
as the browser received it. Preload is fetch, hash and pin verification of both artifacts plus Worker instantiation; "worker
ready" is the Worker's own initialization, the second figure of the pair.

Process memory, PSS in MB (whole engine process tree, kB figures in the receipts). "Idle" is the median of the sealed 3 s control
with the Worker alive and "spread" its max minus min; "tree excess" is the window peak of the tree minus that median; the last
columns give the single process with the largest excess, its own idle movement, and whether the excess clears twice that.

| Engine | Delivery | Preloaded | Idle (spread) | Window peak | Tree excess | Largest process excess | Attributable | Settled after dispose |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Chrome 157 | identity | 434 | 381 (0) | 440 | 59 | renderer +81 (idle ±0) | yes | 274 |
| Chrome 157 | gzip | 356 | 305 (79) | 428 | 123 | renderer +87 (idle ±14) | yes | 277 |
| Edge 157 | identity | 601 | 507 (0) | 555 | 48 | renderer +92 (idle ±0) | yes | 475 |
| Edge 157 | gzip | 598 | 504 (0) | 593 | 88 | renderer +89 (idle ±0) | yes | 477 |
| Chrome for Testing 158 | identity | 559 | 453 (0) | 530 | 77 | renderer +87 (idle ±0) | yes | 442 |
| Chrome for Testing 158 | gzip | 602 | 447 (0) | 517 | 70 | renderer +95 (idle ±0) | yes | 449 |
| Firefox 160 | identity | 827 | 822 (6) | 848 | 26 | content tab +90 (idle ±1) | yes | 755 |
| Firefox 160 | gzip | 887 | 845 (97) | 866 | 22 | content tab +91 (idle ±29) | yes | 784 |
| Firefox 159 | identity | 634 | 593 (44) | 661 | 68 | content tab +101 (idle ±28) | yes | 541 |
| Firefox 159 | gzip | 630 | 587 (43) | 656 | 68 | content tab +95 (idle ±28) | yes | 534 |
| GNOME Web 50.6 | identity | 551 | 548 (2) | 612 | 64 | WebProcess +65 (idle ±1) | yes | 484 |
| GNOME Web 50.6 | gzip | 528 | 549 (2) | 621 | 72 | WebProcess +72 (idle ±2) | yes | 484 |

Reading it: in every run the page's content process climbs by 60-101 MB of PSS over its own sealed idle while the corpus runs
(Chromium renderer 81-95, Gecko content tab 90-101, WebKit WebProcess 60-73 across all receipts including the investigation
runs), far above the 2.9 MB compiler linear-memory peak and the 1.5 MB JavaScript-heap growth that
`measureUserAgentSpecificMemory` reports. The whole-tree numbers move with the other processes (Firefox's main process and
`system-chrome.gzip.json`'s tree fluctuate by tens of MB when idle, so tree excess is not meaningful there, only the per-process
column is). After a normal `dispose()` the trees settle between 2 MB above and 107 MB below their idle level. Chromium's
per-process excess has near-zero idle movement, so it is the cleanest figure; it measures the Worker plus main-thread garbage in
the renderer, not the Worker alone. The "preloaded" column is sampled when the harness answered `/__ready`, 4 s after the three
loader-refusal Workers were disposed and before the forced collection that precedes the idle control in Chromium; it is
reported as observed and not interpreted further.

## The Epiphany Worker hang

GNOME Web 50.6 (WebKitGTK) intermittently stopped answering a Worker `run` in earlier passes of this harness. The production Worker
deadline (10 s) then disposed the Worker, every later case was rejected with `source Worker disposed/cancelled`, and no wrong
output was produced: the failing rows are rejections, not misexecutions. In one investigation run with the deadline raised to its
30 s ceiling the stuck `run` still did not return (`failedAfterMs` 30 000.7), so the stall was not a timer artifact. Nineteen
complete Epiphany passes were made while the harness was developed and finalized: 13 passed and 6 failed (identity 4 passed /
2 failed, gzip 9 / 4; the investigation runs used the 30 s deadline). The failing operation was always a `run` (never a
compile), at rounds 2 to 19, with no common program, at 1-minute load averages of 34.7-55.8. The six passes in the final
matrix (primary identity and gzip plus `inv1` to `inv4`) all ran at load averages of 22.2-27.7. That is the only pattern seen;
passes also occurred at loads of 42-54 earlier, so no load threshold can be claimed. The cause is not established: it could be
WebKitGTK, the host load or the harness's own sampling, and none of those was ruled out. The three Chromium and two Gecko
engines passed every configuration in each of the three full matrix runs.

All six failing receipts are retained, gzip-compressed, in `superseded/` (`index.json` there records each digest, first failure,
load average and the page revision it was collected with). Those revisions differ from the final one in reporting detail, an
optional deadline parameter and, for the last two, the later post-seal resource-entry telemetry; what is run is the same. Seven
passing Epiphany receipts from earlier revisions were not kept; their outcomes are in the tally only. The six retained passing
receipts are `system-epiphany.identity.json`, `system-epiphany.gzip.json` and `system-epiphany.gzip.inv1.json` to `inv4.json`.

## Receipts and re-running

`khan/evidence/web/source-compiler-offline/index.json` lists every receipt with status, attempt label, network cleanliness
and SHA-256, and records the compiler, producer, VM and corpus digests and the harness file digests. Each receipt holds the
engine, version output, user agent, flags, host load and memory, the artifact plan, the network witness summary, the page report
(preload, per-round counts, latency, loader refusals, per-case and per-rejection tables), the memory analysis and its 100 ms
total series. `attempt` is `primary` for the matrix and `invN` for investigation runs with `--deadline-ms 30000`.

```
node vm/web/source-qualification-run.mjs --out <dir> [--only <engine-id>,..] [--delivery identity,gzip] [--rounds N]
                                         [--label <attempt>] [--deadline-ms <ms, at most 30000>] [--list]
node --test vm/web/source-test.mjs        # corpus, oracle negative control, witness and /proc units on the Node engine
```

It needs Node 24 (global `WebSocket`) and Linux `/proc`; `xvfb-run` for the WebKit engines. Re-running a subset replaces only
those engines' receipts and rebuilds the index.

## Not measured

- Safari, iOS, Android, Windows and macOS were not run; the host is one Linux machine with no controlled load.
- Playwright WebKit 2370 cannot start here (missing shared libraries); both its receipts are `unmeasured`.
- One run per configuration in the final matrix: no repeated-run statistics or confidence intervals; the Epiphany tally is the
  only repetition data.
- Cold-cache and warm-cache delivery, service-worker offline caches and browser restarts with a prepopulated cache are not
  exercised here (the origin serves `Cache-Control: no-store`); the network is removed after a live, verified preload.
- No per-Worker memory attribution, no OS memory-reclamation claim after Worker termination, and no reconciliation of
  `measureUserAgentSpecificMemory` with the operating-system figures.
- Out-of-subset coverage is the 23 programs above; it is not a proof that no unsupported program is accepted.
- The Epiphany hang is not root-caused, and Epiphany is the only engine that showed it.
