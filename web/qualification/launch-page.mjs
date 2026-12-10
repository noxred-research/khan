// Runs inside a real browser page served by run-launch.mjs, once per deployment variant. It loads the real `tasks` web-dist through its
// own loader and reports what the launch decided, in the vocabulary launch-record.mjs predicts: the loader's feature-set selection with
// its probes, the deployment facts the page can observe about itself, and, for each requested scheduler mode and task kind, the
// attempts the dist's own scheduler made and the mode that ran. Nothing here judges; the runner compares with the prediction.
const cfg = JSON.parse(document.getElementById('variant').textContent);
const PORT = text => String(text ?? '').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT');
const describe = error => ({name: error?.name ?? typeof error, code: typeof error?.code === 'string' ? error.code : undefined, message: PORT(error?.message ?? error).slice(0, 300)});
const post = body => fetch(cfg.report_url, {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

const live = new Set();
const spy = {attempts: 0, created: 0, induced_failures: 0};
const NativeWorker = globalThis.Worker;
if (typeof NativeWorker === 'function') {
  globalThis.Worker = class extends NativeWorker {
    constructor(...args) {
      spy.attempts += 1;
      if (cfg.induce_worker_failure) { spy.induced_failures += 1; throw new DOMException('induced Worker creation failure', 'InvalidStateError'); }
      super(...args);
      spy.created += 1; live.add(this);
    }
    terminate() { live.delete(this); return super.terminate(); }
  };
}
const violations = [];
document.addEventListener('securitypolicyviolation', event => violations.push({effective_directive: event.effectiveDirective, disposition: event.disposition}));

const ints = count => Array.from({length: count}, (_, index) => BigInt(index + 1));
const SQUARES = ints(40).map(x => x * x);
const ADDI = 40n * 41n / 2n;

async function task(tasks, name, options, check) {
  let result;
  try { result = await tasks.submit({timeoutMs: 40000, output: () => {}, ...options}).result; } catch (error) { return {name, requested: options.mode ?? 'default', kind: options.kind, submit_error: describe(error)}; }
  const row = {name, requested: options.mode ?? 'default', kind: options.kind, status: result.status, selected: result.declared_mode ?? null, refusal: result.error?.code === 'W010' ? 'W010' : null,
    attempts: (result.selection?.attempts ?? []).map(attempt => ({mode: attempt.mode, outcome: attempt.outcome, ...(attempt.reason ? {reason: attempt.reason} : {})})),
    error: result.error ? {name: result.error.name, code: result.error.code ?? null} : null};
  if (result.status === 'success') {
    const values = Array.isArray(result.value) ? result.value : ArrayBuffer.isView(result.value) ? Array.from(result.value) : [result.value];
    row.value_ok = check(values);
  }
  return row;
}

async function main() {
  const base = cfg.dist_base;
  const loaderModule = await import(new URL(cfg.paths.loader, base).href);
  const loaded = await loaderModule.loadWebPackage({baseUrl: base, output: () => {}});
  const facts = {workers: typeof NativeWorker === 'function', isolated: globalThis.crossOriginIsolated === true, sharedArrayBuffer: typeof SharedArrayBuffer === 'function', workerConstructorThrows: cfg.induce_worker_failure === true};
  const selection = {feature_set: loaded.selection.feature_set, probes: loaded.selection.probes, rejected: loaded.selection.rejected};
  const tasks = loaded.tasks({platform: 'browser', maxWorkers: 2, handshakeMs: 8000, timeoutMs: 60000});
  const square = values => values.length === 40 && values.every((value, index) => value === SQUARES[index]);
  const rows = [];
  for (const mode of ['shared-memory-workers', 'dedicated-worker', 'main-realm', undefined]) rows.push(await task(tasks, 'map.square', {kind: 'parallel-map', entry: 'square', items: ints(40), grain: 5, ...(mode ? {mode} : {})}, square));
  for (const mode of ['shared-memory-workers', undefined]) rows.push(await task(tasks, 'reduce.addi', {kind: 'ordered-reduce', entry: 'addi', items: ints(40), init: 0n, grain: 5, ...(mode ? {mode} : {})}, values => values.length === 1 && values[0] === ADDI));
  rows.push(await task(tasks, 'shared-map.steps', {kind: 'shared-map', entry: 'steps', items: Array.from({length: 8}, () => 27n), grain: 1}, values => values.length === 8 && values.every(value => value === 111n)));
  await tasks.dispose();
  await new Promise(resolve => setTimeout(resolve, 100));
  return {env: {user_agent: navigator.userAgent, secure_context: isSecureContext}, facts, selection, rows, worker_spy: {...spy, live_after_run: live.size}, violations: violations.slice(0, 16)};
}

const watchdog = setTimeout(() => post({variant: cfg.variant, ok: false, error: 'page watchdog: variant did not finish in 120 s'}), 120000);
try {
  const body = await main();
  clearTimeout(watchdog);
  await post({variant: cfg.variant, ok: true, ...body});
} catch (error) {
  clearTimeout(watchdog);
  await post({variant: cfg.variant, ok: false, error: String(error?.stack ?? error)});
}
