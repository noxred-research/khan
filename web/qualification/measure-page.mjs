import {gapStats, summarize, timerResolution, wasmMemoryLimits} from './measure-lib.mjs';

/**
 * In-page half of the budget/lifecycle measurement (run-measure.mjs serves it; hidden-tab-*.mjs drive `mode=probe`).
 * Modes (query string):
 *   mode=full  : timer resolution, warm/first loads, compile/instantiate, memory, Workers, UI responsiveness.
 *   mode=cold  : one fresh-document load of the `add` dist (+ one Worker job) for cold start and first-view payload.
 *   mode=frame : child document of mode=full: imports the loader graph and loads the package in a fresh realm, tells its parent.
 *   mode=probe : installs window.__khanProbe for the hidden-tab drivers; posts nothing by itself.
 * Every timing is performance.now() inside this document; every memory number names its domain. Nothing is estimated.
 */
const params = new URLSearchParams(location.search);
const mode = params.get('mode') ?? 'full';
const ADD_BASE = new URL('/dist/a/', location.href);
const SPIN_BASE = new URL('/dist/spin/', location.href);
const SPIN_ARGUMENT = 400000000n;
const SAMPLES = 30;
const FORCED_SCALAR = {webAssembly: {validate: () => false, Memory: class { constructor() { throw new TypeError('forced'); } }}, crossOriginIsolated: false};
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const stage = name => fetch(`/stage?name=${encodeURIComponent(name)}`).then(response => response.text());
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const now = () => performance.now();
const wrappedFetch = (url, init) => fetch(url, init);
const jsHeap = () => performance.memory ? {used_bytes: performance.memory.usedJSHeapSize, total_bytes: performance.memory.totalJSHeapSize, limit_bytes: performance.memory.jsHeapSizeLimit} : undefined;

// Worker instrumentation: count, live concurrency and construct -> first message latency.
const workerLog = [];
let liveWorkers = 0; let maxLiveWorkers = 0;
if (typeof globalThis.Worker === 'function') {
  const NativeWorker = globalThis.Worker;
  globalThis.Worker = class extends NativeWorker {
    constructor(url, options) {
      const start = now();
      super(url, options);
      const record = {first_message_ms: null};
      workerLog.push(record);
      liveWorkers++; maxLiveWorkers = Math.max(maxLiveWorkers, liveWorkers);
      this.addEventListener('message', () => { record.first_message_ms ??= now() - start; }, {once: true});
      let ended = false;
      const end = () => { if (!ended) { ended = true; liveWorkers--; } };
      this.addEventListener('error', end, {once: true});
      const terminate = this.terminate.bind(this);
      this.terminate = () => { end(); return terminate(); };
    }
  };
}

async function openDist(base, loaderPath) {
  const loaderUrl = new URL(loaderPath, base).href;
  const started = now();
  const module = await import(loaderUrl);
  return {base, loaderUrl, import_ms: now() - started, load: ({host} = {}) => module.loadWebPackage({baseUrl: base.href, fetch: wrappedFetch, host: host ?? {}, output: () => {}})};
}

async function timed(operation) {
  const started = now();
  const value = await operation();
  return {ms: now() - started, value};
}

function startTicker() {
  const interval = []; const frames = []; let running = true; let frame;
  const timer = setInterval(() => interval.push(now()), 4);
  const loop = () => { if (!running) return; frames.push(now()); frame = requestAnimationFrame(loop); };
  const hasFrames = typeof requestAnimationFrame === 'function';
  if (hasFrames) frame = requestAnimationFrame(loop);
  return {
    // Seed with the current instant: work starts in a macrotask right after the last tick, so the first gap is observable.
    mark() { interval.length = 0; frames.length = 0; interval.push(now()); if (hasFrames) frames.push(now()); },
    stop() { running = false; clearInterval(timer); if (hasFrames) cancelAnimationFrame(frame); return {interval: [...interval], frames: [...frames]}; },
  };
}
async function observeGaps(work) {
  const ticker = startTicker();
  await sleep(250);
  ticker.mark();
  const started = now();
  let outcome;
  try { outcome = await work(); } finally { /* ticker is stopped below even if work throws */ }
  const wall = now() - started;
  await sleep(150);
  const {interval, frames} = ticker.stop();
  return {wall_ms: wall, outcome, interval: gapStats(interval), raf: frames.length >= 2 ? gapStats(frames) : {unmeasured: `requestAnimationFrame produced ${frames.length} frames`}};
}

if (mode === 'probe') {
  // Hidden-tab probe: the driver opens a second tab, activates it, and awaits these functions through the debugger protocol.
  const transitions = [{t_ms: Math.round(now()), state: document.visibilityState}];
  const events = [];
  document.addEventListener('visibilitychange', () => transitions.push({t_ms: Math.round(now()), state: document.visibilityState}));
  for (const name of ['freeze', 'resume']) document.addEventListener(name, () => events.push({t_ms: Math.round(now()), event: name}));
  addEventListener('pagehide', event => events.push({t_ms: Math.round(now()), event: 'pagehide', persisted: event.persisted}));
  const addLoader = params.get('add');
  const spinLoader = params.get('spin');
  let spin; let add;
  window.__khanProbe = {
    state: () => ({visibilityState: document.visibilityState, hidden: document.hidden, hasFocus: document.hasFocus()}),
    transitions: () => transitions,
    events: () => events,
    async prepare() { add = await openDist(ADD_BASE, addLoader); spin = await openDist(SPIN_BASE, spinLoader); return 'ready'; },
    /** Count 100 ms setInterval ticks during `ms`; the state at start and end is recorded because it is what the browser reported. */
    async ticks(ms) {
      const before = document.visibilityState; let count = 0;
      const timer = setInterval(() => count++, 100);
      const started = now();
      await sleep(ms);
      clearInterval(timer);
      return {requested_ms: ms, elapsed_ms: now() - started, ticks: count, state_before: before, state_after: document.visibilityState};
    },
    async workerSpin() {
      const before = document.visibilityState;
      const loaded = await spin.load();
      const started = now();
      const result = await loaded.runInWorker({name: 'spin', args: [SPIN_ARGUMENT], platform: 'browser', timeoutMs: 120000, output: () => {}});
      return {ms: now() - started, status: result.status, value: result.status === 'success' ? String(result.value) : undefined, error: result.error?.message, state_before: before, state_after: document.visibilityState};
    },
    async load() {
      const before = document.visibilityState;
      const started = now();
      const loaded = await add.load();
      return {ms: now() - started, sum: String(loaded.instance.call('add', [40n, 2n])), state_before: before, state_after: document.visibilityState};
    },
  };
} else if (mode === 'frame') {
  try {
    const dist = await openDist(ADD_BASE, params.get('add'));
    const load = await timed(() => dist.load());
    parent.postMessage({source: 'khan-measure-frame', id: params.get('id'), import_ms: dist.import_ms, load_ms: load.ms, sum: String(load.value.instance.call('add', [40n, 2n])), selected: load.value.selection.feature_set}, location.origin);
  } catch (error) { parent.postMessage({source: 'khan-measure-frame', id: params.get('id'), error: String(error?.stack ?? error)}, location.origin); }
} else if (mode === 'cold' || mode === 'full') {
  try { await run(); } catch (error) { await post({ok: false, mode, error: String(error?.stack ?? error)}); }
}

async function run() {
  const page = {userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext, sharedArrayBuffer: typeof SharedArrayBuffer === 'function', hardwareConcurrency: navigator.hardwareConcurrency, deviceMemory_gib: navigator.deviceMemory};
  const addLoader = params.get('add');
  const spinLoader = params.get('spin');
  if (!addLoader) throw new Error('missing add loader query parameter');
  const resolution = timerResolution(now);
  if (mode === 'cold') {
    const host = params.get('force') === 'mvp' ? FORCED_SCALAR : {};
    await stage('load-start');
    const dist = await openDist(ADD_BASE, addLoader);
    const load = await timed(() => dist.load({host}));
    await stage('load-end');
    const sum = String(load.value.instance.call('add', [40n, 2n]));
    const worker = await timed(() => load.value.runInWorker({name: 'add', args: [40n, 2n], platform: 'browser', timeoutMs: 30000, output: () => {}}));
    await stage('worker-end');
    const resources = performance.getEntriesByType('resource').filter(entry => entry.name.includes('/dist/')).map(entry => ({path: new URL(entry.name).pathname.slice('/dist/'.length), transfer_size: entry.transferSize, encoded_body_size: entry.encodedBodySize, decoded_body_size: entry.decodedBodySize, protocol: entry.nextHopProtocol}));
    await post({ok: true, mode, page, timer_resolution: resolution, cold: {
      forced: params.get('force') ?? null, selected: load.value.selection.feature_set, import_loader_graph_ms: dist.import_ms, load_package_ms: load.ms, sum, worker_status: worker.value.status,
      worker_first_message_ms: workerLog[0]?.first_message_ms ?? null, worker_end_to_end_ms: worker.ms, resources}});
    return;
  }
  if (!spinLoader) throw new Error('missing spin loader query parameter');
  const report = {ok: true, mode, page, timer_resolution: resolution, heap: {}};
  await stage('page-ready');
  report.heap.start = jsHeap();
  const add = await openDist(ADD_BASE, addLoader);
  const spin = await openDist(SPIN_BASE, spinLoader);
  report.import_graph_ms = {add: add.import_ms, spin: spin.import_ms};

  // (b) start latency: first load in this document, then N warm loads. The cold launch population comes from mode=cold.
  const first = await timed(() => add.load());
  const warm = [];
  for (let i = 0; i < SAMPLES; i++) warm.push((await timed(() => add.load())).ms);
  const loadedAdd = first.value;
  report.start = {selected: loadedAdd.selection.feature_set, first_load_ms: first.ms, warm_samples_ms: warm, warm: summarize(warm), sum: String(loadedAdd.instance.call('add', [40n, 2n]))};
  report.heap.after_loads = jsHeap();
  await stage('after-load');

  // (b) fresh-document start: each sample is a new same-origin iframe document (own realm, own module map, no-store HTTP),
  // in a browser that is already running; the loader import graph is re-fetched and re-evaluated every time.
  const freshImport = []; const freshLoad = []; const freshTotal = []; const freshParent = [];
  for (let i = 0; i < SAMPLES; i++) {
    const frame = document.createElement('iframe');
    frame.style.cssText = 'width:1px;height:1px;border:0';
    const started = now();
    const message = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('fresh-document frame timed out after 30 s')), 30000);
      const onMessage = event => {
        if (event.origin !== location.origin || event.source !== frame.contentWindow || event.data?.source !== 'khan-measure-frame') return;
        clearTimeout(timer); removeEventListener('message', onMessage); resolve(event.data);
      };
      addEventListener('message', onMessage);
      frame.src = `${location.pathname}?${new URLSearchParams({mode: 'frame', add: addLoader, id: String(i)})}`;
      document.body.append(frame);
    });
    freshParent.push(now() - started);
    frame.remove();
    if (message.error || message.sum !== '42') throw new Error(`fresh-document load failed: ${message.error ?? message.sum}`);
    freshImport.push(message.import_ms); freshLoad.push(message.load_ms); freshTotal.push(message.import_ms + message.load_ms);
  }
  report.fresh_document = {import_samples_ms: freshImport, load_samples_ms: freshLoad, total_samples_ms: freshTotal, total: summarize(freshTotal), parent_observed_samples_ms: freshParent, parent_observed: summarize(freshParent)};

  // (b) compile / instantiate per module, (c) declared vs observed linear memory.
  const manifest = await (await fetch(new URL('khan.web.json', ADD_BASE))).json();
  report.modules = {};
  for (const entry of manifest.package.modules) {
    const bytes = new Uint8Array(await (await fetch(new URL(entry.file, ADD_BASE))).arrayBuffer());
    const limits = wasmMemoryLimits(bytes);
    const row = {file: entry.file, bytes: bytes.length, declared_memory: limits, manifest_max_memory_bytes: entry.abi.max_memory_bytes};
    try {
      const compileSamples = []; const instantiateSamples = [];
      let module;
      for (let i = 0; i <= SAMPLES; i++) { const sample = await timed(() => WebAssembly.compile(bytes)); compileSamples.push(sample.ms); module = sample.value; }
      const imports = () => {
        const env = {};
        for (const item of WebAssembly.Module.imports(module)) {
          if (item.kind === 'function') env[item.name] = () => {};
          else if (item.kind === 'memory') { const limit = limits.imported[0]; env[item.name] = new WebAssembly.Memory({initial: limit.min_pages, maximum: limit.max_pages ?? undefined, shared: limit.shared}); }
        }
        return {env};
      };
      let observedMemory;
      for (let i = 0; i <= SAMPLES; i++) {
        const supplied = imports();
        const sample = await timed(() => WebAssembly.instantiate(module, supplied));
        instantiateSamples.push(sample.ms);
        const memory = sample.value.exports.memory ?? supplied.env.memory;
        observedMemory = memory.buffer.byteLength;
      }
      // Batched mean: the engine's timer resolution can exceed a single compile of an ~1 KiB module.
      const batch = 50; const compileBatchStart = now();
      for (let i = 0; i < batch; i++) await WebAssembly.compile(bytes);
      const compileBatchMean = (now() - compileBatchStart) / batch;
      row.compile = {first_ms: compileSamples[0], warm_samples_ms: compileSamples.slice(1), warm: summarize(compileSamples.slice(1)), batched_mean_ms: compileBatchMean, batch_size: batch, api: 'WebAssembly.compile(bytes)'};
      row.instantiate = {first_ms: instantiateSamples[0], warm_samples_ms: instantiateSamples.slice(1), warm: summarize(instantiateSamples.slice(1)), api: 'WebAssembly.instantiate(module, imports)'};
      row.observed_memory_bytes = observedMemory;
    } catch (error) {
      row.unmeasured = `${error?.name}: ${error?.message}`;
    }
    report.modules[entry.feature_set] = row;
  }

  // (c) Worker start: N one-shot jobs through runInWorker (each owns one dedicated Worker).
  workerLog.length = 0; maxLiveWorkers = Math.max(liveWorkers, 0);
  const endToEnd = []; const firstMessage = [];
  for (let i = 0; i < SAMPLES; i++) {
    const job = await timed(() => loadedAdd.runInWorker({name: 'add', args: [40n, 2n], platform: 'browser', timeoutMs: 30000, output: () => {}}));
    if (job.value.status !== 'success' || job.value.value !== 42n) throw new Error(`worker job failed: ${JSON.stringify(job.value.error)}`);
    endToEnd.push(job.ms);
  }
  for (const record of workerLog) if (record.first_message_ms !== null) firstMessage.push(record.first_message_ms);
  report.workers = {created: workerLog.length, max_live: maxLiveWorkers, first_message_samples_ms: firstMessage, first_message: summarize(firstMessage), end_to_end_samples_ms: endToEnd, end_to_end: summarize(endToEnd)};

  // (d) UI responsiveness. (i) loading, (ii) spin on the main thread (control: must block), (iii) spin through a Worker.
  const loadingPhase = await observeGaps(async () => { for (let i = 0; i < SAMPLES; i++) await add.load(); });
  report.ui = {spin_argument: String(SPIN_ARGUMENT), loading: {wall_ms: loadingPhase.wall_ms, interval: loadingPhase.interval, raf: loadingPhase.raf}, main_spin_runs: [], worker_spin_runs: []};
  const spinLoaded = await spin.load();
  for (let i = 0; i < 3; i++) {
    const phase = await observeGaps(async () => String(spinLoaded.instance.call('spin', [SPIN_ARGUMENT])));
    report.ui.main_spin_runs.push({wall_ms: phase.wall_ms, value: phase.outcome, interval: phase.interval, raf: phase.raf});
  }
  for (let i = 0; i < 3; i++) {
    const phase = await observeGaps(async () => {
      const result = await spinLoaded.runInWorker({name: 'spin', args: [SPIN_ARGUMENT], platform: 'browser', timeoutMs: 120000, output: () => {}});
      if (result.status !== 'success') throw new Error(`worker spin failed: ${JSON.stringify(result.error)}`);
      return String(result.value);
    });
    report.ui.worker_spin_runs.push({wall_ms: phase.wall_ms, value: phase.outcome, interval: phase.interval, raf: phase.raf});
  }
  report.heap.after_work = jsHeap();
  report.workers.created_total = workerLog.length;
  report.workers.max_live_total = maxLiveWorkers;

  // (c) User-agent specific memory (Chromium, cross-origin isolated documents only).
  if (typeof performance.measureUserAgentSpecificMemory !== 'function') report.ua_memory = {unmeasured: 'performance.measureUserAgentSpecificMemory is not implemented by this engine'};
  else if (!globalThis.crossOriginIsolated) report.ua_memory = {unmeasured: 'performance.measureUserAgentSpecificMemory requires a cross-origin isolated document; this pass is not isolated'};
  else {
    try {
      const memory = await Promise.race([performance.measureUserAgentSpecificMemory(), sleep(60000).then(() => { throw new Error('timed out after 60 s'); })]);
      report.ua_memory = {bytes: memory.bytes, breakdown_entries: memory.breakdown.length};
    } catch (error) { report.ua_memory = {unmeasured: `${error?.name}: ${error?.message}`}; }
  }
  await stage('after-work');
  await post(report);
}
