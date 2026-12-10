// In-page half of the lifecycle qualification (P011-T06): window.__life is driven by run-lifecycle.mjs through the engine's debugger
// protocol. It uses the real production web-dists (a: scalar add, spin: CPU-bound) through their own loader and Worker scheduler;
// no timing or count is estimated, every figure is read in this document.
const params = new URLSearchParams(location.search);
const SPIN_BASE = new URL('/dist/spin/', location.href);
const ADD_BASE = new URL('/dist/a/', location.href);
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const now = () => performance.now();
const ping = name => fetch(`/life-ping?${new URLSearchParams(name)}`, {keepalive: false}).catch(() => {});

// Worker accounting: created, live, and every termination.
const workers = {created: 0, live: 0, max_live: 0};
if (typeof globalThis.Worker === 'function') {
  const NativeWorker = globalThis.Worker;
  globalThis.Worker = class extends NativeWorker {
    constructor(url, options) {
      super(url, options);
      workers.created++; workers.live++; workers.max_live = Math.max(workers.max_live, workers.live);
      let ended = false;
      const end = () => { if (!ended) { ended = true; workers.live--; } };
      this.addEventListener('error', end, {once: true});
      const terminate = this.terminate.bind(this);
      this.terminate = () => { end(); return terminate(); };
    }
  };
}

let spin; let add; let abi; let bytes; let workerUrl; let createWorkerScheduler;
const settlements = [];
const heap = () => performance.memory ? {used: performance.memory.usedJSHeapSize, total: performance.memory.totalJSHeapSize} : null;
const spinArgs = n => [BigInt(n)];
const tally = values => values.reduce((out, value) => { out[value] = (out[value] ?? 0) + 1; return out; }, {});

async function prepare() {
  const addManifest = await (await fetch(new URL('khan.web.json', ADD_BASE))).json();
  const spinManifest = await (await fetch(new URL('khan.web.json', SPIN_BASE))).json();
  add = await import(new URL(addManifest.package.loader, ADD_BASE).href);
  const runtimeFile = spinManifest.files.find(file => /^js\/worker-runtime\.[a-f0-9]{12}\.mjs$/.test(file.path)).path;
  ({createWorkerScheduler} = await import(new URL(runtimeFile, SPIN_BASE).href));
  const module = spinManifest.package.modules[0];
  abi = module.abi;
  bytes = new Uint8Array(await (await fetch(new URL(module.file, SPIN_BASE))).arrayBuffer());
  workerUrl = new URL(spinManifest.package.workers[0].file, SPIN_BASE);
  return {add_loader: addManifest.package.loader, spin_module: module.file, spin_module_bytes: bytes.length, worker: spinManifest.package.workers[0].file};
}
const scheduler = options => createWorkerScheduler({platform: 'browser', workerUrl, ...options});
const submit = (s, n, extra = {}) => s.submit({manifest: abi, bytes, name: 'spin', args: spinArgs(n), output: () => {}, ...extra});

const api = {
  prepare,
  state: () => ({visibility: document.visibilityState, hidden: document.hidden}),
  counts: () => ({workers: {...workers}, heap: heap(), scheduler_pending_settlements: settlements.length}),
  events: () => events,
  /** Cost of one job, to size the others. */
  async calibrate(n) { const s = scheduler({timeoutMs: 120000}); const started = now(); const result = await submit(s, n).result; await s.dispose(); return {ms: now() - started, status: result.status, value: String(result.value), error: result.error?.message}; },
  /** Sustained queue: `jobs` submissions against maxWorkers/maxQueue. Rejections are admission refusals, never lost jobs. */
  async queue({maxWorkers, maxQueue, jobs, n, timeoutMs}) {
    const s = scheduler({maxWorkers, maxQueue, timeoutMs});
    const tasks = []; const rejected = [];
    for (let i = 0; i < jobs; i++) { try { tasks.push(submit(s, n)); } catch (error) { rejected.push(String(error.message)); } }
    const snapshotFull = s.snapshot();
    const results = await Promise.all(tasks.map(task => task.result));
    const after = s.snapshot();
    await s.dispose();
    return {accepted: tasks.length, rejected: rejected.length, rejection_messages: [...new Set(rejected)], snapshot_when_full: snapshotFull, statuses: tally(results.map(r => r.status)), values: tally(results.map(r => String(r.value))), snapshot_after: after, snapshot_disposed: s.snapshot(), workers: {...workers}};
  },
  /** Start jobs that outlive the call; their settlements are logged with the time they were observed. */
  startLong({count, n, timeoutMs, maxWorkers = count, label}) {
    const s = scheduler({maxWorkers, maxQueue: 16, timeoutMs});
    const started = now();
    for (let i = 0; i < count; i++) {
      const task = submit(s, n);
      task.result.then(result => settlements.push({label, id: task.id, status: result.status, value: result.status === 'success' ? String(result.value) : undefined, at_ms: Math.round(now() - started), visibility: document.visibilityState}));
    }
    (window.__longs ??= new Map()).set(label, s);
    return {started_at: Math.round(started), snapshot: s.snapshot()};
  },
  settlements: () => settlements.slice(),
  longSnapshot: label => window.__longs?.get(label)?.snapshot(),
  async disposeLong(label) { const s = window.__longs?.get(label); const before = s?.snapshot(); await s?.dispose(); return {before, after: s?.snapshot()}; },
  /** Long session: repeated scheduler lifecycles and package loads; counts and heap at sample points. */
  async cycles({total, sampleEvery, n}) {
    const samples = [];
    const sample = cycle => samples.push({cycle, workers: {...workers}, heap: heap(), dom_nodes: document.getElementsByTagName('*').length});
    sample(0);
    for (let cycle = 1; cycle <= total; cycle++) {
      const s = scheduler({maxWorkers: 2, maxQueue: 4, timeoutMs: 60000});
      const tasks = [0, 1, 2].map(() => submit(s, n));
      const results = await Promise.all(tasks.map(task => task.result));
      if (!results.every(result => result.status === 'success')) throw new Error(`cycle ${cycle}: ${results.map(r => r.status)}`);
      await s.dispose();
      const loaded = await add.loadWebPackage({baseUrl: ADD_BASE.href, fetch: (url, init) => fetch(url, init), output: () => {}});
      if (String(loaded.instance.call('add', [40n, 2n])) !== '42') throw new Error('wrong sum in cycle ' + cycle);
      if (cycle % sampleEvery === 0) { await sleep(50); sample(cycle); }
    }
    return {samples, final: {workers: {...workers}, heap: heap()}};
  },
  /** Teardown: dispose with running and queued jobs; nothing may settle as success afterwards and the scheduler refuses new work. */
  async teardown({n}) {
    const s = scheduler({maxWorkers: 1, maxQueue: 8, timeoutMs: 120000});
    const log = []; const tasks = [];
    for (let i = 0; i < 4; i++) { const task = submit(s, n); tasks.push(task); task.result.then(result => log.push({id: task.id, status: result.status, phase: disposed ? 'after-dispose' : 'before-dispose'})); }
    let disposed = false;
    await sleep(200);
    const before = s.snapshot();
    const disposal = s.dispose(); disposed = true;
    await disposal;
    await sleep(1500);
    let afterSubmit = 'accepted';
    try { submit(s, 1); } catch (error) { afterSubmit = String(error.message); }
    return {before, after: s.snapshot(), settlements: log, statuses: tally(log.map(entry => entry.status)), submit_after_dispose: afterSubmit, workers: {...workers}};
  },
};
api.childOpen = ({n}) => new Promise(resolve => {
  const frame = document.createElement('iframe');
  frame.id = 'child';
  frame.addEventListener('load', () => resolve({loaded: true}), {once: true});
  frame.src = `/life?child=1&n=${n}`;
  document.body.append(frame);
});
api.childRemove = () => { document.querySelector('#child')?.remove(); return true; };
api.childNavigate = () => new Promise(resolve => { const frame = document.querySelector('#child'); frame.addEventListener('load', () => resolve(true), {once: true}); frame.src = '/blank'; });
const events = [];
for (const name of ['freeze', 'resume']) document.addEventListener(name, () => events.push({event: name, t_ms: Math.round(now()), visibility: document.visibilityState}));
document.addEventListener('visibilitychange', () => events.push({event: 'visibilitychange', t_ms: Math.round(now()), visibility: document.visibilityState}));
addEventListener('pagehide', event => events.push({event: 'pagehide', persisted: event.persisted, t_ms: Math.round(now())}));
addEventListener('pageshow', event => events.push({event: 'pageshow', persisted: event.persisted, t_ms: Math.round(now())}));
window.__life = api;

if (params.get('child') === '1') {
  // Child document of the teardown probe: starts one long job, reports when it starts and, if it ever settles, how.
  await prepare();
  const s = scheduler({timeoutMs: 120000});
  await ping({name: 'child-started'});
  submit(s, Number(params.get('n'))).result.then(result => ping({name: 'child-settled', status: result.status}));
}
