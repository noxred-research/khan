import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { gzipSync, gunzipSync } from 'node:zlib';
import { Worker } from 'node:worker_threads';
import { test } from 'node:test';
import { createSourceCompiler } from './source-loader.mjs';
import { createSourceWorker } from './source-worker-host.mjs';
import { SOURCE_ABI, SOURCE_PROFILE, SOURCE_LIMITS, inspectCompilerModule } from './source-contract.mjs';
import { spawn } from 'node:child_process';
import net from 'node:net';
import { FAULT, ORACLES, expandSource, latencyStats, percentile, runCorpusRound, summarizeRows, validateCorpus } from './source-qualification-lib.mjs';
import { MemorySampler, analyzeMemory, buildPlan, descendants, publicPlan, readProcessMemory, roleOf, scanProcesses, sleep, startOrigin } from './source-qualification-host.mjs';

const compilerRoot = new URL('../../browser-compiler/', import.meta.url), vmRoot = new URL('../', import.meta.url);
const compilerManifest = JSON.parse(await readFile(new URL('target/khan-source-common32-v1.json', compilerRoot)));
const vmManifest = JSON.parse(await readFile(new URL('target/common32-wasm-v1.json', vmRoot)));
const compilerBytes = new Uint8Array(await readFile(new URL(compilerManifest.artifact, compilerRoot)));
const compilerGzip = new Uint8Array(await readFile(new URL(compilerManifest.gzip_artifact, compilerRoot)));
const vmBytes = new Uint8Array(await readFile(new URL(vmManifest.artifact, vmRoot)));
const sha = value => createHash('sha256').update(value).digest('hex');
const options = () => ({ compiler: { moduleBytes: compilerBytes.slice(), moduleSha256: compilerManifest.module_sha256,
  producerSha256: compilerManifest.producer_sha256 }, vm: { moduleBytes: vmBytes.slice(), moduleSha256: vmManifest.module_sha256 } });
const source = text => ({ source: text, entry: 'main', profile: SOURCE_PROFILE });
const run = (arguments_ = [], fuel = 256, quantum = 256) => ({ arguments: arguments_, fuel, quantum });

console.log(JSON.stringify({ evidence: 'actual-artifact-measurement', compilerSha256: sha(compilerBytes),
  compilerRawBytes: compilerBytes.length, compilerGzipBytes: compilerGzip.length,
  vmSha256: sha(vmBytes), vmRawBytes: vmBytes.length, vmGzipBytes: gzipSync(vmBytes, { level: 9 }).length,
  compilerMemoryMaximumBytes: compilerManifest.memory_max_pages * 65_536, qualification: 'pending' }));

test('actual source compiler artifact retains pins, real payload and inspected limits', async () => {
  assert.equal(sha(compilerBytes), compilerManifest.module_sha256);
  assert.equal(compilerBytes.length, compilerManifest.module_bytes);
  assert.equal(compilerGzip.length, compilerManifest.gzip_bytes);
  assert.equal(sha(compilerGzip), compilerManifest.gzip_sha256);
  assert.equal(sha(gunzipSync(compilerGzip)), compilerManifest.module_sha256);
  assert.equal(inspectCompilerModule(compilerBytes).memoryMaxPages, SOURCE_LIMITS.memoryPages);
  assert.deepEqual(WebAssembly.Module.imports(await WebAssembly.compile(compilerBytes)), []);
  assert.equal(compilerManifest.delivery.requires_artifact_worker, Math.max(compilerBytes.length, compilerGzip.length) > 25 * 1024 * 1024);
  const p = options().compiler, pending = createSourceCompiler(p); p.moduleBytes.fill(0);
  const c = await pending;
  assert.deepEqual(Object.keys(c).sort(), ['compile', 'dispose', 'info']);
  assert.equal(c.instance, undefined); assert.equal(c.memory, undefined);
  const result = c.compile(source('fn main(x i32)->i32{x 3i32 * 7i32 +}'));
  assert.equal(result.ok, true); assert.equal(result.imageSha256, sha(result.bytecode));
  assert.equal(result.artifact.moduleSha256, compilerManifest.module_sha256);
  assert.equal(result.sourceSha256, sha(Buffer.from('fn main(x i32)->i32{x 3i32 * 7i32 +}')));
  assert.ok(result.peakLinearMemoryBytes <= 268_435_456);
  result.bytecode.fill(0);
  assert.equal(c.compile(source('fn main()->i32{9i32}')).ok, true);
  c.dispose(); c.dispose(); assert.throws(() => c.compile(source('fn main(){}')), /disposed/);
});

test('compiler loader rejects corrupted pins, foreign producer and changed ABI before source work', async () => {
  const pin = options().compiler; pin.moduleSha256 = '0'.repeat(64);
  await assert.rejects(createSourceCompiler(pin), /pin mismatch/);
  const producer = options().compiler; producer.producerSha256 = '0'.repeat(64);
  await assert.rejects(createSourceCompiler(producer), /producer identity/);
  const altered = options().compiler, needle = new TextEncoder().encode('bc_version');
  const at = altered.moduleBytes.findIndex((_, i) => needle.every((v, j) => altered.moduleBytes[i + j] === v));
  assert.ok(at >= 0); altered.moduleBytes[at + needle.length - 1] = 88;
  altered.moduleSha256 = sha(altered.moduleBytes);
  await assert.rejects(createSourceCompiler(altered), /export/);
  const vm = options(); vm.vm.moduleSha256 = '0'.repeat(64);
  const w = createSourceWorker(vm);
  await assert.rejects(w.ready, /VM module SHA-256 pin mismatch/); w.dispose();
});

test('real bounded compiler diagnostics reject malformed source, unsupported operations and unsafe capture', async () => {
  const c = await createSourceCompiler(options().compiler);
  const bad = c.compile(source('fn main()->i32{true 1i32 +}'));
  assert.equal(bad.ok, false); assert.match(bad.diagnostic.code, /^E/);
  assert.ok(bad.diagnostic.message.length <= 2048);
  const unsupported = c.compile(source('fn main()->f32{2f32}'));
  assert.equal(unsupported.diagnostic.code, 'unsupported_source');
  assert.throws(() => c.compile(source(' '.repeat(SOURCE_LIMITS.sourceBytes + 1))), /bounded|ceiling/);
  assert.throws(() => c.compile(source('\ud800')), /UTF-16/);
  let called = false;
  const p = source('fn main(){}'); Object.defineProperty(p, 'source', { get() { called = true; c.dispose(); return ''; } });
  assert.throws(() => c.compile(p), /data property/); assert.equal(called, false);
  assert.equal(c.compile(source('fn main()->i32{37i32}')).ok, true);
  c.dispose();
});

test('raw transfer rejects oversized, invalid UTF8, duplicate, stale, failed and disposed revisions', async () => {
  const e = (await WebAssembly.instantiate(compilerBytes, {})).instance.exports;
  assert.equal(e.bc_begin(1, SOURCE_LIMITS.transferBytes + 1), 1);
  assert.equal(e.bc_begin(1, 1), 0);
  assert.equal(e.bc_begin(2, 1), 1);
  assert.equal(e.bc_write(1, 0, 255), 0); assert.equal(e.bc_commit(1), 1);
  const length = e.bc_result_len(1); assert.ok(length < SOURCE_LIMITS.outputBytes);
  assert.equal(e.bc_commit(1), 1); assert.equal(e.bc_result_len(1), length);
  assert.equal(e.bc_begin(1, 1), 1);
  assert.equal(e.bc_begin(2, 1), 0); assert.equal(e.bc_write(2, 1, 0), 1);
  assert.equal(e.bc_begin(2, 1), 1); assert.equal(e.bc_commit(2), 1);
  const duplicate = new TextEncoder().encode('{"source":"","source":"","entry":"main","profile":"legacy-common32-source-v1"}');
  assert.equal(e.bc_begin(3, duplicate.length), 0);
  for (let i = 0; i < duplicate.length; i++) assert.equal(e.bc_write(3, i, duplicate[i]), 0);
  assert.equal(e.bc_commit(3), 1);
  const result = new Uint8Array(e.bc_result_len(3));
  for (let i = 0; i < result.length; i++) result[i] = e.bc_result_byte(3, i);
  assert.equal(JSON.parse(new TextDecoder().decode(result)).diagnostic.code, 'BC002');
  assert.equal(e.bc_dispose(), 0); assert.equal(e.bc_begin(4, 1), 1);
  assert.equal(e.bc_result_len(3) >>> 0, 0xffff_ffff); assert.equal(e.bc_result_byte(3, 0), 256);
});

test('Worker locally compiles new source and separate verified CPU VM matches manual outputs', async () => {
  const p = options(), worker = createSourceWorker(p);
  p.compiler.moduleBytes.fill(0); p.vm.moduleBytes.fill(0);
  try {
    const ready = await worker.ready;
    const corpus = [
      ['fn main(x i32)->i32{x 3i32 * 7i32 +}', [10], 37],
      ['fn main()->i32{0i32 while {dup 8i32 <}{1i32 +}}', [], 8],
      ['fn main(flag bool)->i32{flag if {19i32}else {-4i32}}', [0], 0xffff_fffc],
      ['fn main()->i32{-2147483648i32}', [], 0x8000_0000],
    ];
    for (const [text, arguments_, expected] of corpus) {
      const request = source(text), pending = worker.compile(request); request.source = 'fn main(){}';
      const compiled = await pending;
      assert.equal(compiled.ok, true);
      const input = run(arguments_), executing = worker.run(input); input.arguments.fill(99);
      const actual = await executing;
      assert.deepEqual(actual.observation.outputs, [expected]);
      assert.equal(actual.identity.sourceSha256, sha(Buffer.from(text)));
      assert.equal(actual.identity.compilerModuleSha256, compilerManifest.module_sha256);
      assert.equal(actual.identity.vmModuleSha256, vmManifest.module_sha256);
      assert.equal(actual.identity.imageSha256, compiled.imageSha256);
      assert.ok(Object.isFrozen(actual.observation.outputs));
      assert.equal(actual.continuation, null);
      console.log(JSON.stringify({ evidence: 'worker-source-execution', identity: actual.identity,
        compilerPeakLinearMemoryBytes: compiled.peakLinearMemoryBytes, compileMs: compiled.compileMs,
        runMs: actual.runMs, initializationMs: ready.initializationMs, expected }));
    }
    assert.equal((await worker.compile(source('fn main()->f32{2f32}'))).diagnostic.code, 'unsupported_source');
    await assert.rejects(worker.run(run()), /run order/);
  } finally { worker.dispose(); }
});

test('Worker source inputs, boolean bounds, one-shot continuations and reentry have consumer-visible rejection', async () => {
  const w = createSourceWorker(options()); await w.ready;
  try {
    await w.compile(source('fn main(flag bool)->i32{flag if {19i32}else {-4i32}}'));
    await assert.rejects(w.run(run([2])), /boolean/);
    await w.compile(source('fn main()->i32{0i32 while {dup 8i32 <}{1i32 +}}'));
    const pending = w.run(run([], 1, 1));
    assert.throws(() => w.compile(source('fn main(){}')), /reentry/);
    let result = await pending;
    const ticket = result.continuation; assert.ok(ticket);
    assert.throws(() => w.resume(structuredClone(ticket), 1), /continuation/);
    result = await w.resume(ticket, 200);
    const rejectedTicket = result.continuation;
    assert.ok(rejectedTicket);
    await assert.rejects(w.resume(rejectedTicket, 0xffff_ffff), /refill overflow/);
    result = await w.resume(rejectedTicket, 0);
    assert.throws(() => w.resume(ticket, 0), /continuation/);
    while (result.continuation) result = await w.resume(result.continuation, 0);
    assert.deepEqual(result.observation.outputs, [8]);
  } finally { w.dispose(); }
});

// Replace the actual exported commit body with a valid nonterminating Wasm loop.
// This adversarial artifact exercises the production loader and hard Worker termination, not a mocked timer predicate.
function nonterminatingCompiler(raw) {
  const readLeb = (bytes, cursor) => { let n = 0, shift = 0, b; do { b = bytes[cursor.at++]; n += (b & 127) * 2 ** shift; shift += 7; } while (b & 128); return n; };
  const leb = n => { const bytes = []; do { let b = n & 127; n = Math.floor(n / 128); if (n) b |= 128; bytes.push(b); } while (n); return bytes; };
  const concatenate = arrays => { const bytes = new Uint8Array(arrays.reduce((n, a) => n + a.length, 0)); let at = 0; for (const a of arrays) { bytes.set(a, at); at += a.length; } return bytes; };
  const sections = [], cursor = { at: 8 }; let commit = null;
  while (cursor.at < raw.length) {
    const id = raw[cursor.at++], length = readLeb(raw, cursor), body = raw.subarray(cursor.at, cursor.at + length); cursor.at += length;
    if (id === 7) {
      const c = { at: 0 }, count = readLeb(body, c);
      for (let i = 0; i < count; i++) {
        const n = readLeb(body, c), name = new TextDecoder().decode(body.subarray(c.at, c.at + n)); c.at += n;
        const kind = body[c.at++], index = readLeb(body, c);
        if (name === 'bc_commit' && kind === 0) commit = index;
      }
    }
    if (id === 10) {
      assert.notEqual(commit, null);
      const c = { at: 0 }, count = readLeb(body, c), bodies = [];
      for (let i = 0; i < count; i++) {
        const n = readLeb(body, c), original = body.subarray(c.at, c.at + n); c.at += n;
        const code = i === commit ? Uint8Array.of(0, 3, 64, 12, 0, 11, 65, 0, 11) : original;
        bodies.push(Uint8Array.from(leb(code.length)), code);
      }
      const patched = concatenate([Uint8Array.from(leb(count)), ...bodies]);
      sections.push(Uint8Array.of(id), Uint8Array.from(leb(patched.length)), patched);
    } else sections.push(Uint8Array.of(id), Uint8Array.from(leb(body.length)), body);
  }
  return concatenate([raw.subarray(0, 8), ...sections]);
}
test('real nonterminating Wasm compile times out; cancellation and disposal terminate outstanding jobs', async () => {
  const p = options(); p.compiler.moduleBytes = nonterminatingCompiler(p.compiler.moduleBytes);
  p.compiler.moduleSha256 = sha(p.compiler.moduleBytes);
  for (const mode of ['timeout', 'cancel', 'dispose']) {
    const w = createSourceWorker(p, mode === 'timeout' ? 2000 : 10_000);
    await w.ready;
    const pending = w.compile(source('fn main()->i32{7i32}'));
    const rejected = assert.rejects(pending, mode === 'timeout' ? /deadline/ : new RegExp(mode === 'cancel' ? 'cancelled' : 'disposed'));
    if (mode !== 'timeout') setTimeout(() => w[mode](), 25);
    await rejected;
    assert.throws(() => w.compile(source('fn main(){}')), /disposed\/cancelled/);
    w.dispose();
  }
  const startup = createSourceWorker(options(), 1);
  await assert.rejects(startup.ready, /deadline/); startup.dispose();
});

test('raw Worker refuses replay and rejects competing requests while instantiating separate VM', async () => {
  const w = new Worker(new URL('./source-worker.mjs', import.meta.url));
  const replies = new Map(), waiters = new Map();
  w.on('message', m => { if (waiters.has(m.id)) { waiters.get(m.id)(m); waiters.delete(m.id); } else replies.set(m.id, m); });
  const next = id => replies.has(id) ? Promise.resolve(replies.get(id)) : new Promise(resolve => waiters.set(id, resolve));
  const send = (id, op, fields = {}) => w.postMessage({ abi: SOURCE_ABI, generation: 11, id, op, ...fields });
  try {
    send(1, 'init', { options: options() }); await next(1);
    send(2, 'compile', { input: source('fn main()->i32{37i32}') }); assert.equal((await next(2)).value.ok, true);
    send(3, 'run', { input: run() }); send(4, 'compile', { input: source('fn main(){}') });
    assert.match((await next(4)).error, /reentry/); assert.deepEqual((await next(3)).value.observation.outputs, [37]);
    replies.delete(2); send(2, 'compile', { input: source('fn main(){}') }); assert.match((await next(2)).error, /stale\/replayed/);
  } finally { await w.terminate(); }
});

// ---- P012-T03 offline matrix: corpus, oracles, network witness and process-memory observation (real Node engine; browsers run via source-qualification-run.mjs) ----
const corpus = JSON.parse(await readFile(new URL('./source-qualification-corpus.json', import.meta.url)));
test('independent oracles encode the common32 contract and the comparison fails on a wrong oracle', async () => {
  assert.deepEqual(ORACLES.divide([-17, 5]), { outputs: [0xffff_fffd] });
  assert.deepEqual(ORACLES.remainder([-17, 5]), { outputs: [0xffff_fffe] });
  assert.deepEqual(ORACLES.divide([7, 0]), { fault: FAULT.divideByZero });
  assert.deepEqual(ORACLES.remainder([-2147483648, -1]), { fault: FAULT.divideOverflow });
  assert.deepEqual(ORACLES.shiftLeft([1, 32]), { fault: FAULT.shiftCount });
  assert.deepEqual(ORACLES.shiftLeft([1, -1]), { fault: FAULT.shiftCount });
  assert.deepEqual(ORACLES.shiftRight([-48, 2]), { outputs: [0xffff_fff4] });
  assert.deepEqual(ORACLES.affine([2147483647]), { outputs: [(Math.imul(2147483647, 3) + 7) >>> 0] });
  assert.deepEqual(ORACLES.less([-1, 1]), { outputs: [1] });
  const shape = validateCorpus(corpus);
  assert.deepEqual(shape, { runs: 35, cases: 144, rejections: 23 });
  // Negative control: swap one program's oracle for a wrong one; the real compiler/VM result must then be reported as failed.
  const wrong = structuredClone(corpus);
  wrong.runs = wrong.runs.filter(r => r.id === 'affine'); wrong.rejections = [];
  wrong.runs[0].oracle = 'subtract';
  const w = createSourceWorker(options()); await w.ready;
  try {
    const summary = summarizeRows(await runCorpusRound(w, wrong));
    assert.equal(summary.runPassed, 0); assert.equal(summary.failed.length, wrong.runs[0].cases.length);
  } finally { w.dispose(); }
});

test('qualification corpus compiles and runs through the real Node Worker and rejects every out-of-subset program', async () => {
  const w = createSourceWorker(options()); await w.ready;
  try {
    const rows = await runCorpusRound(w, corpus), summary = summarizeRows(rows);
    assert.deepEqual(summary.failed, []);
    assert.equal(summary.runPassed, 144); assert.equal(summary.rejectionsPassed, 23);
    const byId = id => rows.find(r => r.id === id);
    assert.ok(byId('loop-100000-resume#0').resumes >= 8);
    assert.equal(byId('source-65536-bytes#0').sourceBytes, 65_536);
    // Rejection kinds are exercised, not just counted: one diagnostic from each compiler stage and one host-side refusal.
    for (const [id, code] of [['unknown-word', 'E0203'], ['float-result', 'unsupported_source'], ['register-bound-32-adds', 'declaration_limits'], ['token-limit-5000-adds', 'E0003']]) {
      assert.equal(byId(id).actual.diagnostic, code); assert.equal(byId(id).staleRun, 'refused');
    }
    assert.match(byId('source-65537-bytes').actual.refused, /bounded string/); assert.equal(byId('source-65537-bytes').staleRun, 'prior-image-retained');
  } finally { w.dispose(); }
  assert.equal(expandSource({ build: { kind: 'chain-add', n: 2 } }), 'fn main()->i32{1i32 1i32 + 1i32 +}');
  assert.equal(expandSource({ build: { kind: 'pad-to', base: 'ab', bytes: 5 } }).length, 5);
  assert.throws(() => expandSource({ build: { kind: 'nope' } }), /unknown build/);
});

test('latency statistics use nearest rank and refuse to invent values for empty samples', () => {
  assert.equal(percentile([], 0.5), null);
  assert.deepEqual(latencyStats([4, 1, 3, 2, NaN]), { n: 4, min: 1, p50: 2, p95: 4, max: 4 });
});

test('network witness: pre-seal origin serves, post-seal refuses and records every attempt except controls and the final report', async () => {
  const plan = buildPlan({ rounds: 1 });
  let readyBody = null;
  const origin = await startOrigin(plan, { isolated: true, onReady: body => { readyBody = body; } });
  try {
    const base = `http://127.0.0.1:${origin.port}`;
    assert.equal((await fetch(`${base}/__plan.json`)).status, 200);
    assert.deepEqual(Object.keys(publicPlan(plan)).includes('files'), false);
    const page = await fetch(origin.url); assert.equal(page.status, 200);
    assert.equal(page.headers.get('cross-origin-opener-policy'), 'same-origin');
    const wasm = await fetch(`${base}${plan.compiler.url}`); assert.equal(createHash('sha256').update(new Uint8Array(await wasm.arrayBuffer())).digest('hex'), plan.compiler.sha256);
    assert.equal((await fetch(`${base}/etc/passwd`)).status, 404);
    assert.equal((await fetch(`${base}/vm/web/..%2f..%2fCargo.toml`)).status, 404);
    assert.equal((await fetch(`${base}/__ready`, { method: 'POST', body: JSON.stringify({ nonce: plan.nonce }) })).status, 204);
    await sleep(50); assert.equal(readyBody?.nonce, plan.nonce);
    await origin.seal();
    await assert.rejects(fetch(`${base}/vm/web/source-worker.mjs`, { signal: AbortSignal.timeout(3000) }));
    await assert.rejects(fetch(`${base}/__control/${plan.nonce}/0`, { signal: AbortSignal.timeout(3000) }));
    await new Promise(resolve => net.connect(origin.port, '127.0.0.1').on('connect', function () { this.destroy(); resolve(); }));
    await sleep(100);
    assert.equal(origin.witness.other.length, 1); assert.match(origin.witness.other[0].line, /^GET \/vm\/web\/source-worker\.mjs /);
    assert.equal(origin.witness.control.length, 1);
    assert.equal(origin.witness.bare.length, 1);
    const body = JSON.stringify({ schema: 'x', ok: true });
    const reply = await new Promise((resolve, reject) => {
      const socket = net.connect(origin.port, '127.0.0.1', () => socket.write(`POST /__report HTTP/1.1\r\nHost: x\r\nContent-Length: ${body.length}\r\n\r\n${body}`));
      let text = ''; socket.on('data', c => { text += c; }); socket.on('close', () => resolve(text)); socket.on('error', reject);
    });
    assert.match(reply, /^HTTP\/1\.1 204/);
    assert.deepEqual(await origin.reported, { schema: 'x', ok: true });
    assert.equal(origin.witness.other.length, 1, 'the report is the only allowed post-seal request');
  } finally { await origin.close(); }
});

test('process-tree memory observation reads real /proc data, finds children and labels roles', async () => {
  const memory = readProcessMemory(process.pid);
  assert.ok(memory.rssKb > 0 && memory.hwmKb >= memory.rssKb);
  assert.ok(memory.pssKb > 0 || memory.pssUnavailable, 'PSS is read or its unavailability is recorded');
  const child = spawn('sleep', ['5'], { stdio: 'ignore' });
  try {
    await sleep(100);
    assert.ok(descendants(scanProcesses(), process.pid).includes(child.pid));
    const sampler = new MemorySampler(() => process.pid, 20);
    sampler.start(); await sleep(150); await sampler.stop();
    assert.ok(sampler.samples.length >= 3);
    const last = sampler.samples.at(-1);
    assert.ok(last.rssKb > 0 && last.procs.some(p => p.pid === child.pid) && last.procs.some(p => p.pid === process.pid));
  } finally { child.kill(); }
  assert.equal(roleOf({ comm: 'chrome' }, ['/opt/chrome', '--type=renderer', '--x']), 'renderer');
  assert.equal(roleOf({ comm: 'firefox' }, ['/f', '-contentproc', '-childID', '3', 'tab']), 'gecko-tab');
  assert.equal(roleOf({ comm: 'WebKitWebProces' }, ['/w']), 'WebKitWebProces');
});

test('memory analysis separates the sealed idle control from the workload window and reports absence honestly', () => {
  assert.equal(analyzeMemory([], new Set(['status: EACCES']), {}, {}).status, 'unavailable');
  const proc = (pid, role, pss, hwm) => ({ pid, role, rssKb: pss * 2, pssKb: pss, hwmKb: hwm });
  const sample = (t, a, b) => ({ t, rssKb: (a + b) * 2, pssKb: a + b, procs: [proc(1, 'main', a, a), proc(2, 'renderer', b, b + 10)] });
  const samples = [];
  for (let t = 0; t <= 1000; t += 100) samples.push(sample(t, 100, t >= 500 && t <= 700 ? 160 : 150));
  const phases = { idleStartEpochMs: 100, idleEndEpochMs: 400, windowStartEpochMs: 500, windowEndEpochMs: 700, negativesStartEpochMs: 0, negativesEndEpochMs: 50, sealedEpochMs: 100, preloadedEpochMs: 0, settledEpochMs: 1000 };
  const result = analyzeMemory(samples, new Set(), phases, { pageStartEpochMs: 0, readyPostEpochMs: 50 });
  assert.equal(result.idle.pssKb.median, 250); assert.equal(result.window.peakPssKb, 260);
  assert.equal(result.window.peakPssExcessOverIdleMedianKb, 10);
  assert.equal(result.perProcessWindow[0].role, 'renderer'); assert.equal(result.perProcessWindow[0].windowPeakExcessPssKb, 10);
  assert.equal(result.perProcessWindow[0].excessExceedsTwiceIdleSpread, true);
  // A process whose own idle movement is as large as the window excess is not attributed to the workload.
  const noisy = samples.map(s => ({ ...s, procs: s.procs.map(p => (p.pid === 2 && s.t >= 100 && s.t <= 400 ? { ...p, pssKb: p.pssKb + (s.t % 200 === 0 ? 10 : -10) } : p)) }));
  const noisyResult = analyzeMemory(noisy, new Set(), phases, { pageStartEpochMs: 0, readyPostEpochMs: 50 });
  assert.equal(noisyResult.perProcessWindow.find(p => p.pid === 2).excessExceedsTwiceIdleSpread, false);
});
