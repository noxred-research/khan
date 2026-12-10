# Offline-cache storage and page-lifecycle qualification

Status: Proposed. Local observations on one Linux host over synthetic loopback `http`; nothing here qualifies an engine, a profile or a release. The receipts are `khan/evidence/web/lifecycle/<engine>.json` (index in `index.json`), produced by `khan/web/qualification/run-lifecycle.mjs` and read back by `khan/web/test/lifecycle-receipts.test.mjs`. They extend the earlier [offline update qualification](web-offline-update.md) and the [hidden-tab budgets](web-budgets-and-lifecycle.md), and close the gates that those pages listed as unmeasured: real storage quota denial, real OS-level tabs, and page lifecycle. The cache contract is in [offline-cache.md](offline-cache.md).

## What was driven

Every pass launches the engine with a fresh private profile, a real production web-dist built by the shipped CLI (releases A, B and C of the offline update lane, about 335 KB each; `spin` for CPU-bound jobs) and the existing service worker with scope `/offline/`.

| Pass | What happens |
|---|---|
| quota | Release A is staged and booted. A storage quota is then imposed and staging B, which does not fit, is attempted. Chromium family: DevTools `Storage.overrideQuotaForOrigin` with 60 KB of headroom. Firefox: preference `dom.quotaManager.temporaryStorage.fixedLimit` (900 KB) at launch. |
| tabs | Two real tabs (the second activated so the first reports `hidden`) share one worker. Corrupt, missing, Access-header and stalled updates; an Access-protected approval; concurrent updates from both tabs with a live document in one of them; two further uncontrolled tabs racing in-page cache instances over the same CacheStorage; partial eviction, corruption and total eviction of cached bytes. |
| lifecycle | Sustained scheduler queues, teardown, a document removed or navigated away while a job runs, hidden-tab queues, page freeze, memory pressure and a 150-cycle long session. |

## Results

| Engine | Scenarios | Checks | Unmeasured |
|---|---|---|---|
| system Chrome 157 | 16 of 16 passed | 122 of 122 | none |
| system Edge 157 | 16 of 16 passed | 122 of 122 | none |
| Playwright Chromium 158 | 16 of 16 passed | 122 of 122 | none |
| system Firefox 160 | 14 of 16 passed | 112 of 112 | page freeze and memory pressure |
| Playwright Firefox 159 | not driven | none | `browsingContext.create timed out after 90 s` in all passes (the same drive failure recorded for the hidden-tab lane) |
| Epiphany and Playwright WebKit | not driven | none | no remote-control protocol is wired for WebKit in this runner |

### Quota denial (P011-T05)

- Chromium family: staging B is refused with a `QuotaExceededError` (code 22, "Quota exceeded."). A stays the active and only retained release, the cache storage holds exactly the state cache and A's cache, A reloads and lazily loads with the network cut and zero release requests, and no Access or authentication header is cached. With the override removed the same update succeeds and A is retained for rollback.
- Firefox: staging B is refused with an empty message and the cleanup deletion itself fails with `NS_ERROR_FILE_NO_DEVICE_SPACE`. A stays active and the only retained release and reloads offline. The partial cache of B (26 of 32 entries) remains in storage, unreferenced by state and never served; the next staging deletes unreferenced caches. A retry while the limit is unchanged is refused again; recovery after raising the limit was not exercised because the preference is fixed at launch.

### Concurrent tabs, eviction and corruption (P011-T05)

- Interrupted updates (corrupt bytes, a missing module, an Access response, a stalled body) leave the prior release active, create no cache for the failed release and cache no Access header. An approval marked Access-protected is refused before any registration is added.
- An update from tab 2 leaves tab 1's open A document and a lazy A load coherent while offline; no request reaches the network.
- Two tabs staging at once are serialized by the worker. While tab 1 still holds an A document that the retention limit would evict, both are refused with `OFFLINE_BUSY` and the state is unchanged; after tab 1 closes it, both end with the same published state and A is reclaimed. A lazy load of the reclaimed A from a live B document fails closed.
- Cache-level races between independent publishers (two uncontrolled tabs, six rounds per engine) exposed two defects, fixed in `offline-cache.mjs`: (1) a publisher's pre-cleanup deleted the other publisher's in-flight staging cache, so the other update failed with `release has no complete staging marker`; (2) both publishers could pass the pre-write state re-read and both write the pointer, so one reported success for an update that the other overwrote (a lost update) and left an unreferenced cache. Writers now hold a Web Lock named by the deployment prefix; in every round both updates were published and both releases retained.
- A partial eviction, a total eviction and a corrupted byte of cached Wasm are each refused (no boot, `OFFLINE_INCOMPLETE` or `OFFLINE_DIGEST`, no network request). Re-staging a retained release whose bytes were evicted failed permanently before this work (the retained identity was treated as complete); it is now a repair that fetches and verifies every asset again and keeps the retained list free of duplicates.

### Lifecycle (P011-T06)

- A scheduler with two Workers and a queue of eight admits exactly ten of forty submissions and refuses the rest with `Worker queue is full`; all admitted jobs succeed with one value and the queue and Worker count return to zero.
- `dispose` terminates running and queued jobs (four of four `terminated`), none settles as `success` before or after, new work is refused with `Worker scheduler is disposed`, and no Worker is left.
- A document removed, or navigated away, while its job runs did not report a completion to the server in the final run of any engine; one earlier Firefox run did (see the end of this page).
- Hidden: a ten-job queue completes while the tab reports `hidden`.
- Chromium family, `Page.setWebLifecycleState` frozen for 6 s: the page observed `freeze` and `resume`; two jobs with a long deadline resumed and succeeded exactly once. A job with a 3 s deadline settled `timed_out` shortly after resume (about 7 s after its start): a deadline is a page timer, so wall-clock time spent frozen counts against it.
- Chromium family, `Memory.simulatePressureNotification` moderate then critical: running jobs finished with one value, a following queue succeeded, and the heap, node, document and listener counts before and after were equal. No eviction or purge was observable at this size.
- A long session of 150 scheduler lifecycles (three jobs each) plus 150 package loads left zero live Workers at every sample, a constant DOM, and, after garbage collection, a JS heap growth of under 1 MiB (the declared bound was 4 MiB) with the same document and listener counts.

### Real tab discard (P011-T06, P013-T05)

`khan/web/qualification/run-discard.mjs` (receipts `khan/evidence/web/lifecycle/discard/`, checks `khan/web/test/discard-receipts.test.mjs`) makes the browser itself unload a background tab. Chromium exposes discard to extensions only, so a probe extension with the `tabs` permission is loaded with `--load-extension` and `chrome.tabs.discard` is driven from its service worker over the DevTools protocol; the tab is later reactivated and reloads.

- Playwright Chromium 158 and system Edge 157 pass 2 of 2 scenarios (21 of 21 checks each). Branded system Chrome 157 does not load the extension, so it is recorded unmeasured with that reason.
- Lifecycle page: a control shows the completion ping fires for an undisturbed job; a 6 s job in a child document is discarded about 0.1 s after it starts; the server never sees a completion from it, not after the planned end plus 4 s and not after the restore. Reactivating the tab loads a new document (later `performance.timeOrigin`), with no Worker, and a fresh queue of six jobs succeeds with one value.
- Offline page: with release A staged and an A document open, the tab is discarded, the network is cut and the tab reactivated. The service worker registration and release A are intact, an A document boots under the worker with zero release bytes from the network, and no Access or authentication header is in any cache.
- Edge assigns a new tab id on discard; the runner reactivates the id that `chrome.tabs.discard` returns.
- Firefox 160 (system) passes 3 of 3 scenarios, 25 of 25 checks. It is driven through its own chrome scope: the browser is started with `--remote-allow-system-access` and `MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1`, and WebDriver BiDi `script.evaluate` with `moz:scope: "chrome"` runs `gBrowser.discardBrowser(tab, true)` (the tab becomes `pending`, its content process is released) and `gBrowser.selectedTab = tab` to reload it. The same two scenarios pass as in Chromium. A third scenario delivers the `memory-pressure` observer topic (`low-memory`, then `heap-minimize`, the notifications the OS memory monitor sends) to the browser's observers, with a counting observer proving delivery, while two jobs run: both succeed with one value, a following queue of ten succeeds and no Worker remains. Playwright Firefox 159 still cannot create a tab (`browsingContext.create timed out after 90 s`, as in the other lanes) and is recorded unmeasured. Firefox page freeze stays unmeasured: it has no freeze concept to drive.
- Not covered: Chromium's and Firefox's own automatic discard policy under memory pressure (the discard here is requested explicitly), Firefox page freeze, WebKit, mobile.

## Troubleshooting

| Symptom | Observed code or message | Meaning and action |
|---|---|---|
| Update does nothing and the old release keeps running | `QuotaExceededError` (code 22) or an empty `OFFLINE_FAILURE` with a `NS_ERROR_FILE_NO_DEVICE_SPACE` cleanup error | The storage quota refused the new release; the prior release is intact. Free origin storage or lower the retention (`maxReleases`) and stage again. |
| Update refused with `OFFLINE_BUSY` | "close that release before updating" | A tab still has a document of the release that retention would evict. Close it, then stage again. |
| Offline navigation shows `OFFLINE_INCOMPLETE` | 503 text from the worker | Cached bytes of that release were evicted. Stage the same release again from the network; it is repaired in place. |
| `OFFLINE_DIGEST` on an asset | 503 text from the worker | A cached byte no longer matches its pinned digest. Stage the release again. |
| `Worker queue is full` | admission error from `submit` | The queue bound was reached. Wait for jobs to settle or raise `maxQueue` within its limit. |
| `timed_out` shortly after a tab returns | job status | The tab was frozen or suspended while the deadline ran. Use a deadline longer than the longest expected suspension or resubmit. |
| `Worker scheduler is disposed` | admission error | The owning document or code disposed the scheduler; create a new one. |

## Not exercised

- Tab discard in WebKit and branded Chrome: no automatable discard is available there (Chromium and Firefox discard are covered above, requested explicitly rather than by the browser's own memory policy).
- Eviction was simulated (cache deletion, DevTools `Storage.clearDataForOrigin`); no browser-initiated eviction under real disk pressure was induced and `navigator.storage.persist()` was not requested.
- Firefox page freeze (no such concept); Firefox memory pressure is covered through the chrome-scope observer notification (see Real tab discard), not through BiDi.
- WebKit, Playwright Firefox, Android, iOS, Windows and macOS hosts, and OS-level memory exhaustion.
- A retained failing run of system Firefox, in which one completion was seen from a navigated-away document, is kept in `khan/evidence/web/lifecycle/retained/`. Five other Firefox runs of the same scenario passed (teardown 48 to 78 ms after the job started, against a planned 6 s). The failing run did not record the ping status or the teardown time, so the cause is not isolated and a genuine late completion in Firefox is not ruled out; the runner now records both.
