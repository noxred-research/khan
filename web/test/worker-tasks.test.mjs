import {test} from 'node:test';
import assert from 'node:assert/strict';
import {MODE_NAMES, TASK_KINDS as RUNTIME_KINDS, THREAD_REQUIRED, createTaskScheduler} from '../worker-runtime.mjs';
import {FALLBACK_REASONS, SCHEDULER_MODES, TASK_KINDS, validateScheduler} from '../web-manifest.mjs';
import {tasksDist} from './scheduler-fixture.mjs';

/**
 * K025-AC02/AC03 on real Node Workers and real Wasm from `khan build --wasm-feature-sets` (tasks.kh): structured tasks
 * agree across the shared-memory, message-passing and single-thread modes against an independent JavaScript reference;
 * a mode that cannot start falls back only along declared, equivalent fallbacks, otherwise W010; nothing downgrades silently.
 */
const dist = tasksDist();
const MODES = ['shared-memory-workers', 'dedicated-worker', 'main-realm'];
const declaration = () => structuredClone(dist.manifest.scheduler);
const make = (options = {}) => createTaskScheduler({scheduler: declaration(), manifest: dist.abi, bytes: dist.bytes, platform: 'node', maxWorkers: 3, ...options});
const silent = () => {};
const ints = count => Array.from({length: count}, (_, index) => BigInt(index + 1));
const same = (a, b, message) => {
  assert.equal(a.length, b.length, message);
  a.forEach((value, index) => assert.ok(Object.is(value, b[index]), `${message}: item ${index} ${String(value)} vs ${String(b[index])}`));
};
/** Left fold of every fixed chunk, then of the chunk partials: the reference semantics of ordered-reduce. */
const chunkedFold = (items, grain, init, f) => {
  const partials = [];
  for (let at = 0; at < items.length; at += grain) partials.push(items.slice(at, at + grain).reduce(f, init));
  return partials.reduce(f, init);
};

async function inEveryMode(t, options, check) {
  const scheduler = make();
  t.after(() => scheduler.dispose());
  const results = {};
  for (const mode of MODES) {
    const result = await scheduler.submit({...options, mode, output: silent}).result;
    assert.equal(result.status, 'success', `${mode}: ${JSON.stringify(result.error)}`);
    assert.equal(result.declared_mode, mode);
    assert.equal(result.mode, MODE_NAMES[mode]);
    assert.deepEqual(result.selection.attempts, [{mode, outcome: 'selected'}]);
    results[mode] = result;
    check?.(result, mode);
  }
  return results;
}

test('the runtime repeats the manifest scheduler tables exactly', () => {
  assert.deepEqual(Object.keys(MODE_NAMES).sort(), Object.keys(SCHEDULER_MODES).sort());
  assert.deepEqual(Object.fromEntries(Object.entries(RUNTIME_KINDS).map(([kind, row]) => [kind, row.equivalent])),
    Object.fromEntries(Object.entries(TASK_KINDS).map(([kind, row]) => [kind, row.equivalent])));
  assert.deepEqual(FALLBACK_REASONS['shared-memory-workers'].includes('not-cross-origin-isolated'), true);
  assert.equal(THREAD_REQUIRED, 'W010');
});

test('the fixture web-dist declares the shared-memory scheduler and equivalent fallbacks', () => {
  const scheduler = dist.manifest.scheduler;
  assert.equal(scheduler.shared_memory_scheduler, true);
  assert.deepEqual(scheduler.modes.map(mode => mode.name), ['main-realm', 'dedicated-worker', 'shared-memory-workers']);
  assert.ok(scheduler.fallbacks.length >= 2);
  for (const fallback of scheduler.fallbacks) assert.deepEqual(fallback.equivalent_for, ['parallel-map', 'ordered-reduce']);
});

test('parallel-map agrees across shared-memory, message-passing and single-thread modes (i64, f64, bool, i32)', {timeout: 120000}, async t => {
  const items = ints(250);
  const squares = await inEveryMode(t, {kind: 'parallel-map', entry: 'square', items, grain: 7}, result => {
    assert.equal(result.value.length, 250);
  });
  for (const mode of MODES) same(squares[mode].value, items.map(x => x * x), `square in ${mode}`);
  const floats = Array.from({length: 200}, (_, index) => index * 1.7 - 40);
  const scaled = await inEveryMode(t, {kind: 'parallel-map', entry: 'scale', items: floats, grain: 16});
  for (const mode of MODES) same(scaled[mode].value, floats.map(x => x * 0.1), `scale in ${mode}`);
  const flags = await inEveryMode(t, {kind: 'parallel-map', entry: 'is_even', items: ints(97), grain: 5});
  for (const mode of MODES) assert.deepEqual(flags[mode].value, ints(97).map(x => x % 2n === 0n), `is_even in ${mode}`);
  const narrow = [-2147483648, -1, 0, 1, 2147483647, 5, 6, 7];
  const kept = await inEveryMode(t, {kind: 'parallel-map', entry: 'ident32', items: narrow, grain: 3});
  for (const mode of MODES) assert.deepEqual(kept[mode].value, narrow, `ident32 in ${mode}`);
});

test('ordered-reduce is identical in every mode and equals the fixed-chunk reference, also for non-associative f64', {timeout: 120000}, async t => {
  const items = ints(333);
  const sums = await inEveryMode(t, {kind: 'ordered-reduce', entry: 'addi', items, init: 0n, grain: 10});
  for (const mode of MODES) assert.equal(sums[mode].value, 333n * 334n / 2n, `addi in ${mode}`);
  const floats = Array.from({length: 300}, (_, index) => index * 0.1 + (index % 7 === 0 ? 1e16 : 0));
  const grain = 25; const f = (a, b) => a + b;
  const sequential = floats.reduce(f, 0);
  const expected = chunkedFold(floats, grain, 0, f);
  assert.notEqual(sequential, expected, 'the chosen data must make chunking observable, or this test proves nothing');
  const results = await inEveryMode(t, {kind: 'ordered-reduce', entry: 'addf', items: floats, init: 0, grain});
  for (const mode of MODES) assert.ok(Object.is(results[mode].value, expected), `addf in ${mode}: ${results[mode].value} vs ${expected}`);
});

test('the failure of the lowest failing item is the outcome in every mode, however many items fail', {timeout: 120000}, async t => {
  const items = ints(120).map(x => x - 1n); // guard(50) divides by zero
  items[90] = 50n;
  const scheduler = make(); t.after(() => scheduler.dispose());
  const failures = {};
  for (const mode of MODES) failures[mode] = await scheduler.submit({kind: 'parallel-map', entry: 'guard', items, grain: 8, mode, output: silent}).result;
  for (const mode of MODES) {
    assert.equal(failures[mode].status, 'failed', mode);
    assert.equal(failures[mode].failedIndex, 50, `${mode} reports the lowest failing item`);
    assert.equal(failures[mode].error.code, 'R001', mode);
    assert.deepEqual({...failures[mode].error}, {...failures[MODES[0]].error}, `${mode} error equals the shared-memory error`);
  }
  for (const mode of MODES) {
    const single = await scheduler.submit({kind: 'parallel-map', entry: 'guard', items: [50n], grain: 1, mode, output: silent}).result;
    assert.equal(single.failedIndex, 0, mode);
  }
});

test('print output is delivered in item order with the same byte count in every mode', {timeout: 120000}, async t => {
  const scheduler = make(); t.after(() => scheduler.dispose());
  const items = [5n, 3n, 9n, 1n, 40n, 7n, 8n, 2n, 11n, 6n];
  const seen = {};
  for (const mode of MODES) {
    let text = '';
    const result = await scheduler.submit({kind: 'parallel-map', entry: 'noisy', items, grain: 3, mode, output: chunk => { text += chunk; }}).result;
    assert.equal(result.status, 'success', mode);
    seen[mode] = {text, bytes: result.outputBytes};
    assert.equal(text, items.map(x => `${x}\n`).join(''), mode);
  }
  assert.deepEqual(seen['dedicated-worker'], seen['main-realm']);
  assert.deepEqual(seen['shared-memory-workers'], seen['main-realm']);
});

test('shared-map writes live into caller shared memory in shared mode and refuses every other route with W010', {timeout: 120000}, async t => {
  const scheduler = make({maxWorkers: 3}); t.after(() => scheduler.dispose());
  const count = 60; const items = Array.from({length: count}, () => 837799n);
  const results = new BigInt64Array(new SharedArrayBuffer(8 * count));
  const progress = new Int32Array(new SharedArrayBuffer(4 * count));
  let partial = false;
  const watch = setInterval(() => {
    let done = 0;
    for (let chunk = 0; chunk < count; chunk++) if (Atomics.load(progress, chunk) === 1) done++;
    if (done > 0 && done < count) partial = true;
  }, 1);
  const outcome = await scheduler.submit({kind: 'shared-map', entry: 'steps', items, grain: 1, results, progress, output: silent}).result;
  clearInterval(watch);
  assert.equal(outcome.status, 'success', JSON.stringify(outcome.error));
  assert.equal(outcome.mode, 'shared-memory');
  assert.equal(outcome.value, results, 'the caller array is the result, not a copy');
  assert.ok(results.every(value => value === 524n), 'steps(837799) is 524');
  assert.ok(progress.every(cell => cell === 1));
  assert.ok(partial, 'the caller observed progress in shared memory while the task was still running');

  // Message passing cannot provide live shared results: refused before any work, never downgraded.
  const copy = new BigInt64Array(new SharedArrayBuffer(8 * count));
  assert.throws(() => scheduler.submit({kind: 'shared-map', entry: 'steps', items, results: copy, mode: 'dedicated-worker'}), /only defined in shared-memory-workers/);
  for (const [capabilities, reason] of [[{isolated: false}, 'not-cross-origin-isolated'], [{sharedArrayBuffer: false}, 'shared-memory-unavailable'], [{workers: false}, 'worker-create-failed']]) {
    const denied = make({capabilities}); t.after(() => denied.dispose());
    const untouched = new BigInt64Array(new SharedArrayBuffer(8 * count));
    const refused = await denied.submit({kind: 'shared-map', entry: 'steps', items, grain: 1, results: untouched, output: silent}).result;
    assert.equal(refused.status, 'failed', reason);
    assert.equal(refused.error.name, 'ThreadRequiredError');
    assert.equal(refused.error.code, THREAD_REQUIRED);
    assert.match(refused.error.message, new RegExp(reason));
    assert.deepEqual(refused.selection.attempts.map(attempt => [attempt.mode, attempt.outcome, attempt.reason]), [['shared-memory-workers', 'unavailable', reason]]);
    assert.equal(refused.selection.selected, null);
    assert.ok(untouched.every(value => value === 0n), 'no work ran');
  }
  // A package that does not declare shared memory at all.
  const modest = declaration();
  modest.modes = modest.modes.filter(mode => mode.name !== 'shared-memory-workers'); modest.fallbacks = [modest.fallbacks.at(-1)];
  const undeclared = createTaskScheduler({scheduler: modest, manifest: dist.abi, bytes: dist.bytes, platform: 'node'}); t.after(() => undeclared.dispose());
  const none = await undeclared.submit({kind: 'shared-map', entry: 'steps', items, grain: 1, results: copy, output: silent}).result;
  assert.equal(none.error.code, THREAD_REQUIRED);
  assert.match(none.error.message, /does not declare shared-memory-workers/);
});

test('a mode that cannot start falls back along the declared equivalent entries and reports why', {timeout: 120000}, async t => {
  const items = ints(80); const expected = items.map(x => x * x);
  for (const [capabilities, reason, landed] of [[{isolated: false}, 'not-cross-origin-isolated', 'dedicated-worker'], [{sharedArrayBuffer: false}, 'shared-memory-unavailable', 'dedicated-worker'], [{workers: false}, 'worker-create-failed', 'main-realm']]) {
    const scheduler = make({capabilities}); t.after(() => scheduler.dispose());
    const result = await scheduler.submit({kind: 'parallel-map', entry: 'square', items, grain: 9, mode: 'shared-memory-workers', output: silent}).result;
    assert.equal(result.status, 'success', reason);
    assert.equal(result.declared_mode, landed);
    assert.deepEqual(result.selection.attempts.map(attempt => [attempt.mode, attempt.outcome, attempt.reason]),
      [['shared-memory-workers', 'unavailable', reason], [landed, 'selected', undefined]]);
    same(result.value, expected, `fallback after ${reason}`);
  }
});

test('induced Worker-creation failure selects the declared fallback and yields identical results', {timeout: 120000}, async t => {
  const broken = new URL('file:///nonexistent-khan-worker/scalar-worker.mjs');
  const items = ints(70);
  const reduceItems = ints(70);
  const scheduler = make({workerUrl: broken, handshakeMs: 4000}); t.after(() => scheduler.dispose());
  const viaFallback = await scheduler.submit({kind: 'parallel-map', entry: 'square', items, grain: 6, output: silent}).result;
  assert.equal(viaFallback.status, 'success', JSON.stringify(viaFallback.error));
  assert.deepEqual(viaFallback.selection.attempts.map(attempt => [attempt.mode, attempt.outcome, attempt.reason]), [['dedicated-worker', 'unavailable', 'worker-create-failed'], ['main-realm', 'selected', undefined]]);
  const healthy = make(); t.after(() => healthy.dispose());
  const reference = await healthy.submit({kind: 'parallel-map', entry: 'square', items, grain: 6, output: silent}).result;
  same(viaFallback.value, reference.value, 'fallback result equals the healthy dedicated-worker result');
  const reduced = await scheduler.submit({kind: 'ordered-reduce', entry: 'addi', items: reduceItems, init: 0n, grain: 6, mode: 'shared-memory-workers', output: silent}).result;
  assert.equal(reduced.status, 'success');
  assert.equal(reduced.value, 70n * 71n / 2n);
  assert.deepEqual(reduced.selection.attempts.map(attempt => [attempt.mode, attempt.reason]), [['shared-memory-workers', 'worker-create-failed'], ['main-realm', undefined]]);
  const refused = await scheduler.submit({kind: 'shared-map', entry: 'steps', items: [27n], grain: 1, results: new BigInt64Array(new SharedArrayBuffer(8)), output: silent}).result;
  assert.equal(refused.error.code, THREAD_REQUIRED, 'a non-equivalent kind never falls back, even when Workers are broken');
});

test('a fallback is taken only when the manifest lists the reason and marks the kind equivalent', {timeout: 120000}, async t => {
  const none = declaration(); none.fallbacks = [];
  const bare = createTaskScheduler({scheduler: none, manifest: dist.abi, bytes: dist.bytes, platform: 'node', capabilities: {workers: false}}); t.after(() => bare.dispose());
  const unlisted = await bare.submit({kind: 'parallel-map', entry: 'square', items: [3n], output: silent}).result;
  assert.equal(unlisted.error.code, THREAD_REQUIRED);
  assert.match(unlisted.error.message, /no scheduler fallback is declared for dedicated-worker when worker-create-failed/);

  const narrow = declaration();
  narrow.fallbacks = narrow.fallbacks.map(fallback => (fallback.from === 'dedicated-worker' ? {...fallback, equivalent_for: ['ordered-reduce']} : fallback));
  const partial = createTaskScheduler({scheduler: narrow, manifest: dist.abi, bytes: dist.bytes, platform: 'node', capabilities: {workers: false}}); t.after(() => partial.dispose());
  const map = await partial.submit({kind: 'parallel-map', entry: 'square', items: [3n], output: silent}).result;
  assert.equal(map.error.code, THREAD_REQUIRED);
  assert.match(map.error.message, /not marked equivalent for parallel-map/);
  const reduce = await partial.submit({kind: 'ordered-reduce', entry: 'addi', items: [3n, 4n], init: 0n, output: silent}).result;
  assert.equal(reduce.status, 'success');
  assert.equal(reduce.value, 7n);
  validateScheduler(narrow, {hasWorkers: true, hasThreads: true});
});

test('single-thread mode yields to the event loop at chunk checkpoints and can be cancelled', {timeout: 120000}, async t => {
  const scheduler = make(); t.after(() => scheduler.dispose());
  let ticks = 0; const timer = setInterval(() => { ticks++; }, 1);
  const items = Array.from({length: 20000}, () => 837799n);
  const task = scheduler.submit({kind: 'parallel-map', entry: 'steps', items, grain: 4, mode: 'main-realm', output: silent});
  await new Promise(resolve => setTimeout(resolve, 60));
  const before = ticks;
  assert.equal(task.cancel(), true);
  const outcome = await task.result;
  clearInterval(timer);
  assert.equal(outcome.status, 'cancelled');
  assert.ok(before >= 5, `the event loop kept running while the task computed (${before} timer ticks)`);
  assert.equal(scheduler.snapshot().active, 0);
  const complete = await scheduler.submit({kind: 'parallel-map', entry: 'steps', items: items.slice(0, 40), grain: 4, mode: 'main-realm', output: silent}).result;
  assert.equal(complete.status, 'success');
});

test('worker modes honour cancellation, deadlines and disposal and leave no active task', {timeout: 120000}, async t => {
  const items = Array.from({length: 20000}, () => 837799n);
  for (const mode of ['shared-memory-workers', 'dedicated-worker']) {
    const scheduler = make(); t.after(() => scheduler.dispose());
    const cancelled = scheduler.submit({kind: 'parallel-map', entry: 'steps', items, grain: 2, mode, output: silent});
    await new Promise(resolve => setTimeout(resolve, 80));
    assert.equal(cancelled.cancel(), true, mode);
    assert.equal((await cancelled.result).status, 'cancelled', mode);
    const late = await scheduler.submit({kind: 'parallel-map', entry: 'steps', items, grain: 2, mode, timeoutMs: 120, output: silent}).result;
    assert.equal(late.status, 'timed_out', mode);
    const pending = scheduler.submit({kind: 'parallel-map', entry: 'steps', items, grain: 2, mode, output: silent});
    await new Promise(resolve => setTimeout(resolve, 40));
    await scheduler.dispose();
    assert.equal((await pending.result).status, 'terminated', mode);
    assert.equal(scheduler.snapshot().state, 'disposed');
    assert.throws(() => scheduler.submit({kind: 'parallel-map', entry: 'square', items: [1n]}), /disposed/);
  }
});

test('submissions are validated synchronously and nothing of the caller is shared', {timeout: 120000}, async t => {
  const scheduler = make({maxTasks: 2}); t.after(() => scheduler.dispose());
  const call = options => scheduler.submit({output: silent, ...options});
  assert.throws(() => call({kind: 'nope', entry: 'square', items: [1n]}), /unknown task kind/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'missing', items: [1n]}), /callable scalar entry/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'main', items: [[]]}), /exactly one scalar result/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: []}), /non-empty dense list/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1]}), /does not fit i64/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'ident32', items: [1.5]}), /does not fit i32/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'ident32', items: [2 ** 31]}), /does not fit i32/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1n], init: 0n}), /init belongs/);
  assert.throws(() => call({kind: 'ordered-reduce', entry: 'square', items: [1n], init: 0n}), /\(acc, item\) -> acc/);
  assert.throws(() => call({kind: 'ordered-reduce', entry: 'addi', items: [1n]}), /init does not fit/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1n], grain: 0}), /grain/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1n], mode: 'threads'}), /unknown scheduler mode/);
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1n], results: new BigInt64Array(1)}), /belong to shared-map/);
  assert.throws(() => call({kind: 'shared-map', entry: 'square', items: [1n], results: new BigInt64Array(1)}), /SharedArrayBuffer/);
  const source = [5n, 6n]; const bytes = new Uint8Array(dist.bytes); const abi = structuredClone(dist.abi);
  const isolated = createTaskScheduler({scheduler: declaration(), manifest: abi, bytes, platform: 'node'}); t.after(() => isolated.dispose());
  const task = isolated.submit({kind: 'parallel-map', entry: 'square', items: source, mode: 'main-realm', output: silent});
  source[0] = 100n; bytes.fill(0); abi.functions.square.export = 'khan_00';
  assert.deepEqual((await task.result).value, [25n, 36n]);
  const first = scheduler.submit({kind: 'parallel-map', entry: 'steps', items: Array.from({length: 50}, () => 837799n), grain: 1, mode: 'main-realm', output: silent});
  const second = scheduler.submit({kind: 'parallel-map', entry: 'steps', items: [27n], grain: 1, mode: 'main-realm', output: silent});
  assert.throws(() => call({kind: 'parallel-map', entry: 'square', items: [1n]}), /Task queue is full/);
  first.cancel(); second.cancel();
  await Promise.all([first.result, second.result]);
});

test('shared-map without a caller array allocates shared memory only when the shared mode really runs', {timeout: 120000}, async t => {
  const scheduler = make(); t.after(() => scheduler.dispose());
  const items = Array.from({length: 12}, () => 837799n);
  const outcome = await scheduler.submit({kind: 'shared-map', entry: 'steps', items, grain: 1, output: silent}).result;
  assert.equal(outcome.status, 'success');
  assert.ok(outcome.value instanceof BigInt64Array && outcome.value.buffer instanceof SharedArrayBuffer);
  assert.ok(outcome.value.every(value => value === 524n));
  const closed = make({capabilities: {isolated: false}}); t.after(() => closed.dispose());
  const refused = await closed.submit({kind: 'shared-map', entry: 'steps', items, grain: 1, output: silent}).result;
  assert.equal(refused.error.code, THREAD_REQUIRED);
  assert.equal(refused.value, undefined);
});

test('the Worker is a fixed protocol: it answers only its own request types, holds no DOM/GPU authority and shares no instance between tasks', {timeout: 60000}, async t => {
  const {Worker} = await import('node:worker_threads');
  const worker = new Worker(new URL('../scalar-worker.mjs', import.meta.url), {execArgv: []});
  t.after(() => worker.terminate());
  const replies = [];
  worker.on('message', message => replies.push(message));
  const answered = count => new Promise(resolve => { const timer = setInterval(() => { if (replies.length >= count) { clearInterval(timer); resolve(); } }, 5); });
  for (const [id, request] of [[1, {type: 'eval', code: '1 + 1'}], [2, {type: 'chunk', name: 'square', op: 'map', items: [[1n]], firstIndex: 0}], [3, {type: 'shared-run'}], [4, {}]]) worker.postMessage({id, ...request});
  await answered(4);
  for (const reply of replies) { assert.equal(reply.ok, false, JSON.stringify(reply)); assert.equal(reply.type, 'error'); }
  assert.match(replies[0].error.message, /invalid scalar Worker request/);
  assert.match(replies[1].error.message, /chunk before load/);
  // A trap poisons only the instance of its own chunk: the next task on the same scheduler runs on fresh instances.
  const scheduler = make({maxWorkers: 1}); t.after(() => scheduler.dispose());
  const items = [50n, 51n, 52n]; // guard(50) traps; chunks of one item each
  const outcome = await scheduler.submit({kind: 'parallel-map', entry: 'guard', items, grain: 1, mode: 'dedicated-worker', output: silent}).result;
  assert.equal(outcome.failedIndex, 0);
  const healthy = await scheduler.submit({kind: 'parallel-map', entry: 'guard', items: [51n, 52n, 53n], grain: 1, mode: 'dedicated-worker', output: silent}).result;
  assert.equal(healthy.status, 'success');
  assert.deepEqual(healthy.value, [100n, 50n, 33n]);
});
