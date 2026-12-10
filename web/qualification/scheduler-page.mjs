// Runs inside a real browser page served by run-scheduler.mjs, once per deployment variant. It loads the real `tasks`
// web-dist through its own loader, asks the dist's structured-task scheduler to run the same tasks in every declared mode
// (shared-memory-workers, dedicated-worker, main-realm) and reports, per request, which mode actually ran, why any mode was
// skipped, and whether the values equal an independent JavaScript reference. K025-AC01/AC02/AC03/AC04 observations only:
// nothing here decides a verdict; the runner compares them with the deployment's expectations.
const cfg = JSON.parse(document.getElementById('variant').textContent);
const PORT = text => String(text ?? '').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT');
const describe = error => ({name: error?.name ?? typeof error, code: typeof error?.code === 'string' ? error.code : undefined, message: PORT(error?.message ?? error).slice(0, 300)});
const settle = ms => new Promise(resolve => setTimeout(resolve, ms));
const post = body => fetch(cfg.report_url, {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

// A spy around the real Worker constructor: it counts constructions and terminations, and can induce a creation failure.
const live = new Set();
const spy = {attempts: 0, created: 0, terminated: 0, induced_failures: 0};
const NativeWorker = globalThis.Worker;
if (typeof NativeWorker === 'function') {
  globalThis.Worker = class extends NativeWorker {
    constructor(...args) {
      spy.attempts += 1;
      if (cfg.induce_worker_failure) { spy.induced_failures += 1; throw new DOMException('induced Worker creation failure', 'InvalidStateError'); }
      super(...args);
      spy.created += 1; live.add(this);
    }
    terminate() { if (live.delete(this)) spy.terminated += 1; return super.terminate(); }
  };
}
const violations = [];
document.addEventListener('securitypolicyviolation', event => violations.push({effective_directive: event.effectiveDirective, disposition: event.disposition}));

const bitView = new DataView(new ArrayBuffer(8));
const canon = value => {
  if (typeof value === 'bigint') return `i${value}`;
  if (typeof value === 'number') { bitView.setFloat64(0, value); return `f${bitView.getBigUint64(0).toString(16)}`; }
  return String(value);
};
const digest = async values => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(values.map(canon).join(',')))), byte => byte.toString(16).padStart(2, '0')).join('');
const ints = count => Array.from({length: count}, (_, index) => BigInt(index + 1));
const chunkedFold = (items, grain, init, f) => {
  const partials = [];
  for (let at = 0; at < items.length; at += grain) partials.push(items.slice(at, at + grain).reduce(f, init));
  return partials.reduce(f, init);
};

const MODES = ['shared-memory-workers', 'dedicated-worker', 'main-realm'];
const SQUARE = ints(250);
const FLOATS = Array.from({length: 300}, (_, index) => index * 0.1 + (index % 7 === 0 ? 1e16 : 0));
const SCALED = Array.from({length: 200}, (_, index) => index * 1.7 - 40);
const GUARDED = ints(120).map(x => x - 1n); GUARDED[90] = 50n; // guard(50) divides by zero; the lowest failing item is 50
const NOISY = [5n, 3n, 9n, 1n, 40n, 7n, 8n, 2n, 11n, 6n];
const NARROW = [-2147483648, -1, 0, 1, 2147483647, 5, 6, 7];
const CASES = [
  {name: 'map.square', options: {kind: 'parallel-map', entry: 'square', items: SQUARE, grain: 7}, reference: SQUARE.map(x => x * x)},
  {name: 'map.scale', options: {kind: 'parallel-map', entry: 'scale', items: SCALED, grain: 16}, reference: SCALED.map(x => x * 0.1)},
  {name: 'map.is_even', options: {kind: 'parallel-map', entry: 'is_even', items: ints(97), grain: 5}, reference: ints(97).map(x => x % 2n === 0n)},
  {name: 'map.ident32', options: {kind: 'parallel-map', entry: 'ident32', items: NARROW, grain: 3}, reference: NARROW},
  {name: 'reduce.addi', options: {kind: 'ordered-reduce', entry: 'addi', items: ints(333), init: 0n, grain: 10}, reference: [333n * 334n / 2n]},
  {name: 'reduce.addf', options: {kind: 'ordered-reduce', entry: 'addf', items: FLOATS, init: 0, grain: 25}, reference: [chunkedFold(FLOATS, 25, 0, (a, b) => a + b)]},
  {name: 'failure.guard', options: {kind: 'parallel-map', entry: 'guard', items: GUARDED, grain: 8}, failure: {failed_index: 50, code: 'R001'}},
  {name: 'print.noisy', options: {kind: 'parallel-map', entry: 'noisy', items: NOISY, grain: 3}, reference: NOISY, output: NOISY.map(x => `${x}\n`).join('')},
];

async function run(tasks, name, options, expectation = {}) {
  let text = '';
  const started = performance.now();
  let result;
  await beacon(`submit ${name} @ ${options.mode ?? 'default'}`);
  try { result = await tasks.submit({timeoutMs: 40000, ...options, output: chunk => { text += chunk; }}).result; } catch (error) { return {name, requested: options.mode ?? 'default', submit_error: describe(error)}; }
  const row = {name, requested: options.mode ?? 'default', status: result.status, declared_mode: result.declared_mode ?? null, runtime_mode: result.mode ?? null,
    attempts: (result.selection?.attempts ?? []).map(attempt => ({mode: attempt.mode, outcome: attempt.outcome, reason: attempt.reason ?? null})),
    ms: Math.round(performance.now() - started)};
  if (result.phase !== undefined) row.phase = result.phase;
  if (result.status === 'timed_out') row.diagnostics = {live_workers: live.size, worker_spy: {...spy}, scheduler: tasks.snapshot(), violations: violations.slice(-4)};
  if (result.error) row.error = {name: result.error.name, code: result.error.code ?? null, message: PORT(result.error.message).slice(0, 240)};
  if (result.failedIndex !== undefined) row.failed_index = result.failedIndex;
  if (result.status === 'success' && expectation.reference) {
    const values = Array.isArray(result.value) ? result.value : ArrayBuffer.isView(result.value) ? Array.from(result.value) : [result.value];
    row.value_digest = await digest(values);
    row.matches_reference = values.length === expectation.reference.length && values.every((value, index) => canon(value) === canon(expectation.reference[index]));
  }
  if (expectation.failure) row.matches_failure = result.status === 'failed' && result.failedIndex === expectation.failure.failed_index && result.error?.code === expectation.failure.code;
  if (expectation.output !== undefined) row.output_equals_reference = result.status === 'success' && text === expectation.output;
  return row;
}

async function monitored(work) {
  let last = performance.now(); let max = 0; let ticks = 0;
  const timer = setInterval(() => { const now = performance.now(); max = Math.max(max, now - last); last = now; ticks += 1; }, 4);
  const value = await work();
  clearInterval(timer);
  return {value, max_gap_ms: Math.round(max), ticks};
}

const beacon = label => post({variant: cfg.variant, progress: label}).catch(() => {});

const heavyItems = count => Array.from({length: count}, () => 837799n);

async function lifecycle(tasks) {
  // The heavy workload of each mode is sized from a measured probe in that mode so a slow engine does not starve the page
  // watchdog and a fast one still runs long enough to cancel: about 400 ms, between 24 and 3000 items.
  const rows = {};
  for (const mode of MODES) {
    const row = {};
    await beacon(`lifecycle ${mode}`);
    const probe = await run(tasks, `calibration.${mode}`, {kind: 'parallel-map', entry: 'steps', items: heavyItems(24), grain: 2, mode});
    const count = Math.max(24, Math.min(3000, Math.round(24 * 400 / Math.max(1, probe.ms))));
    const heavy = {kind: 'parallel-map', entry: 'steps', items: heavyItems(count), grain: 2};
    row.calibration = {probe_ms: probe.ms, heavy_items: count};
    const sampled = await monitored(() => run(tasks, `heavy.${mode}`, {...heavy, mode}, {reference: Array.from({length: count}, () => 524n)}));
    row.full_run = {status: sampled.value.status, declared_mode: sampled.value.declared_mode, matches_reference: sampled.value.matches_reference ?? null, ms: sampled.value.ms, max_event_loop_gap_ms: sampled.max_gap_ms, ticks: sampled.ticks, attempts: sampled.value.attempts};
    const cancelled = await monitored(async () => {
      const task = tasks.submit({...heavy, mode, output: () => {}});
      await settle(60);
      const won = task.cancel();
      const result = await task.result;
      return {cancel_won: won, status: result.status};
    });
    row.cancel = {...cancelled.value, max_event_loop_gap_ms: cancelled.max_gap_ms};
    const timed = await tasks.submit({...heavy, mode, timeoutMs: 100, output: () => {}}).result;
    row.deadline = {status: timed.status};
    rows[mode] = row;
  }
  const heavy = {kind: 'parallel-map', entry: 'steps', items: Array.from({length: 600}, () => 837799n), grain: 2};
  const pending = tasks.submit({...heavy, mode: 'dedicated-worker', output: () => {}});
  await settle(30);
  await tasks.dispose();
  const afterDispose = await pending.result;
  rows.dispose = {status: afterDispose.status, scheduler_state: tasks.snapshot().state, live_workers_after_dispose: live.size};
  return rows;
}

async function main() {
  const base = cfg.dist_base;
  const env = {user_agent: navigator.userAgent, cross_origin_isolated: String(globalThis.crossOriginIsolated), shared_array_buffer: typeof SharedArrayBuffer, worker: typeof NativeWorker, secure_context: String(isSecureContext)};
  const loaderModule = await import(new URL(cfg.paths.loader, base).href);
  const loaded = await loaderModule.loadWebPackage({baseUrl: base, output: () => {}});
  env.feature_set = loaded.selection.feature_set;
  const declared = {default: loaded.scheduler.default, modes: loaded.scheduler.modes.map(mode => mode.name), fallbacks: loaded.scheduler.fallbacks.map(item => `${item.from}->${item.to}:${item.reasons.join('|')}:${item.equivalent_for.join('|')}`), isolation: loaded.scheduler.isolation, shared_memory_scheduler: loaded.scheduler.shared_memory_scheduler};
  const tasks = loaded.tasks({platform: 'browser', maxWorkers: 3, handshakeMs: 8000, timeoutMs: 120000});
  const matrix = [];
  for (const item of CASES) { for (const mode of MODES) matrix.push(await run(tasks, item.name, {...item.options, mode}, item)); await beacon(`matrix ${item.name}`); }
  const defaults = [];
  for (const item of CASES.filter(candidate => ['map.square', 'reduce.addi'].includes(candidate.name))) defaults.push(await run(tasks, item.name, item.options, item));
  const constructionsBefore = spy.attempts;
  const shared = await run(tasks, 'shared-map.steps', {kind: 'shared-map', entry: 'steps', items: Array.from({length: 20}, () => 837799n), grain: 1}, {reference: Array.from({length: 20}, () => 524n)});
  shared.worker_constructions = spy.attempts - constructionsBefore;
  const lifecycleRows = await lifecycle(tasks);
  await settle(100);
  return {env, declared, matrix, defaults, shared_map: shared, lifecycle: lifecycleRows, worker_spy: {...spy, live_after_run: live.size}, violations: violations.slice(0, 24)};
}

const watchdog = setTimeout(() => post({variant: cfg.variant, ok: false, error: 'page watchdog: variant did not finish in 200 s'}), 200000);
try {
  const body = await main();
  clearTimeout(watchdog);
  await post({variant: cfg.variant, ok: true, ...body});
} catch (error) {
  clearTimeout(watchdog);
  await post({variant: cfg.variant, ok: false, error: String(error?.stack ?? error)});
}
