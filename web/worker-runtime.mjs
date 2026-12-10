import {instantiatePackage, snapshotPackageManifest} from './wasm-runtime.mjs';
/** Experimental copied-message scalar jobs; each invocation owns a dedicated Worker. */
function boundedInteger(value, minimum, maximum, name) {
  if (!Number.isSafeInteger(value) || value < minimum || value > maximum) {
    throw new RangeError(`${name} must be an integer between ${minimum} and ${maximum}`);
  }
}
function errorRecord(error, code) {
  return Object.freeze({name: typeof error?.name === 'string' ? error.name : 'Error',
    message: typeof error?.message === 'string' ? error.message : String(error),
    code: code ?? (typeof error?.code === 'string' ? error.code : undefined)});
}

/**
 * One dedicated Worker behind a platform-neutral handle. Node 24 uses `node:worker_threads`, browsers a module Web Worker.
 * `listen(onMessage, onFatal)` delivers decoded messages and terminal Worker failures (W002 loading/execution/exit,
 * W003 message decoding) as error records. Construction failures throw (the caller records W001 or classifies the reason).
 * `proceed()` is consulted after any asynchronous import and before the Worker exists, so a job cancelled during
 * startup never creates one. The handle never runs the job on the caller thread.
 */
async function spawnWorker({node, url, name, scriptUrlPolicy, proceed = () => true}) {
  let onMessage = () => {}; let onFatal = () => {};
  if (node) {
    // Kept inside try/catch: bundlers (esbuild) treat an unresolvable dynamic import in a try block as optional, which is how a
    // browser bundle of this module has always built; the Node branch is never reached in a browser.
    let Worker;
    try { ({Worker} = await import('node:worker_threads')); } catch (error) { throw error; }
    if (!proceed()) return undefined;
    const worker = new Worker(url, {type: 'module', execArgv: []});
    const message = value => onMessage(value);
    const failed = error => onFatal(errorRecord(error, 'W002'));
    const exited = code => onFatal(errorRecord(new Error(`scalar Worker exited before its result (${code})`), 'W002'));
    worker.on('message', message); worker.on('error', failed); worker.on('exit', exited);
    return {
      post: value => worker.postMessage(value),
      listen(messageHandler, fatalHandler) { onMessage = messageHandler; onFatal = fatalHandler; },
      terminate: () => worker.terminate(),
      detach() { worker.off('message', message); worker.off('error', failed); worker.off('exit', exited); },
    };
  }
  if (typeof globalThis.Worker !== 'function') throw new Error('browser Worker is unavailable');
  if (!proceed()) return undefined;
  const worker = new globalThis.Worker(scriptUrlPolicy ? scriptUrlPolicy.createScriptURL(url.href) : url, {type: 'module', name});
  const message = event => onMessage(event.data);
  const failed = event => {
    event.preventDefault?.();
    onFatal(errorRecord(new Error(event.message || 'browser Worker loading/execution failed'), 'W002'));
  };
  const undecodable = () => onFatal(errorRecord(new Error('Worker message decoding failed'), 'W003'));
  worker.addEventListener('message', message); worker.addEventListener('error', failed); worker.addEventListener('messageerror', undecodable);
  return {
    post: value => worker.postMessage(value),
    listen(messageHandler, fatalHandler) { onMessage = messageHandler; onFatal = fatalHandler; },
    terminate: () => worker.terminate(),
    detach() { worker.removeEventListener('message', message); worker.removeEventListener('error', failed); worker.removeEventListener('messageerror', undecodable); },
  };
}

export function createWorkerScheduler({maxWorkers = 1, maxQueue = 16, timeoutMs = 5000,
  platform = 'auto', workerUrl, scriptUrlPolicy} = {}) {
  // A web-dist loader passes the manifest-resolved Worker URL; only the source tree falls back to adjacency.
  if (workerUrl !== undefined && !(workerUrl instanceof URL)) throw new TypeError('workerUrl must be a URL');
  // A document that enforces `require-trusted-types-for 'script'` accepts a Worker URL only as a TrustedScriptURL its own policy minted.
  if (scriptUrlPolicy !== undefined && typeof scriptUrlPolicy?.createScriptURL !== 'function') throw new TypeError('scriptUrlPolicy must provide createScriptURL');
  boundedInteger(maxWorkers, 1, 32, 'maxWorkers');
  boundedInteger(maxQueue, 0, 1024, 'maxQueue');
  boundedInteger(timeoutMs, 1, 2147483647, 'timeoutMs');
  if (!['auto', 'node', 'browser'].includes(platform)) throw new Error('unknown Worker platform');
  const node = platform === 'node' || (platform === 'auto' && typeof process !== 'undefined' && !!process.versions?.node);
  const queue = []; const active = new Set(); const jobs = new Map();
  let state = 'ready'; let nextId = 1; let disposal;

  function checkAdmission() {
    if (state !== 'ready') throw new Error(`Worker scheduler is ${state}`);
    if (active.size >= maxWorkers && queue.length >= maxQueue) throw new Error('Worker queue is full');
  }

  function dispatch() {
    while (state === 'ready' && active.size < maxWorkers && queue.length) {
      const job = queue.shift(); job.state = 'running'; active.add(job); void launch(job);
    }
  }

  function finish(job, outcome) {
    if (job.state === 'settling' || job.state === 'finished') return false;
    job.state = 'settling'; clearTimeout(job.timer);
    job.signal?.removeEventListener('abort', job.abort);
    const queuedIndex = queue.indexOf(job); if (queuedIndex !== -1) queue.splice(queuedIndex, 1);
    job.completion = (async () => {
      let terminal = outcome;
      try {
        if (job.worker) await job.worker.terminate();
      } catch (error) {
        terminal = {status: 'failed', error: errorRecord(error, 'W004')};
      }
      // Keep error listeners until termination completes: a racing Worker error
      // must not become an unhandled EventEmitter error during cancellation.
      job.detach?.();
      job.worker = undefined; job.payload = undefined; job.output = undefined;
      job.state = 'finished'; active.delete(job); jobs.delete(job.id);
      job.resolve(Object.freeze({id: job.id, ...terminal})); dispatch();
    })();
    return true;
  }

  function message(job, event) {
    if (job.state !== 'running') return;
    if (event?.type === 'output' && typeof event.text === 'string' && job.output) {
      try {
        const returned = job.output(event.text, Object.freeze({id: job.id, type: 'output'}));
        if (returned && typeof returned.then === 'function') {
          // Consume eventual rejection while returning an explicit callback failure.
          void Promise.resolve(returned).catch(() => {});
          throw new Error('output callback must be synchronous');
        }
      } catch (error) {
        finish(job, {status: 'failed', error: errorRecord(new Error('R104: output callback failed', {cause: error}), 'R104')});
      }
    } else if (event?.type === 'result' && event.status === 'success') {
      finish(job, {status: 'success', value: event.value, outputBytes: event.outputBytes});
    } else if (event?.type === 'result' && event.status === 'failed') {
      finish(job, {status: 'failed', error: errorRecord(event.error)});
    } else {
      finish(job, {status: 'failed', error: errorRecord(new Error('invalid scalar Worker message'), 'W003')});
    }
  }

  async function launch(job) {
    try {
      const url = workerUrl ?? new URL('./scalar-worker.mjs', import.meta.url);
      const worker = await spawnWorker({node, url, name: `khan-scalar-${job.id}`, scriptUrlPolicy, proceed: () => job.state === 'running'});
      if (!worker) return;
      job.worker = worker; job.detach = () => worker.detach();
      worker.listen(value => message(job, value), error => finish(job, {status: 'failed', error}));
      worker.post(job.payload);
    } catch (error) {
      finish(job, {status: 'failed', error: errorRecord(error, 'W001')});
    }
  }

  return Object.freeze({
    submit({manifest, bytes, name, args = [], output, timeoutMs: deadline = timeoutMs,
      maxOutputBytes = 1048576, signal} = {}) {
      checkAdmission();
      boundedInteger(deadline, 1, 2147483647, 'timeoutMs');
      boundedInteger(maxOutputBytes, 0, 1048576, 'maxOutputBytes');
      if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0 || bytes.byteLength > 8388608) throw new Error('invalid Wasm byte budget');
      if (typeof name !== 'string' || !Array.isArray(args)) throw new Error('invalid scalar Worker call');
      if (output !== undefined && typeof output !== 'function') throw new Error('output must be a synchronous callback');
      if (signal !== undefined && !(signal instanceof AbortSignal)) throw new Error('signal must be an AbortSignal');
      // No transfers or shared memory: snapshot caller data before any asynchronous work.
      const ownedBytes = new Uint8Array(bytes);
      const argumentCount = args.length;
      if (argumentCount > 4096) throw new Error('invalid scalar argument budget');
      const ownedArgs = [];
      for (let index = 0; index < argumentCount; index++) {
        if (!Object.hasOwn(args, index)) throw new Error('missing dense argument');
        const value = args[index];
        if (!['number', 'bigint', 'boolean'].includes(typeof value)) throw new Error('invalid scalar Worker argument');
        ownedArgs.push(value);
      }
      // Manifest is the wrapper's JSON schema; serialization excludes shared
      // backing stores and non-JSON objects from the Worker protocol.
      const encodedManifest = JSON.stringify(snapshotPackageManifest(manifest));
      if (typeof encodedManifest !== 'string' || new TextEncoder().encode(encodedManifest).length > 1048576) throw new Error('invalid manifest byte budget');
      const payload = {type: 'execute', manifest: JSON.parse(encodedManifest), bytes: ownedBytes,
        name, args: ownedArgs, outputEnabled: !!output, maxOutputBytes};
      // Getters/toJSON above can synchronously submit jobs or dispose this
      // scheduler. Admission must use the resulting state, not the earlier check.
      checkAdmission();
      let resolve; const result = new Promise(done => {resolve = done;});
      const job = {id: nextId++, state: 'queued', payload, output, signal, resolve};
      jobs.set(job.id, job);
      job.abort = () => finish(job, {status: 'cancelled'});
      const task = Object.freeze({id: job.id, result,
        cancel: () => finish(job, {status: 'cancelled'}),
        terminate: () => finish(job, {status: 'terminated'})});
      if (signal?.aborted) {
        finish(job, {status: 'cancelled'});
      } else {
        signal?.addEventListener('abort', job.abort, {once: true});
        job.timer = setTimeout(() => finish(job, {status: 'timed_out'}), deadline);
        queue.push(job); dispatch();
      }
      return task;
    },
    snapshot() {return Object.freeze({state, active: active.size, queued: queue.length, maxWorkers, maxQueue});},
    dispose() {
      if (disposal) return disposal;
      state = 'disposing';
      const pending = [...jobs.values()];
      for (const job of pending) finish(job, {status: 'terminated'});
      disposal = Promise.all(pending.map(job => job.completion)).then(() => {state = 'disposed';});
      return disposal;
    },
  });
}

/* ------------------------------------------------------------------------------------------------------------------
 * Structured tasks and scheduler equivalence (ADR-K025, PLAN-P011-T03).
 *
 * A structured task is a runtime task API with declared semantics, never an arbitrary threaded program:
 *   parallel-map    map one scalar entry over items; values come back in item order.
 *   ordered-reduce  fold a scalar entry `(acc, item) -> acc` over fixed chunks, then fold the chunk partials in order.
 *   shared-map      parallel-map whose results are written into a caller-supplied SharedArrayBuffer-backed array that
 *                   the caller may observe while the task runs. This contract IS shared memory: no other mode can
 *                   provide it, so it is never marked equivalent and never falls back.
 * Equivalence is by construction. Items are split into chunks of a fixed `grain` that does not depend on the mode; every
 * chunk runs on its own fresh private Wasm instance, items in index order; the modes differ only in which realm runs a
 * chunk and how data travels (shared columns + Atomics work-claiming, copied messages, or the calling realm with
 * cooperative yields). The outcome is the values, or the failure of the lowest failing item, in every mode.
 *
 * The manifest's `scheduler` section declares the modes and which fallbacks exist. A mode that cannot start (no Worker,
 * a CSP that denies it, no cross-origin isolation, no shared memory) falls back along `scheduler.fallbacks` only when the
 * entry lists the observed reason AND the task kind as equivalent; otherwise the task fails with the typed
 * ThreadRequiredError (code W010). Nothing downgrades silently: every result carries the attempted modes and reasons.
 * ---------------------------------------------------------------------------------------------------------------- */

// The tables below repeat web-manifest.mjs (SCHEDULER_MODES, TASK_KINDS, FALLBACK_REASONS): this module keeps the
// import graph {wasm-runtime} because qualification pages and dist loaders serve it on its own. test/worker-tasks.test.mjs
// asserts the two copies are equal.
export const MODE_NAMES = Object.freeze({'shared-memory-workers': 'shared-memory', 'dedicated-worker': 'message-passing', 'main-realm': 'single-thread'});
export const TASK_KINDS = Object.freeze({
  'parallel-map': Object.freeze({equivalent: true}),
  'ordered-reduce': Object.freeze({equivalent: true}),
  'shared-map': Object.freeze({equivalent: false}),
});
export const THREAD_REQUIRED = 'W010';
const COLUMNS = Object.freeze({i32: Int32Array, bool: Int32Array, i64: BigInt64Array, f32: Float64Array, f64: Float64Array});
/** Typed-array column that holds values of a scalar ABI type in shared memory (f32 values are exact in a double). */
export function columnConstructor(type) {
  const constructor = COLUMNS[type];
  if (!constructor) throw new TypeError(`no shared column for ${type}`);
  return constructor;
}
export const toColumn = (type, value) => (type === 'bool' ? (value ? 1 : 0) : value);
export const fromColumn = (type, value) => (type === 'bool' ? value !== 0 : value);
const errorFields = error => ({name: typeof error?.name === 'string' ? error.name : 'Error',
  message: typeof error?.message === 'string' ? error.message : String(error), code: typeof error?.code === 'string' ? error.code : undefined});

/**
 * Run one chunk of a task on a fresh private instance, items in order, stopping at the first failing item.
 * `op` is `map` (items are argument tuples) or `fold` (items are scalars folded onto `init`). Used by Workers and by the
 * calling realm, so every mode executes the same code. Returns `{ok, values|value, output}` or `{ok: false, failedAt, error, output}`.
 */
export async function runTaskChunk(manifest, bytes, {name, op, items, init, firstIndex = 0, maxOutputBytes, outputEnabled}) {
  let output = ''; let runtime;
  try {
    const options = {maxOutputBytes};
    if (outputEnabled) options.output = text => { output += text; };
    runtime = await instantiatePackage(manifest, bytes, options);
    if (op === 'map') {
      const values = [];
      for (let index = 0; index < items.length; index++) {
        try { values.push(runtime.call(name, items[index])); } catch (error) { return {ok: false, failedAt: firstIndex + index, error: errorFields(error), output}; }
      }
      return {ok: true, values, output};
    }
    let accumulator = init;
    for (let index = 0; index < items.length; index++) {
      try { accumulator = runtime.call(name, [accumulator, items[index]]); } catch (error) { return {ok: false, failedAt: firstIndex + index, error: errorFields(error), output}; }
    }
    return {ok: true, value: accumulator, output};
  } catch (error) {
    return {ok: false, failedAt: firstIndex, error: errorFields(error), output};
  } finally {
    runtime?.dispose();
  }
}

function checkScalar(type, value, what) {
  const fits = type === 'i64' ? typeof value === 'bigint' && value >= -(1n << 63n) && value < (1n << 63n)
    : type === 'i32' ? Number.isInteger(value) && value >= -2147483648 && value <= 2147483647
    : type === 'bool' ? typeof value === 'boolean'
    : type === 'f32' ? typeof value === 'number' && (!Number.isFinite(value) || Math.abs(value) <= 3.4028234663852886e38)
    : type === 'f64' && typeof value === 'number';
  if (!fits) throw new TypeError(`${what} does not fit ${type}`);
}

const STOP = Symbol('khan-task-stopped');
const delay = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));
/** Cooperative checkpoint of the single-thread mode: let the event loop run input, timers and cancellation. */
const checkpoint = () => (typeof setImmediate === 'function' ? new Promise(resolve => setImmediate(resolve)) : delay(0));
const WORKER_POLICY_DIRECTIVES = new Set(['worker-src', 'child-src', 'script-src', 'script-src-elem', 'default-src', 'require-trusted-types-for', 'trusted-types']);

/**
 * A scheduler for structured tasks over one package module. `scheduler` is the validated `scheduler` section of the
 * package manifest; `manifest` and `bytes` are the module's ABI record and Wasm bytes (as for createWorkerScheduler).
 * `capabilities` can only DISABLE what the platform offers (`workers`, `isolated`, `sharedArrayBuffer` set to false) so a
 * deployment can be modelled; it can never claim a capability the platform lacks.
 */
export function createTaskScheduler({scheduler, manifest, bytes, workerUrl, scriptUrlPolicy, maxWorkers = 4, maxTasks = 4,
  platform = 'auto', timeoutMs = 30000, handshakeMs = 5000, capabilities = {}} = {}) {
  if (workerUrl !== undefined && !(workerUrl instanceof URL)) throw new TypeError('workerUrl must be a URL');
  if (scriptUrlPolicy !== undefined && typeof scriptUrlPolicy?.createScriptURL !== 'function') throw new TypeError('scriptUrlPolicy must provide createScriptURL');
  boundedInteger(maxWorkers, 1, 32, 'maxWorkers'); boundedInteger(maxTasks, 1, 64, 'maxTasks');
  boundedInteger(timeoutMs, 1, 2147483647, 'timeoutMs'); boundedInteger(handshakeMs, 1, 60000, 'handshakeMs');
  if (!['auto', 'node', 'browser'].includes(platform)) throw new Error('unknown Worker platform');
  if (!Array.isArray(scheduler?.modes) || !Array.isArray(scheduler.fallbacks) || typeof scheduler.default !== 'string') throw new TypeError('scheduler must be the validated manifest scheduler section');
  const declared = new Map(scheduler.modes.map(mode => [mode.name, mode]));
  if (!declared.has('main-realm') || !declared.has(scheduler.default)) throw new TypeError('scheduler must declare main-realm and its default mode');
  if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0 || bytes.byteLength > 8388608) throw new Error('invalid Wasm byte budget');
  const ownedBytes = new Uint8Array(bytes);
  const abi = JSON.parse(JSON.stringify(snapshotPackageManifest(manifest)));
  const node = platform === 'node' || (platform === 'auto' && typeof process !== 'undefined' && !!process.versions?.node);
  const jobs = new Map();
  let state = 'ready'; let nextId = 1; let disposal;

  /** Validate and normalise a submission synchronously; nothing is shared with the caller afterwards. */
  function plan(options) {
    const {kind, entry, items, init, grain = 64, results, progress} = options;
    if (!Object.hasOwn(TASK_KINDS, kind)) throw new TypeError(`unknown task kind ${JSON.stringify(kind)}`);
    const f = abi.functions?.[entry];
    if (typeof entry !== 'string' || !f?.callable) throw new TypeError('entry must name a callable scalar entry point');
    if (f.outputs.length !== 1) throw new TypeError('structured tasks need an entry with exactly one scalar result');
    boundedInteger(grain, 1, 4096, 'grain');
    if (!Array.isArray(items) || items.length === 0 || items.length > 1048576) throw new RangeError('items must be a non-empty dense list of at most 1048576');
    const count = items.length; const chunks = Math.ceil(count / grain);
    if (chunks > 65536) throw new RangeError('too many chunks; raise grain');
    const reduce = kind === 'ordered-reduce';
    const outputType = f.outputs[0];
    const normalized = [];
    if (reduce) {
      if (f.inputs.length !== 2 || f.inputs[0] !== f.inputs[1] || f.inputs[0] !== outputType) throw new TypeError('ordered-reduce needs an entry (acc, item) -> acc of one scalar type');
      checkScalar(outputType, init, 'init');
      for (let index = 0; index < count; index++) {
        if (!Object.hasOwn(items, index)) throw new TypeError('items must be dense');
        checkScalar(outputType, items[index], `item ${index}`); normalized.push(items[index]);
      }
    } else {
      if (init !== undefined) throw new TypeError('init belongs to ordered-reduce');
      for (let index = 0; index < count; index++) {
        if (!Object.hasOwn(items, index)) throw new TypeError('items must be dense');
        const tuple = Array.isArray(items[index]) ? items[index] : [items[index]];
        if (tuple.length !== f.inputs.length) throw new TypeError(`item ${index} has ${tuple.length} arguments, the entry takes ${f.inputs.length}`);
        tuple.forEach((value, position) => checkScalar(f.inputs[position], value, `item ${index} argument ${position}`));
        normalized.push(tuple.slice());
      }
    }
    if (kind === 'shared-map') {
      const Column = columnConstructor(outputType);
      if (results !== undefined && (!(results instanceof Column) || typeof SharedArrayBuffer === 'undefined' || !(results.buffer instanceof SharedArrayBuffer) || results.length < count)) {
        throw new TypeError(`shared-map needs a ${Column.name} on a SharedArrayBuffer holding at least ${count} results`);
      }
      if (progress !== undefined && (!(progress instanceof Int32Array) || typeof SharedArrayBuffer === 'undefined' || !(progress.buffer instanceof SharedArrayBuffer) || progress.length < chunks)) throw new TypeError(`progress must be an Int32Array on a SharedArrayBuffer of at least ${chunks} cells`);
    } else if (results !== undefined || progress !== undefined) throw new TypeError('results and progress belong to shared-map');
    return {kind, entry, f, reduce, outputType, count, grain, chunks, items: normalized, init, results, progress};
  }

  function finish(job, outcome) {
    if (job.state !== 'running') return false;
    job.state = 'settling'; clearTimeout(job.timer); job.signal?.removeEventListener('abort', job.abort);
    job.stop();
    job.completion = (async () => {
      let terminal = outcome;
      for (const peer of job.peers) {
        try { await peer.worker.terminate(); } catch (error) { terminal = {status: 'failed', error: errorRecord(error, 'W004')}; }
        peer.worker.detach();
      }
      job.peers.length = 0; jobs.delete(job.id); job.state = 'finished';
      // A task stopped from outside says how far it got and which mode it had selected, so a stall is diagnosable.
      const interrupted = ['cancelled', 'timed_out', 'terminated'].includes(terminal.status) && job.phase !== undefined;
      job.resolve(Object.freeze({id: job.id, ...terminal, ...(interrupted ? {phase: job.phase, selection: job.selection} : {})}));
    })();
    return true;
  }
  const gate = (job, promise) => Promise.race([promise, job.stopped]);

  /** A Worker with request/reply calls; messages carrying `event` are streamed to `onEvent`, the first without it settles the call. */
  function peerOf(worker) {
    const pending = new Map(); let calls = 1; let dead;
    worker.listen(message => {
      const entry = pending.get(message?.id);
      if (!entry) return;
      if (message.event) { entry.onEvent?.(message); return; }
      pending.delete(message.id); entry.resolve(message);
    }, error => {
      dead = error;
      for (const entry of pending.values()) entry.reject(error);
      pending.clear();
    });
    return {worker, call(message, onEvent) {
      if (dead) return Promise.reject(dead);
      const id = calls++;
      return new Promise((resolve, reject) => {
        pending.set(id, {resolve, reject, onEvent});
        try { worker.post({...message, id}); } catch (error) { pending.delete(id); reject(error); }
      });
    }};
  }

  /** Open one Worker and prove it loads and answers; in shared mode also prove memory really is shared. */
  async function openPeer(job, index, shared) {
    const violations = [];
    const listener = event => violations.push(event.effectiveDirective);
    const watching = !node && typeof document !== 'undefined' && typeof document.addEventListener === 'function';
    if (watching) document.addEventListener('securitypolicyviolation', listener);
    let peer; let timerId;
    const fail = async (error, reason) => {
      try { await peer?.worker.terminate(); } catch { /* the Worker is already gone */ }
      peer?.worker.detach();
      if (!node) await delay(25); // securitypolicyviolation events are queued tasks that trail the failure itself
      const policy = violations.some(directive => WORKER_POLICY_DIRECTIVES.has(directive)) || error?.name === 'SecurityError';
      throw Object.assign(new Error(error?.message ?? String(error)), {reason: reason === 'shared-memory-unavailable' ? reason : policy ? 'worker-csp-denied' : 'worker-create-failed'});
    };
    try {
      let worker;
      try {
        worker = await spawnWorker({node, url: workerUrl ?? new URL('./scalar-worker.mjs', import.meta.url), name: `khan-task-${job.id}-${index}`, scriptUrlPolicy, proceed: () => job.state === 'running'});
      } catch (error) { return await fail(error); }
      if (!worker) throw STOP;
      peer = peerOf(worker);
      const cell = shared ? new Int32Array(new SharedArrayBuffer(16)) : undefined;
      const handshake = peer.call({type: 'hello', sab: cell?.buffer});
      const timer = new Promise((_, reject) => { timerId = setTimeout(() => reject(new Error('Worker did not answer its handshake')), handshakeMs); });
      timer.catch(() => {});
      let reply;
      try { reply = await gate(job, Promise.race([handshake, timer])); } catch (error) {
        if (error === STOP) { try { await peer.worker.terminate(); } catch { /* gone */ } peer.worker.detach(); throw error; }
        return await fail(error);
      }
      if (reply?.type !== 'hello' || reply.ok !== true) return await fail(new Error('invalid Worker handshake reply'));
      if (shared && (reply.sharedMemory !== true || Atomics.load(cell, 0) !== 0x4b48414e)) return await fail(new Error('the Worker did not observe the shared memory the handshake created'), 'shared-memory-unavailable');
      if (job.state !== 'running') { try { await peer.worker.terminate(); } catch { /* gone */ } peer.worker.detach(); throw STOP; }
      job.peers.push(peer);
      return peer;
    } finally {
      clearTimeout(timerId);
      if (watching) document.removeEventListener('securitypolicyviolation', listener);
    }
  }

  /** Try to start `mode`; the result names the reason it cannot, from the closed vocabulary of the manifest. */
  async function enter(job, mode, task) {
    if (mode === 'main-realm') return {ok: true, peers: []};
    const shared = mode === 'shared-memory-workers';
    if (capabilities.workers === false || (!node && typeof globalThis.Worker !== 'function')) return {ok: false, reason: 'worker-create-failed', detail: 'Worker is unavailable in this realm'};
    if (shared) {
      if (capabilities.isolated === false || (!node && globalThis.crossOriginIsolated !== true)) return {ok: false, reason: 'not-cross-origin-isolated', detail: `crossOriginIsolated is ${node ? 'disabled by capabilities' : String(globalThis.crossOriginIsolated)}`};
      if (capabilities.sharedArrayBuffer === false || typeof SharedArrayBuffer === 'undefined') return {ok: false, reason: 'shared-memory-unavailable', detail: 'SharedArrayBuffer is not constructible'};
    }
    job.phase = `starting-workers (${mode})`;
    const wanted = Math.min(maxWorkers, task.chunks);
    const opened = await Promise.allSettled(Array.from({length: wanted}, (_, index) => openPeer(job, index, shared)));
    if (opened.some(item => item.status === 'rejected' && item.reason === STOP)) throw STOP;
    const peers = opened.filter(item => item.status === 'fulfilled').map(item => item.value);
    if (!peers.length) {
      const first = opened[0].reason;
      return {ok: false, reason: first.reason ?? 'worker-create-failed', detail: String(first.message).slice(0, 300)};
    }
    job.phase = 'loading-module';
    for (const peer of peers) {
      const loaded = await gate(job, peer.call({type: 'load', manifest: abi, bytes: ownedBytes}));
      if (loaded?.ok !== true) throw Object.assign(new Error('Worker could not load the module'), {code: 'W003'});
    }
    return {ok: true, peers};
  }

  const threadRequired = (task, requested, attempts, why) => ({status: 'failed',
    error: Object.freeze({name: 'ThreadRequiredError', code: THREAD_REQUIRED,
      message: `${THREAD_REQUIRED}: ${task.kind} cannot run in ${attempts.length ? attempts.map(item => `${item.mode} (${item.reason ?? item.outcome})`).join(' -> ') : requested}: ${why}`}),
    selection: {requested, attempts, selected: null}});

  /** Walk the declared fallbacks from the start mode; a fallback is taken only when it is declared for this reason AND this kind. */
  async function select(job, task, requestedMode) {
    const equivalent = TASK_KINDS[task.kind].equivalent;
    let mode = requestedMode ?? (equivalent ? scheduler.default : 'shared-memory-workers');
    const requested = mode; const attempts = [];
    if (!declared.has(mode)) return {refused: threadRequired(task, requested, attempts, `the package does not declare ${mode}`)};
    for (;;) {
      const entered = await enter(job, mode, task);
      if (entered.ok) { attempts.push({mode, outcome: 'selected'}); return {mode, peers: entered.peers, selection: {requested, attempts, selected: mode}}; }
      attempts.push({mode, outcome: 'unavailable', reason: entered.reason, detail: entered.detail});
      const fallback = scheduler.fallbacks.find(item => item.from === mode && item.reasons.includes(entered.reason));
      if (!fallback) return {refused: threadRequired(task, requested, attempts, `no scheduler fallback is declared for ${mode} when ${entered.reason}`)};
      if (!fallback.equivalent_for.includes(task.kind)) return {refused: threadRequired(task, requested, attempts, `the declared fallback ${mode} -> ${fallback.to} is not marked equivalent for ${task.kind}`)};
      mode = fallback.to;
    }
  }

  const request = (task, op, items, firstIndex, init, options) => ({type: 'chunk', name: task.entry, op, items, init, firstIndex,
    maxOutputBytes: options.maxOutputBytes, outputEnabled: options.outputEnabled});
  const chunkItems = (task, chunk) => task.items.slice(chunk * task.grain, Math.min(task.count, (chunk + 1) * task.grain));

  async function runSingleThread(job, task, options) {
    const results = [];
    for (let chunk = 0; chunk < task.chunks; chunk++) {
      await gate(job, checkpoint());
      const done = await gate(job, runTaskChunk(abi, ownedBytes, request(task, task.reduce ? 'fold' : 'map', chunkItems(task, chunk), chunk * task.grain, task.init, options)));
      results[chunk] = done;
      if (!done.ok) break;
    }
    return results;
  }
  async function combineSingleThread(job, task, partials, options) {
    await gate(job, checkpoint());
    return gate(job, runTaskChunk(abi, ownedBytes, request(task, 'fold', partials, 0, task.init, options)));
  }

  async function runMessagePassing(job, task, peers, options) {
    const results = new Array(task.chunks); let next = 0; let failedMin = Infinity;
    await gate(job, Promise.all(peers.map(async peer => {
      for (;;) {
        const chunk = next++;
        if (chunk >= task.chunks || chunk > failedMin) return;
        const done = await peer.call(request(task, task.reduce ? 'fold' : 'map', chunkItems(task, chunk), chunk * task.grain, task.init, options));
        results[chunk] = done;
        if (!done.ok) failedMin = Math.min(failedMin, chunk);
      }
    })));
    return results;
  }
  const combineRemote = (job, task, peer, partials, options) => gate(job, peer.call(request(task, 'fold', partials, 0, task.init, options)));

  /** Shared mode: inputs and outputs are shared columns; Workers claim chunks with an atomic counter (work stealing). */
  async function runShared(job, task, peers, options) {
    const inputTypes = task.reduce ? [task.outputType] : task.f.inputs;
    const inputs = inputTypes.map((type, position) => {
      const Column = columnConstructor(type);
      const column = new Column(new SharedArrayBuffer(Math.max(8, task.count * Column.BYTES_PER_ELEMENT)));
      for (let index = 0; index < task.count; index++) column[index] = toColumn(type, task.reduce ? task.items[index] : task.items[index][position]);
      return {type, buffer: column.buffer};
    });
    const Output = columnConstructor(task.outputType);
    // shared-map hands the caller shared memory: its own array if given, else one allocated here (only reachable in shared mode).
    const external = task.results ?? (task.kind === 'shared-map' ? (task.results = new Output(new SharedArrayBuffer(Math.max(8, task.count * Output.BYTES_PER_ELEMENT)), 0, task.count)) : undefined);
    const slots = task.reduce ? task.chunks : task.count;
    const output = external ? {type: task.outputType, buffer: external.buffer, byteOffset: external.byteOffset, length: external.length}
      : {type: task.outputType, buffer: new SharedArrayBuffer(Math.max(8, slots * Output.BYTES_PER_ELEMENT)), byteOffset: 0, length: slots};
    const control = new Int32Array(new SharedArrayBuffer(16)); control[1] = 0x7fffffff;
    const status = task.progress ?? new Int32Array(new SharedArrayBuffer(Math.max(8, task.chunks * 4)));
    const failures = new Map(); const texts = new Map();
    const onEvent = message => {
      if (message.kind === 'chunk-failed') failures.set(message.chunk, message);
      else if (message.kind === 'chunk-output') texts.set(message.chunk, message.text);
    };
    const replies = await gate(job, Promise.all(peers.map(peer => peer.call({type: 'shared-run', name: task.entry, op: task.reduce ? 'fold' : 'map', init: task.init, grain: task.grain,
      count: task.count, chunks: task.chunks, control: control.buffer, status: status.buffer, statusOffset: status.byteOffset, inputs, output,
      maxOutputBytes: options.maxOutputBytes, outputEnabled: options.outputEnabled}, onEvent))));
    const broken = replies.find(reply => reply?.ok !== true);
    if (broken) throw Object.assign(new Error(`shared Worker run failed: ${broken.error?.message ?? 'invalid reply'}`), {code: 'W003'});
    const column = new Output(output.buffer, output.byteOffset, output.length);
    const results = [];
    const lowest = failures.size ? Math.min(...failures.keys()) : Infinity;
    for (let chunk = 0; chunk < task.chunks && chunk <= lowest; chunk++) {
      if (failures.has(chunk)) { const failure = failures.get(chunk); results[chunk] = {ok: false, failedAt: failure.failedAt, error: failure.error, output: texts.get(chunk) ?? ''}; break; }
      if (Atomics.load(status, chunk) !== 1) throw Object.assign(new Error(`shared chunk ${chunk} was never completed`), {code: 'W003'});
      const first = chunk * task.grain; const last = Math.min(task.count, first + task.grain);
      const text = texts.get(chunk) ?? '';
      results[chunk] = external ? {ok: true, output: text} : task.reduce ? {ok: true, value: fromColumn(task.outputType, column[chunk]), output: text}
        : {ok: true, values: Array.from({length: last - first}, (_, offset) => fromColumn(task.outputType, column[first + offset])), output: text};
    }
    return results;
  }

  function deliver(job, options, texts) {
    let bytes = 0;
    for (const text of texts) {
      if (!text) continue;
      bytes += new TextEncoder().encode(text).length;
      if (!options.output) continue;
      const returned = options.output(text, Object.freeze({id: job.id, type: 'output'}));
      if (returned && typeof returned.then === 'function') { void Promise.resolve(returned).catch(() => {}); throw new Error('output callback must be synchronous'); }
    }
    return bytes;
  }

  async function execute(job, task, options) {
    try {
      const picked = await select(job, task, options.mode);
      if (picked.refused) { finish(job, picked.refused); return; }
      const {mode, peers, selection} = picked;
      job.phase = 'running'; job.selection = selection;
      const results = mode === 'main-realm' ? await runSingleThread(job, task, options)
        : mode === 'dedicated-worker' ? await runMessagePassing(job, task, peers, options) : await runShared(job, task, peers, options);
      const failedChunk = results.findIndex(item => item && !item.ok);
      const used = failedChunk === -1 ? results : results.slice(0, failedChunk + 1);
      const texts = used.map(item => item.output);
      let outcome;
      if (failedChunk !== -1) {
        const failed = results[failedChunk];
        outcome = {status: 'failed', error: Object.freeze({...failed.error}), failedIndex: failed.failedAt, stage: 'chunk'};
      } else if (task.reduce) {
        const partials = results.map(item => item.value);
        const final = mode === 'main-realm' ? await combineSingleThread(job, task, partials, options) : await combineRemote(job, task, peers[0], partials, options);
        texts.push(final.output);
        outcome = final.ok ? {status: 'success', value: final.value} : {status: 'failed', error: Object.freeze({...final.error}), failedIndex: null, stage: 'combine'};
      } else {
        outcome = {status: 'success', value: task.kind === 'shared-map' ? task.results : results.flatMap(item => item.values)};
      }
      try { outcome.outputBytes = deliver(job, options, texts); } catch (error) {
        outcome = {status: 'failed', error: errorRecord(new Error('R104: output callback failed', {cause: error}), 'R104')};
      }
      finish(job, {...outcome, mode: MODE_NAMES[mode], declared_mode: mode, selection});
    } catch (error) {
      if (error === STOP) return;
      finish(job, {status: 'failed', error: error instanceof Error ? errorRecord(error, typeof error.code === 'string' ? error.code : 'W002') : error});
    }
  }

  return Object.freeze({
    /** Submit a structured task; configuration errors throw synchronously, accepted tasks always resolve `result` once. */
    submit(options = {}) {
      if (state !== 'ready') throw new Error(`Task scheduler is ${state}`);
      if (jobs.size >= maxTasks) throw new Error('Task queue is full');
      const {mode, output, signal, timeoutMs: deadline = timeoutMs, maxOutputBytes = 1048576} = options;
      boundedInteger(deadline, 1, 2147483647, 'timeoutMs'); boundedInteger(maxOutputBytes, 0, 1048576, 'maxOutputBytes');
      if (mode !== undefined && !Object.hasOwn(MODE_NAMES, mode)) throw new TypeError(`unknown scheduler mode ${JSON.stringify(mode)}`);
      if (output !== undefined && typeof output !== 'function') throw new Error('output must be a synchronous callback');
      if (signal !== undefined && !(signal instanceof AbortSignal)) throw new Error('signal must be an AbortSignal');
      const task = plan(options);
      if (!TASK_KINDS[task.kind].equivalent && mode !== undefined && mode !== 'shared-memory-workers') throw new TypeError(`${task.kind} is only defined in shared-memory-workers mode`);
      let resolve; const result = new Promise(done => { resolve = done; });
      let stop; const stopped = new Promise((_, reject) => { stop = () => reject(STOP); }); stopped.catch(() => {});
      const job = {id: nextId++, state: 'running', phase: 'selecting', selection: undefined, peers: [], resolve, stop, stopped, signal};
      job.abort = () => finish(job, {status: 'cancelled'});
      jobs.set(job.id, job);
      const handle = Object.freeze({id: job.id, result, cancel: () => finish(job, {status: 'cancelled'}), terminate: () => finish(job, {status: 'terminated'})});
      if (signal?.aborted) { finish(job, {status: 'cancelled'}); return handle; }
      signal?.addEventListener('abort', job.abort, {once: true});
      job.timer = setTimeout(() => finish(job, {status: 'timed_out'}), deadline);
      void execute(job, task, {mode, output, maxOutputBytes, outputEnabled: !!output});
      return handle;
    },
    snapshot() { return Object.freeze({state, active: jobs.size, maxWorkers, maxTasks}); },
    dispose() {
      if (disposal) return disposal;
      state = 'disposing';
      const pending = [...jobs.values()];
      for (const job of pending) finish(job, {status: 'terminated'});
      disposal = Promise.all(pending.map(job => job.completion)).then(() => { state = 'disposed'; });
      return disposal;
    },
  });
}
