---
normative: false
date: 2026-11-14
---

# Web-dist offline update, rollback and mixed-version refusal (K028-AC02, P011-T05, P013-T05)

This records what the existing offline cache ([optional coherent offline releases](offline-cache.md): `OfflineReleaseCache`,
`registerOfflineRelease`, `offline-service-worker.mjs`) does with **real production web-dists** in every locally installed browser
engine. It qualifies no browser (`qualification: not-qualified`, `publication_authorized: false`): one Linux host, loopback `http`
only, a synthetic public fixture origin.

## What is exercised

`khan/web/web-dist-offline.mjs` turns a built web-dist (`khan.web.json` plus the files it lists) into a `khan-offline-release`
manifest plus a public approval document pinning that manifest's SHA-256. The release holds every dist file, `khan.web.json` itself,
a hashed entry page and a hashed boot module. The boot module loads the app through the dist's **own** `loadWebPackage` with an
explicit `baseUrl` under `/offline/releases/<release_id>/dist/`, calls `add`, writes `<output id="result">` and
`document.body.dataset.release = <build_id>`, and `postMessage`s the outcome to its parent. Release ids are per build:
`r-<first 12 hex of build_id>`.

`khan.web.json` is the one runtime file whose name is not content-hashed. `validateOfflineRelease` exempts exactly a final path segment
`khan.web.json` inside a directory, with media type `application/json`; its digest is pinned by the offline manifest and approval. Names
such as `evil.web.json`, `khan.web.json.bak`, a top-level `khan.web.json` or `khan.web.json` as `text/plain` still fail with
`OFFLINE_SCHEMA` (asset path must contain its content hash).

`qualification/run-offline.mjs` starts a loopback fixture (`offline-server.mjs`: public-distribution headers, strict CSP with
`wasm-unsafe-eval`, per-release request counters, a `/__ctl/net` network cut, per-release fault injection) and launches each engine once
(a second mode only when the first has no usable service worker). The control page (`offline-page.mjs`) registers the existing worker
(module worker, scope `/offline/`, explicit approval) and embeds each release entry in a same-origin iframe controlled by that worker.
Each scenario is a list of named checks (`observed` vs `expected`); a scenario passes only when it has checks and all hold. "Offline"
means the **server's counter of `/offline/releases/` requests did not move** (declared or undeclared) while the network was cut; the
cut itself is proven effective by a control (a staging attempt during the cut is refused by the server and counted).

| id | exact assertions |
| --- | --- |
| `register-and-stage-release-a` | stage A (build a, 42) -> active A, entrypoint A; staging fetched each declared asset once and nothing else; A iframe -> 42, build_id A, loader fetched only `khan.web.json` + one listed Wasm; iframe controlled by the worker |
| `offline-reload-release-a-zero-release-requests` | network cut; control: staging B fails `OFFLINE_RESPONSE`, server refused exactly 1, A still active; A iframe reload -> 42; lazy `loadWebPackage` on A base -> 42; zero release requests |
| `update-to-release-b-with-open-a-document` | stage B with an A iframe open -> active B, retained `[B, A]`; B iframe offline -> 43; the open A document keeps 42/build A; fresh lazy load on A base from the old A document succeeds offline; zero requests |
| `rollback-to-release-a` | rollback -> active A, retained `[A, B]`; A entry -> 42, B entry still loads offline (43); zero requests |
| `mixed-version-refused-at-offline-layer` | from an A-controlled iframe: A wasm 200 (control), B wasm -> 503 `OFFLINE_MIXED`; B client fetching A wasm -> `OFFLINE_MIXED`; unlisted A path -> `OFFLINE_REQUEST`; asset of a release not retained -> `OFFLINE_INCOMPLETE`; undeclared dependency outside the release -> `OFFLINE_REQUEST` |
| `two-documents-spanning-update-coherent` | A and B documents open together; two interleaved rounds of lazy loads each see only their own release; cross-release base load refused by the loader (`V011`, HTTP 503 from the offline layer) |
| `corrupt-and-partial-updates-keep-active-release` | staging C with a corrupted Wasm -> `OFFLINE_DIGEST`; missing Wasm (404) -> `OFFLINE_RESPONSE`; `cf-access-*` header -> `OFFLINE_POLICY`; stalled body -> `OFFLINE_TIMEOUT`; each leaves active/retained and the CacheStorage names unchanged; A still loads offline |
| `bounded-retention-eviction-and-busy` | `maxReleases` 2: an open B iframe blocks staging C with `OFFLINE_BUSY` (nothing changed, no staging cache left); after B closes, C active and B evicted (3 caches: state + 2 releases); rollback to B -> `OFFLINE_INCOMPLETE`; B asset -> `OFFLINE_INCOMPLETE`; navigating to B's entry shows `OFFLINE_INCOMPLETE` and boots nothing; rollback to A works and loads offline |
| `private-or-access-approval-refuses-registration` | control: public approval registers; private+confidential, `access_protected`, not-approved -> `OFFLINE_POLICY`; changed manifest digest -> `OFFLINE_DIGEST`; registrations unchanged |
| `service-worker-script-update-keeps-stale-control-coherent` | server serves a changed worker script, `registration.update()`: the new worker waits (no `skipWaiting`), the old one stays active and keeps controlling the page and documents; A entry loads offline under the stale control; offline commands still reach the old worker |
| `wasm-bytes-under-base-paths-refused-at-offline-staging` | a hybrid whose B manifest paths carry A's Wasm bytes is refused before any request with `OFFLINE_SCHEMA` |
| `mixed-version-refused-at-loader-layer` | three hybrid releases admitted by the offline layer: (1) forged digest (A's Wasm under B's manifest, first 12 hex of the digest kept so the name rule passes) -> the in-iframe loader refuses `V004`, nothing executes; (2) self-consistent rewrite (B's manifest naming A's Wasm with true digests, `build_id` unchanged) -> the loader alone admits it, whole-dist `verifyWebAssets` refuses `V010`, nothing executes; (3) B's `khan.web.json` over A's files -> `V011` (offline layer answers the missing B Wasm path `OFFLINE_REQUEST`) |

Ingredients: three real dists built by the production CLI (`qualification/build-dists.mjs`; a, b, c differ in one literal: 42/43/44, distinct `build_id`s, same ABI), the dists' own loader and `web-manifest` module, and the service worker module served unmodified.

## Rerun

```sh
export PATH=/home/me/.nvm/versions/node/v24.18.0/bin:$PATH
node khan/web/qualification/build-dists.mjs --khan /tmp/khan-tgt-WebQual/debug/khan --out /tmp/webqual/qd   # only if the dists vanished
node khan/web/qualification/run-offline.mjs --dists /tmp/webqual/qd --out khan/evidence/web/offline-update [--only <profile-id>] [--timeout <seconds>]
cd khan/web && node --test --test-isolation=none test/offline-cache.test.mjs test/offline-webdist.test.mjs
```

The Node test needs no browser. It reads the dists from `KHAN_WEBQUAL_DISTS` (default `/tmp/webqual/qd`) and skips (reported as skipped,
never as passed) the real-dist tests when they are absent; the committed-receipt test always runs.

## Results

Receipts: `khan/evidence/web/offline-update/<profile>.json` and `index.json`. Every measured pass: 12/12 scenarios, 115/115 checks,
315 release-asset requests at the server in total (310 served while the network was up, 4 injected faults, 1 control request refused
by the network cut, 0 undeclared), and all 14 "server saw zero release requests" checks (every post-cut load, reload, lazy load and refusal) passed.

| engine | mode | result |
| --- | --- | --- |
| system-chrome (157.0.8103.78) | headless | 12/12 scenarios, 115/115 checks |
| system-edge (157.0.4341.46) | headless | 12/12 scenarios, 115/115 checks |
| playwright-chromium-1254 (Chrome for Testing 158.0.8127.18) | headless | 12/12 scenarios, 115/115 checks |
| system-firefox (160.0) | headless | 12/12 scenarios, 115/115 checks |
| playwright-firefox-1572 (159.0) | headless | 12/12 scenarios, 115/115 checks |
| system-epiphany (Web 50.6, WebKitGTK, `--private-instance`) | xvfb headed | 12/12 scenarios, 115/115 checks |
| playwright-webkit-2370 | xvfb headed | **unmeasured**: launch failure `{"exit":127,"signal":null}` (missing `libicu` shared library, listed under `engine.missing_shared_libraries`) |

Service workers and module workers (`{type: 'module'}`) were honoured in every engine that launched; the iframe documents were controlled in all of them.

## Findings

- No engine divergence: every check passed in all six measured engines. The first Chrome run failed one check (`self-consistent rewrite: the entry point never ran`): the
  boot module reported the refusal but left the page text at `Loading`. That was a boot-module defect, fixed in the adapter; only the
  fixed run is retained.
- The loader's per-asset checks alone do not detect a coherent rewrite of one build's manifest over another build's Wasm that keeps the original `build_id`:
  the loader ran it (43). Only `verifyWebAssets` (`V010`, build_id over listed files) refuses it, so a deployment that wants that refusal must run whole-dist
  verification (the boot module does so when built with `verifyAll`, as in scenario 12). The offline layer cannot see it by design: it pins what the offline
  manifest lists.
- The offline name rule checks only the first 12 hex of an asset's digest in its name; the full digest is checked at staging and by the loader. The forged-digest hybrid is
  admitted offline and refused by the loader with `V004`.
- Staging the stalled release fails with `OFFLINE_TIMEOUT` after the 15 s per-request deadline (about 15 s of the pass); that is the dominating duration.

## Unmeasured

Listed as `unmeasured_gates` in `index.json`: browser-initiated
CacheStorage eviction under storage pressure (real quota denial and OS-level multi-tab were later driven: see [web-lifecycle-qualification.md](web-lifecycle-qualification.md)), Safari/macOS, iOS and other iOS browsers, Chrome Android, mobile Firefox, Windows hosts, macOS hosts for Chrome/Firefox/Edge, other
versions and channels, a production Access-protected origin, an HTTPS origin, production deployment headers/CDN, and the Playwright WebKit bundle (`installed-but-not-runnable`).
