# Local scalar Worker execution

The same production Worker path also executes scalar wrappers around internal
Copy records under [schema2 copy-records-wasm-0](../docs/spec/wasm-copy-records.md).
The worker repeats canonical descriptor, embedded ABI and physical export checks
before instantiation. Actual Node tests cover mixed internal buffers, record loops,
parent responsiveness, cancellation and deadline termination. This adds no public
aggregate arguments/results or real-browser qualification.

`worker-runtime.mjs` runs each scalar Wasm invocation in a fresh dedicated Worker. Node 24 uses actual `node:worker_threads`; browsers use a module Web Worker. Jobs exchange copied messages and have private Wasm instances. `createTaskScheduler` adds structured tasks (`parallel-map`, `ordered-reduce`, `shared-map`) that run in shared-memory, message-passing or single-thread mode with manifest-declared, equivalence-marked fallbacks and a typed thread-required error (`W010`); see [web-scheduler-tasks.md](../docs/spec/web-scheduler-tasks.md). This is an experimental P011 implementation slice, without structured language tasks (the tasks are runtime APIs over scalar entry points), GPU work, or browser qualification.

Generate the compiler fixture and run the real-worker tests locally:

```sh
cargo test --manifest-path khan/Cargo.toml --test wasm
node --test --test-isolation=none khan/web/test/worker-runtime.test.mjs
```

The Node tests execute compiler-produced `square`, `main`, and `fail` exports. A separate actual Wasm module prints and then loops forever, proving parent event-loop responsiveness, cancellation, output-callback failure handling, and timeout termination. Tests also cover copied inputs, bounded queues, validation failures, output limits, queued deadlines, disposal, and a rejected network import. Lifecycle regressions exercise disposal or queue-filling from input getters/serialization, cancellation during startup, callbacks cancelling/disposing against buffered results, and deadline cleanup after a public handle is discarded. Execution is never mocked.

```js
import {readFile} from 'node:fs/promises';
import {createWorkerScheduler} from './khan/web/worker-runtime.mjs';

const manifest = JSON.parse(await readFile('khan/target/wasm-tests/scalar.web.json', 'utf8'));
const bytes = new Uint8Array(await readFile('khan/target/wasm-tests/scalar.wasm'));
const scheduler = createWorkerScheduler({maxWorkers: 2, maxQueue: 8, timeoutMs: 5000});
try {
  const job = scheduler.submit({manifest, bytes, name: 'square', args: [7n],
    output: text => process.stdout.write(text)});
  const outcome = await job.result;
  if (outcome.status === 'success') console.log(outcome.value); // 49n
  else console.error(outcome);
} finally {
  await scheduler.dispose();
}
```

`createWorkerScheduler({maxWorkers = 1, maxQueue = 16, timeoutMs = 5000, platform = 'auto'})` returns an immutable scheduler. `platform` may explicitly select `node` or `browser`. `submit({manifest, bytes, name, args = [], output, maxOutputBytes = 1048576, timeoutMs, signal})` returns an immutable `{id, result, cancel, terminate}` handle. The manifest, bytes, and dense scalar arguments are snapshotted synchronously before queueing; no transfer list or shared backing store crosses this protocol. Scalar values use the existing wrapper's ABI, including `BigInt` for `i64`.

The scheduler limits workers to 1–32 and waiting jobs to 0–1024. Each module is at most 8 MiB, serialized manifest at most 1 MiB, argument list at most 4096 scalars, and output at most 1 MiB. Defaults retain at most 17 jobs' copied data plus engine/runtime overhead; tighter queue and worker limits reduce that bound. Wasm memory budgets remain the validated package contract. These limits do not establish a process-wide memory quota or a hard real-time CPU guarantee.

Submission configuration errors, unsupported input shapes, and queue overflow throw synchronously. Accepted jobs always resolve their `result` exactly once:

| Status | Meaning |
| --- | --- |
| `success` | `{id, status, value, outputBytes}` after execution and worker termination. |
| `failed` | `{id, status, error: {name, message, code}}` for validation, scalar ABI, execution, output, or worker failures. |
| `cancelled` | Explicit `job.cancel()` or `AbortSignal`, including cancellation before execution. |
| `timed_out` | Deadline expired; queued work is removed or its active worker is terminated. |
| `terminated` | `job.terminate()` or scheduler disposal. |

Deadlines include queue waiting, worker startup, validation, and execution. Timer scheduling and worker termination depend on the host event loop; callbacks should stay short. Cancellation is host termination for this scalar profile, rather than cooperative checkpoints inside Khan code. `cancel()` and `terminate()` return whether they won the terminal-state race. A terminal outcome resolves after Node confirms worker termination; browser `Worker.terminate()` has no completion promise. Partial output already delivered remains visible for traps, cancellation, timeout, and callback failures.

Output authority is explicit. A package importing scalar output functions requires `output` even when the selected export itself does not print. The worker sends `{type: 'output', text}` messages and the scheduler invokes `output(text, {id, type: 'output'})` in delivery order before resolving success. Output callbacks must be synchronous; thrown exceptions or returned promises produce `R104` and terminate the worker. Async callback rejection is consumed when reporting that explicit failure. The scalar wrapper enforces output bytes and reports `R102` on exhaustion. The CPU-only Wasm instance receives validated scalar print and defined-failure imports, plus the private bounded buffer imports in resource-wasm-0; it receives no network, filesystem, DOM, GPU, or arbitrary JavaScript execution capability. The fixed worker module is application host code, not an operating-system security sandbox.

`snapshot()` reports `{state, active, queued, maxWorkers, maxQueue}`. `dispose()` immediately rejects new submissions, terminates active jobs, removes queued work, and returns an idempotent promise that awaits cleanup. State progresses from `ready` to `disposing` to `disposed`. Admission is rechecked after synchronous input copying, because getters or `toJSON` can change scheduler state. An active worker retains its capacity slot until termination completes, including cancellation and disposal. The scheduler retains jobs independently of their public handles, so discarding a handle does not release the slot or suppress deadline cleanup. Workers are discarded after every job, so a poisoned/trapped instance cannot affect a later invocation. There are no persistent Worker handles or raw Wasm instances exposed to callers.

Worker error codes are `W001` for construction/submission failure, `W002` for asynchronous worker loading/execution or premature exit, `W003` for protocol/decoding failure, and `W004` for a reported termination failure. Existing scalar errors retain their codes. No failure runs the job on the caller thread or silently selects another scheduler.

The browser branch loads `scalar-worker.mjs`, `worker-runtime.mjs` (the Worker imports its chunk runner), `wasm-runtime.mjs`, `wasm-binary.mjs`, `buffer-runtime.mjs` and `format-scalars.mjs` relative to this module. Applications must serve those module assets with suitable origin, MIME, CSP Worker/module policy, and secure-context crypto access. Copied-message Workers do not require shared-memory isolation headers; the `shared-memory-workers` scheduler mode does (COOP `same-origin` + COEP `require-corp`). In this implementation, a browser Worker means a Web Worker, not a Cloudflare Worker.

Local evidence: Node 24 execution (`test/worker-tasks.test.mjs`, `test/worker-runtime.test.mjs`) and real-browser receipts for the structured-task scheduler under `khan/evidence/web/scheduler/` (see [web-scheduler-tasks.md](../docs/spec/web-scheduler-tasks.md)). The absent-browser-Worker test proves an explicit failure in Node; the browser receipts show actual Worker loading and CSP `worker-src` denial per engine. Background throttling, direct/embedded deployment beyond those receipts, DOM/GPU realm ownership, and K025-AC01–AC04 qualification remain open. This implementation does not imply a complete P011 track or language, any approved deployment, or permission to publish.


The resource profile uses the same worker scheduler and scalar entry API. Internal compiled functions can allocate, borrow, move and clean up buffers, but submission arguments/results cannot expose raw buffer tokens. Actual Node worker tests execute the compiler-produced buffer fixture and reject internal buffer-only entries. All resource payload/handle limits and poisoning rules apply per worker instance; physical browser behavior remains unqualified.
