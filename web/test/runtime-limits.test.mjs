import test from 'node:test';
import assert from 'node:assert/strict';
import {GpuRuntime, runSaxpy} from '../runtime.mjs';
import {adapterKind} from '../adapter-kind.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {COMPUTE_LIMITS, DEFAULT_LIMITS} from '../device-limits.mjs';
import {SAXPY_REFLECTION} from '../shaders/saxpy.mjs';

// Adapter kind, zero-limit refusal, requested-versus-granted limit log, lost-observer ordering and hooked-allocator
// detection (P010-T03) on the instrumented fake device. Real-device versions run in qualification/run-webgpu-runtime.mjs.
const names = fake => fake.calls.map(call => call.name);
const none = (fake, ...forbidden) => forbidden.every(name => !names(fake).includes(name));

test('adapter kind reads only isFallbackAdapter and the coarse fields, and withholds rather than guesses', () => {
  assert.deepEqual({...adapterKind({isFallbackAdapter: true, info: {vendor: 'google', architecture: 'swiftshader'}})}, {kind: 'fallback', vendor: 'google', architecture: 'swiftshader'});
  assert.equal(adapterKind({isFallbackAdapter: false}).kind, 'non-fallback');
  assert.equal(adapterKind({info: {isFallbackAdapter: false, vendor: 'nvidia'}}).kind, 'non-fallback');
  assert.equal(adapterKind({}).kind, 'withheld');
  assert.equal(adapterKind({isFallbackAdapter: 'true'}).kind, 'withheld', 'a non-boolean flag is not trusted');
  assert.equal(adapterKind(null).kind, 'withheld');
  assert.equal(adapterKind({info: {vendor: '<script>', architecture: 'x'.repeat(65)}}).vendor, '', 'coarse fields are sanitized');
  assert.ok(Object.isFrozen(adapterKind({})));
  const touched = [];
  const hostile = target => new Proxy(target, {get(object, key) { touched.push(String(key)); if (['description', 'device', 'requestAdapterInfo', 'subgroupMinSize'].includes(String(key))) throw new Error(`forbidden read of ${String(key)}`); return Reflect.get(object, key); }});
  const adapter = hostile({isFallbackAdapter: false, info: hostile({vendor: 'v', architecture: 'a', description: 'secret', device: 'id', isFallbackAdapter: true})});
  assert.equal(adapterKind(adapter).kind, 'non-fallback');
  assert.deepEqual([...new Set(touched)].sort(), ['architecture', 'info', 'isFallbackAdapter', 'vendor']);
});

test('the runtime logs the adapter kind it derived and the exact limits it requested and was granted', async () => {
  const fake = createFakeGpu({isFallbackAdapter: false, adapterInfo: {vendor: 'fake', architecture: 'model', description: 'not read'}, adapterLimits: {...DEFAULT_LIMITS, maxStorageBufferBindingSize: 4294967292, maxBufferSize: 4294967296, maxComputeWorkgroupSizeX: 1024, maxComputeInvocationsPerWorkgroup: 1024}});
  const runtime = await GpuRuntime.create({gpu: fake.gpu});
  const report = runtime.deviceReport();
  assert.equal(report.adapterKind.kind, 'non-fallback');
  assert.equal(report.adapterKind.vendor, 'fake');
  // The request is the artifact's own need (SAXPY), never the adapter maximum.
  const request = fake.calls.find(call => call.name === 'requestDevice').detail;
  assert.deepEqual(request.requiredLimits, {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxStorageBuffersPerShaderStage: 2, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16});
  assert.deepEqual({...report.requestedLimits}, request.requiredLimits);
  assert.equal(report.limitProfile, 'default');
  assert.equal(report.grantedLimits.maxComputeWorkgroupSizeX, 256, 'the granted value is logged, not the requested one');
  assert.deepEqual([...report.requestedFeatures], []);
  assert.ok(Object.isFrozen(report) && Object.isFrozen(report.grantedLimits));
  for (const name of COMPUTE_LIMITS) assert.ok(name in report.grantedLimits, name);
  runtime.destroy();
});

test('zero or missing compute limits refuse as gpu-required with a reason before any device, resource or pipeline', async () => {
  for (const [label, limits] of [['zero invocations', {...DEFAULT_LIMITS, maxComputeInvocationsPerWorkgroup: 0}], ['zero dispatch', {...DEFAULT_LIMITS, maxComputeWorkgroupsPerDimension: 0}], ['zero workgroup size', {...DEFAULT_LIMITS, maxComputeWorkgroupSizeX: 0, maxComputeWorkgroupSizeY: 0}], ['missing', {}]]) {
    const fake = createFakeGpu({adapterLimits: limits});
    await assert.rejects(GpuRuntime.create({gpu: fake.gpu}), error => {
      assert.equal(error.code, 'GPU_REQUIRED', label);
      assert.equal(error.details.reason, 'zero-compute-limit'); assert.equal(error.details.stage, 'adapter');
      assert.ok(error.details.limits.length >= 1 && Object.isFrozen(error.details));
      return true;
    });
    assert.ok(none(fake, 'requestDevice', 'createBuffer', 'createShaderModule', 'createComputePipelineAsync'), label);
  }
  // A device granted zero limits (a hostile or broken request path) fails the same way and is destroyed.
  const fake = createFakeGpu({grantedLimits: {maxComputeInvocationsPerWorkgroup: 0}});
  await assert.rejects(GpuRuntime.create({gpu: fake.gpu}), error => error.code === 'GPU_REQUIRED' && error.details.stage === 'device');
  assert.ok(names(fake).includes('destroyDevice'));
  assert.ok(none(fake, 'createBuffer', 'createShaderModule', 'createComputePipelineAsync'));
  // The declared policy decides what the failure means: prefer-gpu may use the equivalent CPU implementation, gpu-required may not.
  const cpuFallback = {algorithm: SAXPY_REFLECTION.algorithm, run: async ({x, y, a}) => Float32Array.from(y, (v, i) => Math.fround(Math.fround(a * x[i]) + v))};
  const refused = createFakeGpu({adapterLimits: {...DEFAULT_LIMITS, maxComputeInvocationsPerWorkgroup: 0}});
  const x = new Float32Array([1, 2]), y = new Float32Array([3, 4]);
  const used = await runSaxpy({gpu: refused.gpu, x, y, a: 2, cpuFallback});
  assert.deepEqual([used.backend, used.reason], ['cpu', 'GPU_REQUIRED']);
  await assert.rejects(runSaxpy({gpu: refused.gpu, x, y, a: 2, cpuFallback, policy: 'gpu-required'}), {code: 'GPU_REQUIRED'});
});

test('a limit below the artifact need stays LIMIT_UNAVAILABLE and nothing is created', async () => {
  const fake = createFakeGpu({adapterLimits: {...DEFAULT_LIMITS, maxComputeInvocationsPerWorkgroup: 32}});
  await assert.rejects(GpuRuntime.create({gpu: fake.gpu}), {code: 'LIMIT_UNAVAILABLE'});
  assert.ok(none(fake, 'requestDevice', 'createBuffer'));
});

test('the device-lost observer is registered before the first resource, and a lost device creates nothing', async () => {
  const fake = createFakeGpu();
  const runtime = await GpuRuntime.create({gpu: fake.gpu, budgetBytes: 4096});
  await runtime.createStorage({byteLength: 16});
  const order = names(fake);
  assert.ok(order.indexOf('lostObserved') >= 0 && order.indexOf('lostObserved') < order.indexOf('createBuffer'), 'lost observer first');
  runtime.destroy();
  const lost = createFakeGpu({lostAtRequest: true});
  const dead = await GpuRuntime.create({gpu: lost.gpu, budgetBytes: 4096});
  await assert.rejects(dead.createStorage({byteLength: 16}), {code: 'DEVICE_LOST'});
  assert.ok(none(lost, 'createBuffer'), 'no resource is created on a device that was already lost');
  assert.equal(dead.snapshot().state, 'lost');
});

test('a hooked allocator that widens usage or changes size is detected, its buffer destroyed and nothing is tracked', async () => {
  const cases = [
    ['COPY_SRC added to a uniform', 'Khan uniform', {usage: 64 | 8 | 4}],
    ['MAP_READ added to a storage buffer', 'Khan storage', {usage: 128 | 4 | 8 | 1}],
    ['size changed', 'Khan storage', {size: 20}],
  ];
  for (const [label, role, change] of cases) {
    const created = [];
    const bufferHook = descriptor => {
      if (descriptor.label !== role) return null;
      const buffer = {...descriptor, ...change, destroyed: false, destroy() { this.destroyed = true; }}; created.push(buffer); return buffer;
    };
    const fake = createFakeGpu({bufferHook});
    const runtime = await GpuRuntime.create({gpu: fake.gpu, budgetBytes: 4096});
    const action = role === 'Khan uniform' ? runtime.createUniform({byteLength: 16}) : runtime.createStorage({byteLength: 16});
    await assert.rejects(action, {code: 'USAGE_MISMATCH'}, label);
    assert.equal(created.length, 1); assert.equal(created[0].destroyed, true, `${label}: the widened buffer is destroyed`);
    assert.equal(runtime.snapshot().allocatedBytes, 0);
    runtime.destroy();
  }
});
