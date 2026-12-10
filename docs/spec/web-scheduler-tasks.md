# Structured task scheduler: equivalence, fallback and the thread-required error

Status: experimental. This documents the implementation of ADR-K025 acceptance criteria K025-AC01 to K025-AC04 for
PLAN-P011-T03 in `khan/web/worker-runtime.mjs` (`createTaskScheduler`), `khan/web/scalar-worker.mjs`, the manifest
`scheduler` section (`khan/web/web-manifest.mjs`, `khan/schemas/v1/khan-web-manifest.schema.json`, producer
`khan/src/web_dist.rs`) and the loader (`loaded.tasks()` in `khan/web/web-loader.mjs`). Nothing here is qualified; see
"Evidence and what is not measured".

## Task kinds

A task is a runtime task API over scalar entry points of the selected module, never a transformed threaded program. Only
structured APIs with declared semantics may use automatic scheduler substitution (ADR-K025 "Alternatives").

| Kind | Meaning | Equivalent across modes |
| --- | --- | --- |
| `parallel-map` | Apply a scalar entry with exactly one result to every item (an argument tuple, or a scalar for one-argument entries). Values come back in item order. | yes |
| `ordered-reduce` | Entry `(acc, item) -> acc` over one scalar type. Fold each fixed chunk from `init`, then fold the chunk partials in chunk order. Defined for any entry, associative or not; the result is the fixed-chunk fold, not a sequential fold. | yes |
| `shared-map` | `parallel-map` whose results are written into a `SharedArrayBuffer`-backed array (caller-supplied or allocated by the scheduler) that the caller can observe while the task runs, with optional per-chunk `progress` cells. | **no**: the contract is shared memory |

Reference semantics, identical in every mode:

- Items are split into chunks of `grain` items (default 64, 1 to 4096). The chunking does not depend on the mode or the worker count.
- Every chunk runs on its own fresh, private Wasm instance, items in index order. No instance is shared between chunks.
- The outcome is the list of values, or the failure of the lowest failing item (`failedIndex`, with the Wasm error code such as `R001`). Work beyond the lowest known failing chunk is skipped, so the reported failure never depends on timing.
- Output (print authority) is collected per chunk and delivered, in chunk order, to the synchronous `output` callback before the result resolves; `outputBytes` counts what was delivered.
- Submissions are validated and copied synchronously: types are checked exactly as the scalar ABI does (`i64` BigInt in range, `i32` integer in range, `bool` boolean, `f32`/`f64` numbers), so a shared column can never silently truncate a value.

## Modes

| Manifest mode | Runtime name | How a chunk runs | Requires |
| --- | --- | --- | --- |
| `shared-memory-workers` | `shared-memory` | Dedicated Workers claim chunks from a shared atomic counter and read/write shared typed-array columns (`SharedArrayBuffer`, `Atomics`); results are published by an atomic store of the chunk status | Worker, cross-origin isolation (COOP `same-origin` + COEP `require-corp`), a constructible `SharedArrayBuffer` that a Worker observes |
| `dedicated-worker` | `message-passing` | Dedicated Workers receive copied chunk messages and return copied results | Worker |
| `main-realm` | `single-thread` | The calling realm, one chunk at a time, yielding to the event loop between chunks (cooperative checkpoint); cancellation and deadlines are observed at the checkpoints | nothing |

The default for equivalent kinds is the manifest `scheduler.default` (`dedicated-worker` for Khan-produced dists: sustained
compute runs in dedicated Workers; shared memory is never the default). A caller may request a start mode. `shared-map` always
starts in `shared-memory-workers`.

## The manifest `scheduler` section

```json
"scheduler": {
  "modes": [{"name": "main-realm", "requires": []}, {"name": "dedicated-worker", "requires": ["worker"]},
            {"name": "shared-memory-workers", "requires": ["worker", "shared-memory"]}],
  "default": "dedicated-worker",
  "fallbacks": [
    {"from": "shared-memory-workers", "to": "dedicated-worker", "reasons": ["not-cross-origin-isolated", "shared-memory-unavailable"], "equivalent_for": ["parallel-map", "ordered-reduce"]},
    {"from": "shared-memory-workers", "to": "main-realm", "reasons": ["worker-create-failed", "worker-csp-denied"], "equivalent_for": ["parallel-map", "ordered-reduce"]},
    {"from": "dedicated-worker", "to": "main-realm", "reasons": ["worker-create-failed", "worker-csp-denied"], "equivalent_for": ["parallel-map", "ordered-reduce"]}
  ],
  "isolation": {"coop": "same-origin", "coep": "require-corp"},
  "shared_memory_scheduler": true
}
```

The producer (`khan build --wasm-feature-sets`) declares `shared-memory-workers` and its fallbacks exactly when the dist has a
`threads` module (which already needs the isolation headers); every dist declares `dedicated-worker -> main-realm`. The strict
validator (`validateScheduler`, error `M019`; `M001`/`M002` for malformed or unknown fields) and the JSON schema accept the same
shapes. A fallback is valid only if:

- `from` and `to` are declared modes, `from` is not `main-realm`, and `to` needs strictly less of the platform than `from`;
- every reason is one `from` can report (`worker-csp-denied` is a subset of `worker-create-failed`), and no reason is claimed twice for one `from`;
- `equivalent_for` is non-empty and lists only kinds whose semantics are identical in both modes. `shared-map` can never be listed.

`shared_memory_scheduler` is true exactly when `shared-memory-workers` is declared; isolation headers are declared exactly when
a `threads` module exists or that mode is declared. Manifests written before fallbacks existed (empty `fallbacks`, flag false)
remain valid.

## Selection and the thread-required error

For a submission the scheduler starts at the requested or default mode and tries to start it: a Worker is constructed and must
answer a handshake; in shared mode the Worker must also write a magic value into a `SharedArrayBuffer` the page created and
the page must read it back (shared memory is observed, not assumed). If the mode cannot start, the observed reason is one of
`not-cross-origin-isolated`, `shared-memory-unavailable`, `worker-create-failed`, `worker-csp-denied` (a `securitypolicyviolation`
for `worker-src`, `child-src`, `script-src` or Trusted Types, or a `SecurityError`, observed while creating the Worker). The
scheduler then looks for a declared fallback `from` this mode listing this reason; it is taken only if `equivalent_for` lists the task kind.
Otherwise the task result is

```js
{status: 'failed', error: {name: 'ThreadRequiredError', code: 'W010', message}, selection: {requested, attempts, selected: null}}
```

No work has run. Every result, successful or not, carries `selection.attempts` (`{mode, outcome: 'selected' | 'unavailable', reason, detail}`),
`declared_mode` (the manifest mode that ran) and `mode` (`shared-memory`, `message-passing` or `single-thread`). Without
cross-origin isolation the scheduler never constructs a Worker or a `SharedArrayBuffer` for a shared-memory request.
`capabilities: {workers, isolated, sharedArrayBuffer: false}` can only disable what the platform offers (tests and deployment models);
it cannot claim a capability.

A Trusted Types document must pass `scriptUrlPolicy` (any object with `createScriptURL`) to `createTaskScheduler`/`loaded.tasks()`; the scheduler
hands the Worker constructor the minted `TrustedScriptURL`.

## API

```js
const loaded = await loadWebPackage({baseUrl, output});
const tasks = loaded.tasks({platform: 'browser', maxWorkers: 3});       // createTaskScheduler over the selected module
const run = tasks.submit({kind: 'parallel-map', entry: 'square', items: [1n, 2n, 3n], grain: 8, output});
const result = await run.result;                                          // run.cancel(), run.terminate()
await tasks.dispose();
```

`submit` throws synchronously for invalid configuration or input; an accepted task resolves exactly once with `success`, `failed`,
`cancelled`, `timed_out` or `terminated`. Cancellation and deadlines terminate Workers (worker modes) or take effect at the next
chunk checkpoint (single-thread; the stall is bounded by one chunk of `grain` items). Workers are discarded after every task.

## Evidence and what is not measured

Node (real `node:worker_threads` and real Wasm from `khan build --wasm-feature-sets`, fixture `qualification/programs/tasks.kh`):
`khan/web/test/worker-tasks.test.mjs` (14 tests) and `test/scheduler-manifest.test.mjs` pass together with `web-manifest.test.mjs` and
`worker-runtime.test.mjs` (102 tests in the last run). They cover agreement of the three modes for `i64`, `f64`, `bool` and `i32` maps and for a
non-associative `f64` ordered reduce against an independent JavaScript reference, lowest-failing-item failures, item-ordered output,
`shared-map` live progress and every W010 route, declared-versus-undeclared fallbacks, induced Worker-creation failure (a nonexistent Worker
URL), single-thread checkpoints and cancellation, Worker-mode cancellation, deadline and disposal, and the fixed Worker protocol.

Real browsers (`khan/web/qualification/run-scheduler.mjs`, receipts in `khan/evidence/web/scheduler/`, structure checked by
`test/scheduler-receipts.test.mjs`): the `tasks` web-dist is served under five deployments (isolated; non-isolated; isolated with
`worker-src 'none'`; non-isolated with `worker-src 'none'`; isolated with the page's `Worker` constructor made to throw). Each
receipt binds the deployment's served policy hash to the response heads the server actually sent. The page runs 8 task cases in all 3
modes (24 cells per deployment), the two default-mode cases, `shared-map`, and a lifecycle pass (full run, cancellation, deadline,
dispose) per mode, and records the event-loop gap against a declared 250 ms loopback budget.

| Engine | Result |
| --- | --- |
| Chrome 157, Edge 157, Chrome for Testing 158, Firefox 160, Firefox 159 | 5/5 deployments pass: all 24 cells per deployment equal the reference and each other; fallbacks name their reason; `shared-map` runs only where isolated and otherwise fails W010; a non-isolated page constructs no Worker for a shared-memory request; no Worker is left alive |
| GNOME Web 50.6 (WebKitGTK) | 1 pass, 3 `observed-divergence`, 1 `fail` (retained, not edited away): `SharedArrayBuffer` is undefined although `crossOriginIsolated` is true, so isolated pages land in `main-realm` instead of the expected modes and a shared-memory request is classified `shared-memory-unavailable` (not `worker-csp-denied`/`worker-create-failed`) when Workers are also denied; in the non-isolated deployment a `dedicated-worker` map task hung until its 40 s deadline in the running phase (the Worker was created and the mode selected) and was reported `timed_out`. That hang is a failure of the scheduler or the engine on this host; it was not diagnosed and an earlier run hung at a different task |
| Playwright WebKit 2370 | `unmeasured`: the bundle does not launch (exit 127, missing `libicu` 74 and `libjpeg` 8) |

Not measured: Safari, iOS, Android, Windows and macOS; background-tab throttling, freeze and discard against structured tasks; DOM and GPU realm
ownership (tasks run scalar CPU Wasm only, so P011-T03's realm clause is open); sustained or memory-pressure stress; embedded third-party
deployments; production CDN headers; browser-flag runs (none were used). The list is in each receipt index (`unmeasured_gates`).
Dist loaders alone do not prove equivalence outside the scalar entries of this fixture, and every receipt says `qualification: "not-qualified"`.

## One decision record per launch (P011-T02, P011-T03, Proposed)

`khan/web/launch-record.mjs` puts the scheduler's decision beside the execution plan of [web-wgsl-targets.md](web-wgsl-targets.md) (backend and CPU feature set, from `execution-plan.mjs`): `predictScheduler` walks the manifest's declared `scheduler.fallbacks` from the requested mode using only deployment facts (`workers`, `isolated`, `sharedArrayBuffer`, `workerConstructorThrows`) and the served Content-Security-Policy, evaluated by `workerPolicy` along the Worker fetch-directive chain `worker-src` → `child-src` → `script-src` → `default-src`; `launchRecord` then attaches what the running scheduler reported and states whether the two agree. It throws on an attempt chain that is not a path through the declared fallbacks (an unknown reason, a jump no row allows, a silent downgrade); a mere disagreement is kept in `agreement`, never hidden. The reason vocabulary is the one of `FALLBACK_REASONS`.

Evidence: `khan/web/test/launch-record.test.mjs` compares the prediction with the real scheduler on real Node Workers for every request × task kind × disabled capability (80 cases) and checks the feature-set rule over reported probes against `selectFeatureSet` for every host combination. `khan/web/qualification/run-launch.mjs` (receipts `khan/evidence/web/scheduler/launch/`, checks `test/launch-receipts.test.mjs`) serves the real `tasks` dist under nine deployments, the five scheduler variants and four strict Worker-CSP variants (no `worker-src`; `child-src 'none'`; `worker-src blob:` only; `worker-src` naming the page origin). System Chrome 157, system Edge 157, Playwright Chromium 158, system Firefox 160 and Playwright Firefox 159 each pass 9 of 9 variants: for all seven task submissions per variant the observed attempts equal the prediction, the landing modes equal an expectation written per variant independently of both, and the plan's feature set equals the browser loader's. WebKit is unmeasured (no remote-control protocol). Limits: the CPU-only `tasks` package exercises only the `cpu-only` plan row here, Trusted Types, nonce and report-only variants stay in the policy suite, and a loopback server stands in for a CDN.
