import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {createWorkerScheduler} from '../worker-runtime.mjs';
import {wasmFixtures} from './support.mjs';

const root = new URL('../../target/wasm-tests/', import.meta.url);
async function inputs() {
  wasmFixtures();
  return {manifest: JSON.parse(await readFile(new URL('scalar.web.json', root), 'utf8')),
    bytes: new Uint8Array(await readFile(new URL('scalar.wasm', root)))};
}
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const section = (id, payload) => [id, payload.length, ...payload];
const stringBytes = text => {const b = [...new TextEncoder().encode(text)]; return [b.length, ...b];};
function spinningInput() {
  // A real module emits one message and then loops forever inside Wasm.
  const body = [0, 0x41, 1, 0x41, 1, 0x10, 0, 0x03, 0x40, 0x0c, 0, 0x0b, 0x0b];
  const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0,
    ...section(1, [2, 0x60, 2, 0x7f, 0x7f, 0, 0x60, 0, 0]),
    ...section(2, [1, ...stringBytes('env'), ...stringBytes('khan_print_i32'), 0, 0]),
    ...section(3, [1, 1]),
    ...section(7, [1, ...stringBytes('khan_7370696e'), 0, 1]),
    ...section(10, [1, body.length, ...body])]);
  return {manifest: {schema_version: 1, kind: 'khan-web-package', abi_version: 'scalar-wasm-0', experimental: true,
    module: {path: 'spin.wasm', sha256: createHash('sha256').update(bytes).digest('hex')},
    feature_set: 'mvp', max_memory_bytes: 16777216,
    functions: {spin: {export: 'khan_7370696e', inputs: [], outputs: [], callable: true}}}, bytes, name: 'spin'};
}

test('real workers execute compiled scalar ABI and explicit output messages', async t => {
  const scheduler = createWorkerScheduler({maxWorkers: 2}); t.after(() => scheduler.dispose());
  const data = await inputs(); let output = ''; const messages = [];
  const square = scheduler.submit({...data, name: 'square', args: [7n], output() {}});
  const main = scheduler.submit({...data, name: 'main', output(text, message) {output += text; messages.push(message);}});
  assert.equal((await square.result).value, 49n);
  assert.deepEqual(await main.result, {id: main.id, status: 'success', value: undefined, outputBytes: 4});
  assert.equal(output, '144\n'); assert.deepEqual(messages, [{id: main.id, type: 'output'}]);
  assert.equal(scheduler.snapshot().active, 0);
});

test('submitted bytes, metadata, and BigInt arguments are copied before scheduling', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); const args = [9n];
  const task = scheduler.submit({...data, name: 'square', args, output() {}});
  data.bytes.fill(0); data.manifest.functions.square.export = 'invalid'; args[0] = 100n;
  assert.equal((await task.result).value, 81n);
});

test('defined failures retain earlier output and do not poison later isolated jobs', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); let output = '';
  const failed = await scheduler.submit({...data, name: 'fail', output: text => output += text}).result;
  assert.equal(failed.status, 'failed'); assert.equal(failed.error.code, 'R001'); assert.equal(output, '7\n');
  assert.equal((await scheduler.submit({...data, name: 'square', args: [3n], output() {}}).result).value, 9n);
});

test('worker preserves validation, explicit output authority, and output limits', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs();
  const missing = await scheduler.submit({...data, name: 'main'}).result;
  assert.equal(missing.status, 'failed'); assert.match(missing.error.message, /output authority/);
  const invalid = await scheduler.submit({...data, name: 'square', args: [7], output() {}}).result;
  assert.equal(invalid.status, 'failed'); assert.match(invalid.error.message, /BigInt/);
  const corrupt = new Uint8Array(data.bytes); corrupt[0] ^= 1;
  assert.match((await scheduler.submit({...data, bytes: corrupt, name: 'main', output() {}}).result).error.message, /digest/);
  const limited = await scheduler.submit({...data, name: 'main', maxOutputBytes: 3, output() {}}).result;
  assert.equal(limited.error.code, 'R102');
});

test('parent output callback failure settles once and stops a running worker', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  let messages = 0;
  const task = scheduler.submit({...spinningInput(), output() {messages++; throw new Error('consumer failed');}});
  const outcome = await task.result;
  assert.equal(outcome.status, 'failed'); assert.equal(outcome.error.code, 'R104'); assert.equal(messages, 1);
  assert.equal(task.cancel(), false); assert.equal(scheduler.snapshot().active, 0);
  const asynchronous = scheduler.submit({...spinningInput(), output: async () => {throw new Error('async failure');}});
  assert.equal((await asynchronous.result).error.code, 'R104');
});

test('bounded queue permits queued cancellation without spawning it', async t => {
  const scheduler = createWorkerScheduler({maxWorkers: 1, maxQueue: 1}); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const running = scheduler.submit({...spinningInput(), output: started}); await start;
  const data = await inputs();
  const queued = scheduler.submit({...data, name: 'square', args: [2n], output() {}});
  assert.deepEqual(scheduler.snapshot(), {state: 'ready', active: 1, queued: 1, maxWorkers: 1, maxQueue: 1});
  assert.throws(() => scheduler.submit({...data, name: 'main', output() {}}), /queue is full/);
  assert.equal(queued.cancel(), true); assert.equal((await queued.result).status, 'cancelled');
  assert.equal(running.cancel(), true); assert.equal((await running.result).status, 'cancelled');
});

test('parent event loop stays responsive while real Wasm spins and timeout terminates it', async t => {
  const scheduler = createWorkerScheduler({timeoutMs: 600}); t.after(() => scheduler.dispose());
  // A loaded host can expire the spinner before its Worker prints; only a started spinner tests a responsive parent.
  let spinning;
  for (let attempt = 1; ; attempt++) {
    let started; const start = new Promise(resolve => {started = resolve;});
    spinning = scheduler.submit({...spinningInput(), output: () => started(true)});
    if (await Promise.race([start, spinning.result.then(() => false)])) break;
    assert.ok(attempt < 20, 'no spinner started before its 600 ms deadline in 20 attempts');
  }
  let ticks = 0; const timer = setInterval(() => ticks++, 10); t.after(() => clearInterval(timer));
  const outcome = await spinning.result;
  assert.equal(outcome.status, 'timed_out'); assert.ok(ticks >= 2);
  assert.equal(scheduler.snapshot().active, 0);
});

test('AbortSignal cancellation and explicit termination stop actual running workers', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const controller = new AbortController(); let started;
  const start = new Promise(resolve => {started = resolve;});
  const task = scheduler.submit({...spinningInput(), signal: controller.signal, output: started});
  await start; controller.abort(); assert.equal((await task.result).status, 'cancelled');
  const terminated = scheduler.submit({...spinningInput(), output() {}});
  await delay(20); assert.equal(terminated.terminate(), true);
  assert.equal((await terminated.result).status, 'terminated');
  const aborted = scheduler.submit({...await inputs(), name: 'main', signal: controller.signal, output() {}});
  assert.equal((await aborted.result).status, 'cancelled');
});

test('disposal terminates active jobs, clears queued jobs, and prevents later submissions', async () => {
  const scheduler = createWorkerScheduler({maxQueue: 2}); let started;
  const start = new Promise(resolve => {started = resolve;});
  const first = scheduler.submit({...spinningInput(), output: started}); await start;
  const queued = scheduler.submit({...await inputs(), name: 'main', output() {}});
  await scheduler.dispose();
  assert.equal((await first.result).status, 'terminated'); assert.equal((await queued.result).status, 'terminated');
  assert.deepEqual(scheduler.snapshot(), {state: 'disposed', active: 0, queued: 0, maxWorkers: 1, maxQueue: 2});
  assert.throws(() => scheduler.submit({}), /disposed/); await scheduler.dispose();
});

test('queued deadline expires without waiting for an occupied worker', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const first = scheduler.submit({...spinningInput(), output() {}});
  const queued = scheduler.submit({...await inputs(), name: 'main', output() {}, timeoutMs: 20});
  assert.equal((await queued.result).status, 'timed_out'); assert.equal(first.cancel(), true); await first.result;
});

test('configuration and absent browser workers fail explicitly without scalar fallback', async t => {
  assert.throws(() => createWorkerScheduler({maxWorkers: 0}), /maxWorkers/);
  assert.throws(() => createWorkerScheduler({maxQueue: -1}), /maxQueue/);
  assert.throws(() => createWorkerScheduler({timeoutMs: 0}), /timeoutMs/);
  const scheduler = createWorkerScheduler({platform: 'browser'}); t.after(() => scheduler.dispose());
  const task = scheduler.submit({...await inputs(), name: 'main', output() {}});
  const outcome = await task.result;
  assert.equal(outcome.status, 'failed'); assert.equal(outcome.error.code, 'W001');
});

test('caller data cannot smuggle shared memory or custom iteration into scalar arguments', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs();
  assert.throws(() => scheduler.submit({...data, name: 'square', args: [new SharedArrayBuffer(8)], output() {}}), /scalar Worker argument/);
  assert.throws(() => scheduler.submit({...data, name: 'square', args: new Array(1), output() {}}), /dense/);
  const args = [4n]; args[Symbol.iterator] = function*() {yield 99n;};
  assert.equal((await scheduler.submit({...data, name: 'square', args, output() {}}).result).value, 16n);
});

test('a Wasm network import is rejected inside a real worker', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const body = [0, 0x10, 0, 0x0b];
  const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0,
    ...section(1, [1, 0x60, 0, 0]),
    ...section(2, [1, ...stringBytes('env'), ...stringBytes('fetch'), 0, 0]),
    ...section(3, [1, 0]), ...section(7, [1, ...stringBytes('khan_6d61696e'), 0, 1]),
    ...section(10, [1, body.length, ...body])]);
  const {manifest} = await inputs(); manifest.functions = {main: {export: 'khan_6d61696e', inputs: [], outputs: [], callable: true}};
  manifest.module.sha256 = createHash('sha256').update(bytes).digest('hex');
  const outcome = await scheduler.submit({manifest, bytes, name: 'main'}).result;
  assert.equal(outcome.status, 'failed'); assert.match(outcome.error.message, /import/);
});

test('reentrant argument copying cannot bypass the bounded queue', async t => {
  const scheduler = createWorkerScheduler({maxQueue: 1}); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const spinning = scheduler.submit({...spinningInput(), output: started}); await start;
  const data = await inputs(); let nested;
  const args = [2n];
  Object.defineProperty(args, 0, {get() {
    nested = scheduler.submit({...data, name: 'square', args: [3n], output() {}});
    return 2n;
  }});
  assert.throws(() => scheduler.submit({...data, name: 'square', args, output() {}}), /queue is full/);
  assert.equal(scheduler.snapshot().queued, 1);
  spinning.cancel(); await spinning.result;
  assert.equal((await nested.result).value, 9n);
});

test('reentrant manifest serialization cannot admit a job after disposal', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const spinning = scheduler.submit({...spinningInput(), output: started}); await start;
  const data = await inputs(); let disposal;
  const manifest = {...data.manifest, toJSON() {disposal = scheduler.dispose(); return data.manifest;}};
  assert.throws(() => scheduler.submit({...data, manifest, name: 'main', output() {}}), /disposing|disposed/);
  await disposal;
  assert.equal((await spinning.result).status, 'terminated');
  assert.deepEqual(scheduler.snapshot(), {state: 'disposed', active: 0, queued: 0, maxWorkers: 1, maxQueue: 16});
});

test('argument getters cannot extend the captured argument count or rewrite copied bytes', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); const args = [2n];
  Object.defineProperty(args, 0, {get() {args.push(99n); data.bytes.fill(0); return 2n;}});
  const task = scheduler.submit({...data, name: 'square', args, output() {}});
  assert.equal((await task.result).value, 4n);
});

test('immediate cancel and dispose during asynchronous worker startup do not revive jobs', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); let output = '';
  const cancelled = [];
  for (let index = 0; index < 16; index++) {
    const task = scheduler.submit({...data, name: 'main', output: text => output += text});
    assert.equal(task.cancel(), true); assert.equal(task.terminate(), false); cancelled.push(task.result);
  }
  assert.ok((await Promise.all(cancelled)).every(result => result.status === 'cancelled'));
  assert.equal((await scheduler.submit({...data, name: 'square', args: [6n], output() {}}).result).value, 36n);
  assert.equal(output, '');
  const pending = scheduler.submit({...data, name: 'main', output: text => output += text});
  const disposal = scheduler.dispose(); assert.equal(disposal, scheduler.dispose());
  await disposal; assert.equal((await pending.result).status, 'terminated');
  await delay(20); assert.equal(output, ''); assert.equal(scheduler.snapshot().active, 0);
});

test('queued aborts and deadlines stay terminal after an occupied slot is released', async t => {
  const scheduler = createWorkerScheduler({maxQueue: 3}); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const running = scheduler.submit({...spinningInput(), output: started}); await start;
  const data = await inputs(); const controller = new AbortController(); let output = '';
  const aborted = scheduler.submit({...data, name: 'main', signal: controller.signal, output: text => output += text});
  const expired = scheduler.submit({...data, name: 'main', timeoutMs: 20, output: text => output += text});
  controller.abort(); assert.equal((await aborted.result).status, 'cancelled');
  assert.equal((await expired.result).status, 'timed_out');
  assert.equal(aborted.cancel(), false); assert.equal(expired.terminate(), false);
  const survivor = scheduler.submit({...data, name: 'square', args: [8n], output: text => output += text});
  running.cancel(); await running.result;
  assert.equal((await survivor.result).value, 64n); assert.equal(output, '');
  assert.equal(scheduler.snapshot().queued, 0); assert.equal(scheduler.snapshot().active, 0);
});

test('callback cancellation wins over buffered success and a subsequent callback exception', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); let output = ''; let task;
  task = scheduler.submit({...data, name: 'main', output(text) {
    output += text; assert.equal(task.cancel(), true);
    assert.equal(task.terminate(), false); throw new Error('after cancellation');
  }});
  assert.equal((await task.result).status, 'cancelled'); assert.equal(output, '144\n');
  assert.equal((await scheduler.submit({...data, name: 'square', args: [5n], output() {}}).result).value, 25n);
});

test('callback disposal terminates every real active worker and awaits cleanup once', async t => {
  const scheduler = createWorkerScheduler({maxWorkers: 2}); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const spinning = scheduler.submit({...spinningInput(), output: started}); await start;
  let disposal; let output = '';
  const main = scheduler.submit({...await inputs(), name: 'main', output(text) {
    output += text; disposal = scheduler.dispose(); assert.equal(disposal, scheduler.dispose());
    assert.throws(() => scheduler.submit({}), /disposing/);
  }});
  assert.equal((await main.result).status, 'terminated');
  assert.equal((await spinning.result).status, 'terminated'); await disposal;
  assert.equal(output, '144\n'); assert.equal(scheduler.snapshot().state, 'disposed');
  assert.equal(scheduler.snapshot().active, 0); assert.equal(scheduler.snapshot().queued, 0);
});

test('discarding a public handle retains its real worker until deadline cleanup', async t => {
  const scheduler = createWorkerScheduler({timeoutMs: 150, maxQueue: 1}); t.after(() => scheduler.dispose());
  // The 150 ms deadline counts from submission, so on a loaded host a spinner can expire before its Worker prints.
  // Only a spinner that started before its deadline exercises the discarded-handle path; an expired one is resubmitted.
  let output = '';
  for (let attempt = 1; ; attempt++) {
    let started; const start = new Promise(resolve => {started = resolve;});
    scheduler.submit({...spinningInput(), output(text) {output += text; started(true);}});
    const expired = (async () => {while (scheduler.snapshot().active) await delay(5); return false;})();
    if (await Promise.race([start, expired])) break;
    assert.equal(output, '');
    assert.ok(attempt < 20, 'no spinner started before its 150 ms deadline in 20 attempts');
  }
  assert.equal(scheduler.snapshot().active, 1);
  const successor = scheduler.submit({...await inputs(), name: 'square', args: [11n], timeoutMs: 2000, output() {}});
  assert.equal((await successor.result).value, 121n); assert.equal(output, '1\n');
  assert.equal(scheduler.snapshot().active, 0); assert.equal(scheduler.snapshot().queued, 0);
});

test('a cancelled worker still occupies capacity until real termination is confirmed', async t => {
  const scheduler = createWorkerScheduler({maxQueue: 0}); t.after(() => scheduler.dispose());
  let started; const start = new Promise(resolve => {started = resolve;});
  const running = scheduler.submit({...spinningInput(), output: started}); await start;
  const data = await inputs();
  assert.equal(running.cancel(), true); assert.equal(scheduler.snapshot().active, 1);
  assert.throws(() => scheduler.submit({...data, name: 'main', output() {}}), /queue is full/);
  await running.result;
  assert.equal((await scheduler.submit({...data, name: 'square', args: [12n], output() {}}).result).value, 144n);
});

test('AbortSignal triggered while copying inputs cancels before worker admission', async t => {
  const scheduler = createWorkerScheduler(); t.after(() => scheduler.dispose());
  const data = await inputs(); const controller = new AbortController(); const args = [4n];
  Object.defineProperty(args, 0, {get() {controller.abort(); return 4n;}});
  const task = scheduler.submit({...data, name: 'square', args, signal: controller.signal, output() {assert.fail('cancelled job output');}});
  assert.equal((await task.result).status, 'cancelled'); assert.equal(scheduler.snapshot().active, 0);
  assert.equal((await scheduler.submit({...data, name: 'square', args: [4n], output() {}}).result).value, 16n);
});
