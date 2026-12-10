import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { test as nodeTest } from 'node:test';
import { Worker } from 'node:worker_threads';
import { createSession } from './loader.mjs';
import { createWorkerSession } from './worker-host.mjs';
import { ABI, LIMITS, capture } from './contract.mjs';

const root = new URL('../', import.meta.url);
const test = (name, body) => nodeTest(name, { timeout: 60_000 }, body);
const manifest = JSON.parse(await readFile(new URL('target/common32-wasm-v1.json', root)));
const moduleBytes = new Uint8Array(await readFile(new URL(manifest.artifact, root)));
const corpus = JSON.parse(await readFile(new URL('target/wasm-corpus.json', root)));
assert.equal(corpus.abi, ABI);
assert.equal(manifest.source_compiler, false);
assert.ok(corpus.cases.length >= 15, 'nonempty differential corpus required');
const named = name => corpus.cases.find(c => c.name === name);
function options(c = named('add')) {
  const copy = structuredClone(c.options);
  return { moduleBytes: moduleBytes.slice(), moduleSha256: manifest.module_sha256, ...copy, bytecode: Uint8Array.from(copy.bytecode) };
}
function sha(bytes) { return createHash('sha256').update(bytes).digest('hex'); }
function manual(actual, expected) {
  for (const [key, value] of Object.entries(expected)) assert.deepEqual(key === 'faults' ? actual.lanes.map(l => l.fault) : actual[key], value, `manual ${key}`);
}
function changedModule(mutate) {
  const p = options(); p.moduleBytes = mutate(p.moduleBytes); p.moduleSha256 = sha(p.moduleBytes); return p;
}
function sections(raw) {
  let at = 8;
  const leb = () => { let n = 0, shift = 0, b; do { b = raw[at++]; n += (b & 127) * 2 ** shift; shift += 7; } while (b & 128); return n; };
  const result = [];
  while (at < raw.length) { const start = at, id = raw[at++], size = leb(), body = at; at += size; result.push({ start, id, body, end: at }); }
  return result;
}

test('actual Cargo Wasm matches manual oracles and every native CPU checkpoint', async () => {
  assert.equal(sha(moduleBytes), manifest.module_sha256);
  assert.deepEqual(WebAssembly.Module.imports(await WebAssembly.compile(moduleBytes)), []);
  for (const c of corpus.cases) {
    const session = await createSession(options(c));
    let result = session.run();
    assert.deepEqual(result.observation, c.cpu[0], c.name);
    for (const [i, refill] of c.refills.entries()) {
      result = session.resume(result.continuation, refill);
      assert.deepEqual(result.observation, c.cpu[i + 1], `${c.name} checkpoint ${i}`);
    }
    manual(result.observation, c.manual);
    session.dispose();
  }
  // Canary: arithmetic and fault checks must distinguish known wrong outputs.
  const s = await createSession(options()); const actual = s.run().observation;
  assert.throws(() => manual(actual, { outputs: [6] }), assert.AssertionError); s.dispose();
  const f = await createSession(options(named('div_zero')));
  assert.throws(() => manual(f.run().observation, { faults: [0] }), assert.AssertionError); f.dispose();
});

test('independent bytecode trust, canonical verification and typed inputs', async () => {
  const p = options(); p.trustedBytecodeSha256 = '0'.repeat(64);
  await assert.rejects(createSession(p), /digest/);
  const forged = options(); forged.bytecode[128] ^= 1;
  await assert.rejects(createSession(forged), /digest/);
  forged.trustedBytecodeSha256 = sha(forged.bytecode); // host pin alone cannot bypass embedded content verification.
  await assert.rejects(createSession(forged), /content|digest/);
  const bool = options(named('boolean')); bool.initial = [[2, 0, 0]];
  await assert.rejects(createSession(bool), /boolean/);
  const short = options(named('memory_lanes')); short.memory.read_only = [];
  await assert.rejects(createSession(short), /backing/);
  const huge = options(); huge.launch.lanes = 65;
  assert.throws(() => createSession(huge), /bounds/);
  const wrong = options(); wrong.launch.workgroups = [2,1,1];
  await assert.rejects(createSession(wrong), /exact1D/);
});

test('module hash, exports, imports and actual memory maximum are checked', async () => {
  const p = options(); p.moduleBytes[p.moduleBytes.length - 1] ^= 1;
  await assert.rejects(createSession(p), /pin mismatch/);
  const renamed = changedModule(raw => {
    const needle = new TextEncoder().encode('cm_version');
    const at = raw.findIndex((_, i) => needle.every((v, j) => raw[i+j] === v));
    assert.ok(at >= 0); raw[at + needle.length - 1] = 88; return raw;
  });
  await assert.rejects(createSession(renamed), /export/);
  const imported = changedModule(raw => {
    const at = sections(raw).find(s => s.id === 1).end;
    const section = Uint8Array.of(2,7,1,1,120,1,121,0,0);
    const result = new Uint8Array(raw.length + section.length); result.set(raw.subarray(0,at)); result.set(section,at); result.set(raw.subarray(at),at+section.length); return result;
  });
  await assert.rejects(createSession(imported), /imports forbidden/);
  const enlarged = changedModule(raw => {
    const memory = sections(raw).find(s => s.id === 5);
    assert.equal(raw[memory.end - 2], 128); assert.equal(raw[memory.end - 1], 8);
    raw[memory.end - 2] = 129; return raw;
  });
  await assert.rejects(createSession(enlarged), /linear memory ceiling/);
});

test('copies before await, immutable observations, no public memory/handles and getter refusal', async () => {
  const p = options(named('initial')); const pending = createSession(p);
  p.moduleBytes.fill(0); p.bytecode.fill(0); p.initial[0][0] = 999; p.launch.fuel = 0;
  const s = await pending;
  assert.deepEqual(Object.keys(s).sort(), ['dispose','observation','resume','run']);
  assert.equal(s.memory, undefined); assert.equal(s.instance, undefined);
  const result = s.run(); assert.deepEqual(result.observation.outputs, [11,22]);
  assert.ok(Object.isFrozen(s) && Object.isFrozen(result) && Object.isFrozen(result.observation.lanes[0].registers));
  assert.throws(() => { result.observation.outputs[0] = 999; }, TypeError);
  assert.deepEqual(s.observation().outputs, [11,22]);
  let called = false;
  const getters = options(); Object.defineProperty(getters.launch, 'fuel', { enumerable: true, get() { called = true; s.run(); return 8; } });
  assert.throws(() => createSession(getters), /data property/); assert.equal(called, false);
  const species = options();
  Object.defineProperty(species.bytecode, 'constructor', { get() { called = true; s.run(); throw new Error('species reentry'); } });
  const safe = await createSession(species); assert.equal(called, false); assert.deepEqual(safe.run().observation.outputs, [5]); safe.dispose();
  s.dispose(); s.dispose(); assert.throws(() => s.run(), /disposed/); assert.throws(() => s.observation(), /disposed/);
});

test('single-use isolate-owned continuations reject copies, wrong sessions, order and refill overflow', async () => {
  const a = await createSession(options(named('fuel'))), b = await createSession(options(named('fuel')));
  assert.throws(() => a.resume({}, 1), /continuation/);
  const first = a.run(), other = b.run();
  assert.equal(first.observation.status, 'FuelExhausted');
  assert.throws(() => a.run(), /order/);
  assert.throws(() => b.resume(first.continuation, 5), /continuation/);
  assert.throws(() => a.resume(structuredClone(first.continuation), 5), /continuation/);
  const second = a.resume(first.continuation, 5);
  assert.throws(() => a.resume(first.continuation, 0), /continuation/);
  assert.throws(() => a.resume(second.continuation, 0xffff_ffff), /overflow/);
  const third = a.resume(second.continuation, 0);
  assert.equal(third.continuation, null); assert.deepEqual(third.observation.outputs, [5]);
  const value = { valueOf() { a.run(); return 0; } };
  assert.throws(() => b.resume(other.continuation, value), /u32/);
  b.resume(other.continuation, 5); a.dispose(); b.dispose();
});

test('raw internal bridge rejects transfer and revision forgery without exposing authority', async () => {
  const e = (await WebAssembly.instantiate(moduleBytes, {})).instance.exports;
  assert.equal(e.cm_begin(0xffff_ffff), 1);
  const owned = capture(options(named('fuel')));
  assert.equal(e.cm_begin(owned.transfer.length), 0);
  assert.equal(e.cm_write(1, 0), 1); assert.equal(e.cm_write(0, 256), 1);
  for (let i = 0; i < owned.transfer.length; i++) assert.equal(e.cm_write(i, owned.transfer[i]), 0);
  assert.equal(e.cm_commit(), 0); assert.equal(e.cm_commit(), 1);
  assert.equal(e.cm_command(2, 0, 1), 1); assert.equal(e.cm_command(1, 0, 0), 0);
  assert.equal(e.cm_command(2, 2, 5), 1); assert.equal(e.cm_command(2, 1, 5), 0);
  assert.equal(e.cm_command(2, 1, 0), 1); assert.equal(e.cm_command(2, 2, 0), 0);
  assert.equal(e.cm_result_byte(e.cm_result_len()), 256);
  e.cm_dispose(); assert.equal(e.cm_command(3, 0, 0), 1); assert.equal(e.cm_begin(88), 1);
});

test('Node module Worker executes fuel/memory corpus and preserves copied input and ticket privacy', async () => {
  for (const name of ['fuel','memory_lanes','initial','div_zero']) {
    const c = named(name), p = options(c), pending = createWorkerSession(p);
    p.bytecode.fill(0); p.moduleBytes.fill(0); p.memory.read_only.fill(999);
    const s = await pending; let r = await s.run();
    assert.deepEqual(r.observation, c.cpu[0]);
    for (const [i, refill] of c.refills.entries()) {
      const ticket = r.continuation; r = await s.resume(ticket, refill);
      assert.throws(() => s.resume(ticket, 0), /continuation/);
      assert.deepEqual(r.observation, c.cpu[i+1]);
    }
    manual(r.observation, c.manual); s.dispose(); assert.throws(() => s.run(), /disposed/);
  }
});

test('real Worker cancellation keeps parent responsive, bounds queue and closes pending work', async () => {
  const s = await createWorkerSession(options(named('loop')));
  const first = await s.run(); assert.equal(first.observation.executed, 4_194_304);
  const pending = s.resume(first.continuation, 0);
  let ticks = 0;
  const interval = setInterval(() => ticks++, 1);
  const cancelled = new Promise(resolve => setTimeout(() => { s.cancel(); resolve(); }, 5));
  // Attach rejection handler now, before cancellation can reject the request.
  const result = assert.rejects(pending, /cancelled/);
  await cancelled; await result; clearInterval(interval);
  assert.ok(ticks > 0, 'parent event loop runs while Worker dispatches');
  assert.throws(() => s.resume(first.continuation, 0), /cancelled/); s.dispose();
  const q = await createWorkerSession(options(named('loop')));
  const requests = Array.from({length: LIMITS.queue + 1}, () => q.run());
  const settled = Promise.allSettled(requests);
  q.dispose();
  const outcomes = await settled;
  assert.match(outcomes.at(-1).reason.message, /queue ceiling/);
  assert.ok(outcomes.slice(0,-1).every(r => r.status === 'rejected'));
  await assert.rejects(createWorkerSession(options(), 1), /deadline/);
});

test('actual Worker protocol refuses stale generation, replay and out-of-order resume', async () => {
  const worker = new Worker(new URL('./worker.mjs', import.meta.url));
  const replies = new Map(), waiters = new Map();
  worker.on('message', m => { const resolve = waiters.get(m.id); if (resolve) { waiters.delete(m.id); resolve(m); } else replies.set(m.id,m); });
  const get = id => replies.has(id) ? Promise.resolve(replies.get(id)) : new Promise((resolve, reject) => {
    const timer = setTimeout(() => { waiters.delete(id); reject(new Error('Worker protocol reply deadline')); }, 10_000);
    waiters.set(id, message => { clearTimeout(timer); resolve(message); });
  });
  const send = message => worker.postMessage({abi:ABI,...message});
  try {
    send({op:'init', generation:10, id:1, options:options(named('fuel'))});
    assert.equal((await get(1)).observation.status, 'Ready');
    send({op:'run', generation:11, id:2}); assert.match((await get(2)).error, /stale/); replies.delete(2);
    send({op:'resume', generation:10, id:3, refill:5}); assert.match((await get(3)).error, /out-of-order/);
    send({op:'run', generation:10, id:2}); assert.equal((await get(2)).observation.status, 'FuelExhausted'); replies.delete(2);
    send({op:'run', generation:10, id:2}); assert.match((await get(2)).error, /replayed/);
  } finally { await worker.terminate(); }
});

test('shipped Wasm verifier gives the native verdict on the deterministic malformed-image corpus', async () => {
  const malformed = JSON.parse(await readFile(new URL('target/malformed-wasm-corpus.json', root)));
  assert.equal(malformed.abi, ABI);
  assert.ok(malformed.cases.length >= 2000, 'nonempty malformed corpus required');
  const bytesOf = hex => Uint8Array.from(hex.match(/../g) ?? [], v => Number.parseInt(v, 16));
  const tally = {}, mismatches = [];
  for (const c of malformed.cases) {
    const p = options(); p.bytecode = bytesOf(c.image_hex); p.trustedBytecodeSha256 = c.trusted_digest;
    let observed;
    try { (await createSession(p)).dispose(); observed = 'accepted'; }
    catch (error) { observed = /^([a-z_]+): /.exec(error.message)?.[1] ?? error.message; }
    // Native `session:<class>` is a program the verifier accepts but the fixed one-lane launch refuses. Images under the 128-byte
    // header never reach the verifier: the Wasm admission layer refuses them first as `wasm_host` ("image ceiling"), where the
    // native verifier would say `image_length`.
    const short = p.bytecode.length < 128;
    if (short) assert.equal(c.native, 'image_length');
    const expected = short ? 'wasm_host' : c.native.replace(/^session:/, '');
    tally[c.family] = (tally[c.family] ?? 0) + 1;
    if (observed !== expected) mismatches.push({ family: c.family, expected, observed });
  }
  assert.deepEqual(mismatches.slice(0, 5), [], `${mismatches.length} Wasm verdicts differ from the native verifier`);
  assert.ok(malformed.cases.some(c => c.native === 'accepted') && malformed.cases.some(c => c.native !== 'accepted'));
  console.log(`MALFORMED_WASM_RECEIPT ${JSON.stringify({ cases: malformed.cases.length, families: tally, accepted: malformed.cases.filter(c => c.native === 'accepted').length, differing: mismatches.length })}`);
});
