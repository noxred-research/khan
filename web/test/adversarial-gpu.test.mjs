// Adversarial families against the shipped GpuRuntime and feature selection, on the instrumented fake adapter.
// The fake is a lifecycle double: these tests execute the production runtime code, not WGSL on a device, so their
// evidence class is `fake-adapter`/E-model and they never satisfy a real-browser criterion.
import test from 'node:test';
import assert from 'node:assert/strict';
import {GpuRuntime} from '../runtime.mjs';
import {FEATURE_SETS, selectFeatureSet} from '../wasm-features.mjs';
import {createFakeGpu} from './fake-gpu.mjs';

const COPY_SRC = 4;
const f32 = values => new Uint8Array(new Float32Array(values).buffer);
const turn = () => new Promise(resolve => setImmediate(resolve));
async function runtimeOn(fake, options = {}) { return GpuRuntime.create({gpu: fake.gpu, budgetBytes: 4096, ...options}); }
async function filled(runtime, values) { const handle = await runtime.createStorage({byteLength: values.length * 4}); await runtime.write(handle, f32(values)); return handle; }

test('a granted kernel copies a STORAGE buffer out, while foreign, disposed and non-storage handles stay unreadable', async () => {
  const fake = createFakeGpu();
  const runtime = await runtimeOn(fake);
  const secret = await filled(runtime, [3.5, 7.25]);
  const hidden = await filled(runtime, [11, 13]);
  const out = await filled(runtime, [0, 0]);
  // Non-claim (ADR-K029): a kernel granted a buffer can copy it out. SAXPY with a = 1 and zeroed y is a copy.
  assert.equal((await runtime.submitSaxpy({x: secret, y: out, a: 1, length: 2}).wait()).status, 'completed');
  assert.deepEqual([...new Float32Array((await runtime.read(out)).buffer)], [3.5, 7.25]);
  // Authority is exactly the bound handles: the unbound buffer's contents are not in the output.
  assert.ok(![...new Float32Array((await runtime.read(out)).buffer)].some(value => value === 11 || value === 13));
  assert.deepEqual([...new Float32Array((await runtime.read(hidden)).buffer)], [11, 13]);
  // The surface makes no confidentiality or isolation claim that a reader could mistake for a guarantee.
  const surface = JSON.stringify([Object.keys(runtime.snapshot()), Object.keys(runtime.inspect(secret))]);
  assert.doesNotMatch(surface, /confiden|isolat|secret|private/i);
  // Handles that were never granted are refused with stable codes.
  const params = await runtime.createUniform({byteLength: 16});
  await runtime.write(params, new Uint8Array(16));
  await assert.rejects(runtime.read(params), {code: 'ROLE_MISMATCH'});
  const other = await runtimeOn(createFakeGpu());
  const foreign = await filled(other, [1, 2]);
  assert.throws(() => runtime.submitSaxpy({x: foreign, y: out, a: 1, length: 2}), {code: 'FOREIGN_HANDLE'});
  await assert.rejects(runtime.read(foreign), {code: 'FOREIGN_HANDLE'});
  runtime.dispose(secret);
  assert.throws(() => runtime.submitSaxpy({x: secret, y: out, a: 1, length: 2}), {code: 'DISPOSED'});
  runtime.destroy(); other.destroy();
});

test('a createBuffer hook that adds COPY_SRC never turns a uniform buffer into a readable one', async () => {
  // P010-T03: the runtime now compares each physical buffer's usage and size with its role. A hook widening a uniform buffer is
  // refused (`USAGE_MISMATCH`) and the widened buffer destroyed; it is never tracked, bound or readable. (Earlier behaviour: the buffer
  // was accepted and only the role check on `read` stopped a copy. Both properties are asserted below.)
  const widened = [];
  const fake = createFakeGpu({bufferHook: descriptor => { if (descriptor.label === 'Khan uniform') { descriptor.usage |= COPY_SRC; widened.push(descriptor); } }});
  const runtime = await runtimeOn(fake);
  const x = await filled(runtime, [2, 3]);
  const y = await filled(runtime, [4, 5]);
  const before = runtime.snapshot().allocatedBytes;
  await assert.rejects(runtime.createUniform({byteLength: 16}), {code: 'USAGE_MISMATCH'});
  // Non-vacuous: the hook really widened the usage of the uniform buffer the runtime allocated, and that buffer was destroyed.
  const uniform = [...fake.buffers].find(buffer => buffer.label === 'Khan uniform');
  assert.ok(uniform && (uniform.usage & COPY_SRC) !== 0 && widened.length === 1, 'the hook did not widen the uniform buffer');
  assert.equal(uniform.destroyed, true);
  assert.equal(runtime.snapshot().allocatedBytes, before, 'a refused buffer is never tracked');
  // The private uniform of a submission is checked the same way: the job fails and no copy or dispatch reads from a widened buffer.
  const copies = () => fake.calls.filter(call => call.name === 'copyBufferToBuffer').length;
  const dispatches = () => fake.calls.filter(call => call.name === 'dispatchWorkgroups').length;
  const copiesBefore = copies(), dispatchesBefore = dispatches();
  await assert.rejects(runtime.submitSaxpy({x, y, a: 2, length: 2}).wait(), {code: 'USAGE_MISMATCH'});
  assert.equal(copies(), copiesBefore, 'a copy was issued from a non-storage buffer');
  assert.equal(dispatches(), dispatchesBefore, 'work was dispatched with a widened uniform buffer');
  runtime.destroy();
  // The second property named above: with no hook the uniform buffer is accepted, and the role check on `read` alone stops a copy out.
  const plain = await runtimeOn(createFakeGpu());
  const params = await plain.createUniform({byteLength: 16});
  await plain.write(params, new Uint8Array(16));
  await assert.rejects(plain.read(params), {code: 'ROLE_MISMATCH'});
  plain.destroy();
});

/** A GPU whose single adapter object is reused for every request; real WebGPU adapters are consumed by requestDevice. */
function consumedAdapterGpu(fake, {lostAtBirth = false} = {}) {
  let adapter, used = false;
  return {
    async requestAdapter() {
      adapter ??= await fake.gpu.requestAdapter();
      return {features: adapter.features, limits: adapter.limits, async requestDevice(descriptor) {
        if (used) throw new Error('InvalidStateError: adapter already consumed by requestDevice');
        used = true;
        const device = await adapter.requestDevice(descriptor);
        if (lostAtBirth) device.destroy();
        return device;
      }};
    },
  };
}

test('requestDevice on a consumed or expired adapter fails typed, leaves the first runtime usable and a device lost at birth is terminal', async () => {
  const fake = createFakeGpu();
  const gpu = consumedAdapterGpu(fake);
  const first = await GpuRuntime.create({gpu, budgetBytes: 4096});
  await assert.rejects(GpuRuntime.create({gpu, budgetBytes: 4096}), {code: 'DEVICE_REQUEST_FAILED'});
  assert.equal(first.snapshot().state, 'active');
  assert.equal((await first.createStorage({byteLength: 8})) !== undefined, true);
  first.destroy();
  const born = await GpuRuntime.create({gpu: consumedAdapterGpu(createFakeGpu(), {lostAtBirth: true}), budgetBytes: 4096});
  await turn();
  assert.equal(born.snapshot().state, 'lost');
  await assert.rejects(born.createStorage({byteLength: 8}), {code: 'DEVICE_LOST'});
  const absent = {requestAdapter: async () => null};
  await assert.rejects(GpuRuntime.create({gpu: absent}), {code: 'ADAPTER_UNAVAILABLE'});
});

test('a forged adapter or device cannot grant features or limits the runtime would otherwise require', async () => {
  // The adapter claims shader-f16, the granted device does not have it: the runtime must refuse and release the device.
  const fake = createFakeGpu({features: ['shader-f16']});
  const real = await fake.gpu.requestAdapter();
  const forged = {requestAdapter: async () => ({features: real.features, limits: real.limits, requestDevice: async descriptor => {
    const device = await real.requestDevice(descriptor);
    return new Proxy(device, {get: (target, key) => (key === 'features' ? new Set() : Reflect.get(target, key))});
  }})};
  await assert.rejects(GpuRuntime.create({gpu: forged, requiredFeatures: ['shader-f16']}), {code: 'FEATURE_UNAVAILABLE'});
  assert.ok(fake.calls.some(call => call.name === 'destroyDevice'), 'the refused device was not destroyed');
  // A device granting zero for a limit the runtime depends on is refused as well.
  const zero = createFakeGpu({grantedLimits: {maxBufferSize: 0}});
  await assert.rejects(GpuRuntime.create({gpu: zero.gpu}), {code: 'LIMIT_UNAVAILABLE'});
  assert.ok(zero.calls.some(call => call.name === 'destroyDevice'));
  // Forged required-feature lists are refused before any adapter is requested.
  const untouched = createFakeGpu();
  for (const requiredFeatures of [[1], [''], 'shader-f16', {length: 1, 0: 'shader-f16'}, new Array(2), Array.from({length: 33}, (_, i) => `f${i}`)]) {
    await assert.rejects(GpuRuntime.create({gpu: untouched.gpu, requiredFeatures}), {code: 'FEATURE_UNAVAILABLE'});
  }
  assert.equal(untouched.calls.filter(call => call.name === 'requestAdapter').length, 0);
});

test('a forged host environment cannot select a feature set whose requirements it does not satisfy', () => {
  const entries = Object.entries(FEATURE_SETS).map(([feature_set, {requires}]) => ({feature_set, requires: [...requires], observed_features: [], package: feature_set}));
  const view = {entries};
  const claimsEverything = isolated => ({
    webAssembly: {validate: () => true, Memory: class { constructor() { this.buffer = new SharedArrayBuffer(65536); } }},
    sharedArrayBuffer: SharedArrayBuffer, crossOriginIsolated: isolated,
  });
  // Positive control: an isolated host that truly satisfies everything gets the most capable set.
  assert.equal(selectFeatureSet(view, claimsEverything(true)).feature_set, 'threads');
  // The same forged claims with isolation withheld never reach threads, and the refusal names the missing requirement.
  const downgraded = selectFeatureSet(view, claimsEverything(false));
  assert.notEqual(downgraded.feature_set, 'threads');
  assert.ok(downgraded.rejected.some(item => item.feature_set === 'threads' && item.missing.includes('cross-origin-isolated')));
  // A forged engine returning a truthy non-boolean from validate does not count as support.
  const truthy = selectFeatureSet(view, {...claimsEverything(true), webAssembly: {validate: () => 'yes', Memory: class { constructor() { throw new Error('no'); } }}});
  assert.equal(truthy.feature_set, 'mvp');
  // A manifest view that lies about a set's requirements is refused rather than trusted.
  const lying = {entries: entries.map(entry => (entry.feature_set === 'threads' ? {...entry, requires: []} : entry))};
  assert.throws(() => selectFeatureSet(lying, claimsEverything(false)), /F003/);
});
