import test from 'node:test';
import assert from 'node:assert/strict';
import {CAPABILITY_REASONS, POLICIES, SELECTION_TABLE, SelectionError, mintProbe, selectImplementation} from '../implementation-selection.mjs';
import {GpuRuntime, runSaxpy} from '../runtime.mjs';
import {SAXPY_REFLECTION} from '../shaders/saxpy.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {DEFAULT_LIMITS} from '../device-limits.mjs';

const gpu = {algorithm: 'a-v1', semantic_equivalence: 'reference'};
const cpuOk = {algorithm: 'a-v1', semantic_equivalence: 'bit-exact'};
const cpuNone = {algorithm: 'a-v1', semantic_equivalence: 'none'};
const outcome = fn => { try { return {...fn()}; } catch (error) { if (error instanceof SelectionError) return {error: error.code, reason: error.reason}; throw error; } };
const ready = () => mintProbe({ready: true});
const failed = code => mintProbe({ready: false, code});

test('the table is total, ordered and every (policy, declaration, outcome) cell decides exactly one way', () => {
  assert.deepEqual(SELECTION_TABLE.map(row => row.order), [1, 2, 3, 4, 5, 6]);
  assert.ok(Object.isFrozen(SELECTION_TABLE) && SELECTION_TABLE.every(Object.isFrozen));
  const probes = [['ready', ready()], ...CAPABILITY_REASONS.map(code => [code, failed(code)]), ['SHADER_COMPILE_FAILED', failed('SHADER_COMPILE_FAILED')], ['DEVICE_LOST', failed('DEVICE_LOST')], ['undefined', failed(undefined)]];
  const declarations = [['no-cpu', {gpu}], ['cpu-bit-exact', {gpu, cpu: cpuOk}], ['cpu-equivalence-none', {gpu, cpu: cpuNone}]];
  let cells = 0;
  for (const policy of POLICIES) for (const [dName, declared] of declarations) for (const [pName, probe] of probes) {
    const result = outcome(() => selectImplementation({policy, declared, probe}));
    const equivalent = declared.cpu !== undefined && declared.cpu.semantic_equivalence !== 'none';
    const capability = CAPABILITY_REASONS.includes(pName);
    let want;
    if (policy === 'cpu-only') want = equivalent ? {order: 1, backend: 'cpu', reason: 'CPU_ONLY_POLICY'} : {error: 'NO_EQUIVALENT_FALLBACK', reason: 'CPU_ONLY_POLICY'};
    else if (pName === 'ready') want = {order: 2, backend: 'gpu', reason: 'GPU_SELECTED'};
    else if (!capability) want = {error: 'UNKNOWN_FAILURE', reason: pName === 'undefined' ? 'undefined' : pName};
    else if (policy === 'prefer-gpu') want = equivalent ? {order: 3, backend: 'cpu', reason: pName} : {error: 'NO_EQUIVALENT_FALLBACK', reason: pName};
    else want = {error: 'GPU_REQUIRED', reason: pName};
    for (const [key, value] of Object.entries(want)) assert.equal(result[key], value, `${policy}/${dName}/${pName}: ${key} in ${JSON.stringify(result)}`);
    if (result.backend) assert.equal(result.semantic_equivalence, result.backend === 'cpu' ? declared.cpu.semantic_equivalence : 'reference');
    cells++;
  }
  assert.equal(cells, 3 * 3 * (1 + CAPABILITY_REASONS.length + 3));
});

test('selection refuses forged probes and malformed declarations instead of downgrading', () => {
  for (const forged of [{status: 'failed', code: 'GPU_UNAVAILABLE'}, {status: 'ready'}, Object.freeze({status: 'ready'}), null, undefined, 'ready', {gpuPresent: false}]) {
    assert.equal(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: cpuOk}, probe: forged})).error, 'FORGED_PROBE');
  }
  assert.equal(outcome(() => selectImplementation({policy: 'maybe', declared: {gpu}, probe: ready()})).error, 'INVALID_POLICY');
  assert.equal(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {cpu: cpuOk}, probe: ready()})).error, 'INVALID_DECLARATION');
  assert.equal(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: {algorithm: 'x', semantic_equivalence: 'close-enough'}}, probe: ready()})).error, 'INVALID_DECLARATION');
  assert.equal(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: null, probe: ready()})).error, 'INVALID_DECLARATION');
});

test('selection reads no URL, stored setting, global flag, environment variable or user agent', () => {
  const base = outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: cpuOk}, probe: failed('GPU_UNAVAILABLE')}));
  const ready0 = outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: cpuOk}, probe: ready()}));
  const hostile = {
    location: {search: '?gpu=off&implementation=cpu&khan-policy=cpu-only', href: 'https://x/?gpu=off'}, localStorage: {getItem: () => 'cpu', 'khan.implementation': 'cpu'},
    KHAN_ENV: {gpu: false}, __KHAN_FORCE_CPU__: true, navigator: {gpu: undefined, userAgent: 'Mozilla/5.0 (iPhone)'},
  };
  const saved = {};
  for (const [key, value] of Object.entries(hostile)) { saved[key] = Object.getOwnPropertyDescriptor(globalThis, key); Object.defineProperty(globalThis, key, {value, configurable: true, writable: true}); }
  process.env.KHAN_FORCE_CPU = '1'; process.env.GPU = 'off';
  try {
    assert.deepEqual(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: cpuOk}, probe: failed('GPU_UNAVAILABLE')})), base);
    assert.deepEqual(outcome(() => selectImplementation({policy: 'prefer-gpu', declared: {gpu, cpu: cpuOk}, probe: ready()})), ready0);
    assert.equal(ready0.backend, 'gpu', 'a forged downgrade request did not move selection to the CPU');
  } finally {
    for (const [key, descriptor] of Object.entries(saved)) { if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete globalThis[key]; }
    delete process.env.KHAN_FORCE_CPU; delete process.env.GPU;
  }
  // The caller-facing options of runSaxpy have no environment parameter: an unknown option is not an environment claim.
  assert.equal(SELECTION_TABLE.some(row => /url|storage|environment|user.?agent/i.test(row.when)), false);
});

const cpuFallback = (counter) => ({algorithm: SAXPY_REFLECTION.algorithm, run: async ({x, y, a}) => { counter.n++; return Float32Array.from(y, (v, i) => Math.fround(Math.fround(a * x[i]) + v)); }});
const args = {x: new Float32Array([1, 2, 3]), y: new Float32Array([4, 5, 6]), a: 2};

test('forced no adapter, a failed pipeline and a lost device select exactly what the table says and never replay on the CPU', async () => {
  const counter = {n: 0};
  // Forced no adapter: a capability failure before computation. prefer-gpu uses the declared equivalent CPU implementation.
  const none = createFakeGpu({noAdapter: true});
  const used = await runSaxpy({gpu: none.gpu, ...args, cpuFallback: cpuFallback(counter)});
  assert.deepEqual([used.backend, used.reason, used.selection_order, used.semantic_equivalence], ['cpu', 'ADAPTER_UNAVAILABLE', 3, 'caller-declared-equivalent']);
  assert.deepEqual([...used.values], [6, 9, 12]);
  assert.equal(counter.n, 1);
  await assert.rejects(runSaxpy({gpu: createFakeGpu({noAdapter: true}).gpu, ...args, cpuFallback: cpuFallback(counter), policy: 'gpu-required'}), {code: 'ADAPTER_UNAVAILABLE'});
  await assert.rejects(runSaxpy({gpu: createFakeGpu({noAdapter: true}).gpu, ...args}), {code: 'ADAPTER_UNAVAILABLE'}, 'no declared CPU implementation: the original failure is returned');
  assert.equal(counter.n, 1);
  // Shader failure: returned with diagnostics, never replayed.
  const broken = createFakeGpu({});
  broken.failShader = true;
  const error = await runSaxpy({gpu: broken.gpu, ...args, cpuFallback: cpuFallback(counter)}).then(() => null, e => e);
  assert.equal(error.code, 'SHADER_COMPILE_FAILED');
  assert.deepEqual(error.details.diagnostics.map(d => d.message), ['Injected WGSL error']);
  assert.ok(Object.isFrozen(error.details.diagnostics));
  assert.equal(counter.n, 1, 'a shader failure never replays on the CPU');
  // Device loss after creation (before any resource): returned, never replayed.
  const lost = createFakeGpu({lostAtRequest: true});
  const lostError = await runSaxpy({gpu: lost.gpu, ...args, cpuFallback: cpuFallback(counter)}).then(() => null, e => e);
  assert.equal(lostError.code, 'DEVICE_LOST');
  assert.equal(counter.n, 1, 'a lost device never replays on the CPU');
  // Zero compute limits are a capability failure: gpu-required refuses, prefer-gpu uses the declared CPU implementation.
  const zero = createFakeGpu({adapterLimits: {...DEFAULT_LIMITS, maxComputeWorkgroupsPerDimension: 0}});
  const zeroUsed = await runSaxpy({gpu: zero.gpu, ...args, cpuFallback: cpuFallback(counter)});
  assert.deepEqual([zeroUsed.backend, zeroUsed.reason], ['cpu', 'GPU_REQUIRED']);
  // cpu-only never creates a device.
  const cpuOnly = createFakeGpu();
  const only = await runSaxpy({gpu: cpuOnly.gpu, ...args, cpuFallback: cpuFallback(counter), policy: 'cpu-only'});
  assert.deepEqual([only.backend, only.reason, only.selection_order], ['cpu', 'CPU_ONLY_POLICY', 1]);
  assert.equal(cpuOnly.calls.length, 0);
  // Equivalence none is declared: a fallback is refused, with the capability reason kept.
  const noEq = createFakeGpu({noAdapter: true});
  await assert.rejects(runSaxpy({gpu: noEq.gpu, ...args, cpuFallback: {...cpuFallback(counter), semanticEquivalence: 'none'}}), {code: 'ADAPTER_UNAVAILABLE'});
});

test('runtime timings are a bounded, host-side log of upload, compute, readback and wipe jobs', async () => {
  const fake = createFakeGpu();
  const runtime = await GpuRuntime.create({gpu: fake.gpu, budgetBytes: 1 << 20});
  const x = await runtime.createStorage({byteLength: 8}), y = await runtime.createStorage({byteLength: 8});
  await runtime.write(x, new Uint8Array(new Float32Array([1, 2]).buffer)); await runtime.write(y, new Uint8Array(new Float32Array([3, 4]).buffer));
  await runtime.submitSaxpy({x, y, a: 2, length: 2}).wait();
  await runtime.read(y); await runtime.wipe(x);
  const timings = runtime.timings();
  assert.deepEqual(timings.map(t => t.kind), ['upload', 'upload', 'compute', 'readback', 'wipe']);
  for (const t of timings) {
    assert.equal(t.status, 'completed');
    assert.ok(Number.isFinite(t.totalMs) && t.totalMs >= 0 && t.compileMs >= 0 && t.completeMs >= 0 && t.completeMs <= t.totalMs + 1, JSON.stringify(t));
  }
  assert.ok(Object.isFrozen(timings) && Object.isFrozen(timings[0]));
  for (let i = 0; i < 300; i++) await runtime.wipe(x);
  assert.equal(runtime.timings().length, 256, 'the log is a bounded ring');
  runtime.destroy();
});
