import test from 'node:test';
import assert from 'node:assert/strict';
import { GpuRuntime, runSaxpy } from '../runtime.mjs';
import { createFakeGpu } from './fake-gpu.mjs';
import {loadKernelPackage, packKernelParameters} from '../kernel-package.mjs';
import {mkdtemp, writeFile, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {compilerPath} from './support.mjs';

const bytes = values => new Uint8Array(new Float32Array(values).buffer);
async function setup(options = {}) {
  const fake = createFakeGpu(options);
  const runtime = await GpuRuntime.create({ gpu: fake.gpu, budgetBytes: 4096, ...options.runtime });
  const x = await runtime.createStorage({ byteLength: 8 });
  const y = await runtime.createStorage({ byteLength: 8 });
  await runtime.write(x, bytes([2, 3]));
  await runtime.write(y, bytes([4, 5]));
  return { fake, runtime, x, y };
}
const turn = () => new Promise(resolve => setImmediate(resolve));

test('production path compiles, binds, dispatches and returns owned readback', async () => {
  const { fake, runtime, x, y } = await setup();
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  assert.equal((await job.wait()).status, 'completed');
  const result = await runtime.read(y);
  assert.deepEqual([...new Float32Array(result.buffer)], [8, 11]);
  result.fill(0);
  assert.deepEqual([...new Float32Array((await runtime.read(y)).buffer)], [8, 11]);
  for (const call of ['createShaderModule', 'createComputePipelineAsync', 'createBindGroup', 'dispatchWorkgroups', 'submit', 'onSubmittedWorkDone', 'mapAsync', 'unmap']) assert.ok(fake.calls.some(c => c.name === call), call);
  assert.equal(Object.hasOwn(y, 'buffer'), false);
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
});

test('aligned size, grants, bounds and duplicate alias checks precede GPU submission', async () => {
  const { fake, runtime, x, y } = await setup();
  await assert.rejects(runtime.createStorage({ byteLength: 3 }), { code: 'ALIGNMENT' });
  await assert.rejects(runtime.createStorage({ byteLength: 0 }), { code: 'INVALID_SIZE' });
  assert.throws(() => runtime.submitSaxpy({ x, y: x, a: 1, length: 2 }), { code: 'ALIAS_CONFLICT' });
  assert.throws(() => runtime.submitSaxpy({ x, y, a: 1, length: 3 }), { code: 'BOUNDS' });
  await assert.rejects(runtime.write(y, new Uint8Array(4), { byteOffset: 2 }), { code: 'ALIGNMENT' });
  assert.equal(fake.calls.filter(c => c.name === 'dispatchWorkgroups').length, 0);
  runtime.destroy();
});

test('abandoning a submitted job does not release leases or permit host access', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  await turn();
  assert.equal(job.snapshot().status, 'submitted');
  job.abandon();
  assert.equal(runtime.inspect(y).leases, 1);
  await assert.rejects(runtime.write(y, bytes([1, 2])), { code: 'LEASE_CONFLICT' });
  await assert.rejects(runtime.read(y), { code: 'LEASE_CONFLICT' });
  assert.throws(() => runtime.dispose(y), { code: 'LEASE_CONFLICT' });
  fake.finish();
  assert.equal((await job.wait()).abandoned, true);
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
});

test('scheduler keeps job rooted after public handle is discarded', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.holdCompletion = true;
  runtime.submitSaxpy({ x, y, a: 2, length: 2 }).abandon();
  await turn();
  assert.equal(runtime.snapshot().pendingJobs, 1);
  fake.finish(); await turn();
  assert.equal(runtime.snapshot().pendingJobs, 0);
  assert.equal(runtime.inspect(y).validity, 'valid');
  runtime.destroy();
});

test('queue completion with a validation error is failure, not valid output', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.nextScopeError = { message: 'injected validation failure' };
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  await assert.rejects(job.wait(), { code: 'GPU_VALIDATION' });
  assert.equal(runtime.inspect(y).validity, 'invalid');
  await assert.rejects(runtime.read(y), { code: 'INVALID_RESULT' });
  assert.equal(runtime.inspect(y).leases, 0);
  await runtime.write(y, bytes([10, 20]));
  assert.equal(runtime.inspect(y).validity, 'valid');
  runtime.destroy();
});

test('unknown completion quarantines buffers and retains leases', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.rejectCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  await assert.rejects(job.wait(), { code: 'COMPLETION_UNKNOWN' });
  assert.equal(runtime.inspect(y).state, 'quarantined');
  assert.equal(runtime.inspect(y).leases, 1);
  assert.throws(() => runtime.dispose(y), { code: 'QUARANTINED' });
  runtime.destroy();
});

test('device loss invalidates handles and rejects all dependent jobs', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  await turn(); fake.lose();
  await assert.rejects(job.wait(), { code: 'DEVICE_LOST' });
  await assert.rejects(runtime.read(y), { code: 'DEVICE_LOST' });
  assert.equal(runtime.snapshot().state, 'lost');
  runtime.destroy();
});

test('cross-runtime and disposed handles are rejected before use', async () => {
  const a = await setup(), b = await setup();
  assert.throws(() => b.runtime.submitSaxpy({ x: a.x, y: b.y, a: 1, length: 2 }), { code: 'FOREIGN_HANDLE' });
  a.runtime.dispose(a.x);
  await assert.rejects(a.runtime.read(a.x), { code: 'DISPOSED' });
  a.runtime.destroy(); b.runtime.destroy();
});

test('readback mapping failure does not return data or leak staging budget', async () => {
  const { fake, runtime, y } = await setup();
  const before = runtime.snapshot().allocatedBytes;
  fake.rejectMap = true;
  await assert.rejects(runtime.read(y), { code: 'MAP_FAILED' });
  assert.equal(runtime.snapshot().allocatedBytes, before);
  runtime.destroy();
});

test('missing capability chooses only an explicitly equivalent injected fallback', async () => {
  const fallback = { algorithm: 'saxpy-f32-v1', run: ({ x, y, a }) => Float32Array.from(y, (v, i) => Math.fround(Math.fround(a * x[i]) + v)) };
  const result = await runSaxpy({ gpu: null, x: new Float32Array([2]), y: new Float32Array([3]), a: 2, cpuFallback: fallback });
  assert.equal(result.backend, 'cpu'); assert.equal(result.reason, 'GPU_UNAVAILABLE'); assert.deepEqual([...result.values], [7]);
  await assert.rejects(runSaxpy({ gpu: null, x: new Float32Array([2]), y: new Float32Array([3]), a: 2, policy: 'gpu-required', cpuFallback: fallback }), { code: 'GPU_UNAVAILABLE' });
});

test('no CPU replay after submitted GPU failure', async () => {
  const fake = createFakeGpu();
  fake.failDispatch = true;
  let fallbackCalls = 0;
  await assert.rejects(runSaxpy({ gpu: fake.gpu, x: new Float32Array([2]), y: new Float32Array([3]), a: 2, cpuFallback: { algorithm: 'saxpy-f32-v1', run() { fallbackCalls++; return new Float32Array([7]); } } }));
  assert.equal(fallbackCalls, 0);
});

test('real browser hardware qualification is explicitly unavailable in Node', { skip: 'Requires a real browser, real adapter and pinned hardware profile; fake-device tests are not qualification' }, () => {});

test('actual descriptor usages separate storage, uniform and readback resources', async () => {
  const { fake, runtime, x, y } = await setup();
  await runtime.submitSaxpy({ x, y, a: 1, length: 2 }).wait();
  await runtime.read(y);
  const descriptors = fake.calls.filter(c => c.name === 'createBuffer').map(c => c.detail);
  assert.ok(descriptors.some(d => d.label === 'Khan storage' && d.usage === (128 | 4 | 8)));
  assert.ok(descriptors.some(d => d.label === 'Khan uniform' && d.usage === (64 | 8) && d.size === 16));
  assert.ok(descriptors.some(d => d.label === 'Khan readback' && d.usage === (1 | 8)));
  assert.ok(descriptors.every(d => d.mappedAtCreation === false));
  runtime.destroy();
});

test('pending readback retains access lease until mapping and copy finish', async () => {
  const { fake, runtime, y } = await setup();
  fake.holdMap = true;
  const reading = runtime.read(y);
  await turn();
  assert.ok([...fake.buffers].some(b => b.state === 'pending'));
  await assert.rejects(runtime.write(y, bytes([8, 9])), { code: 'LEASE_CONFLICT' });
  fake.finishMap();
  assert.deepEqual([...new Float32Array((await reading).buffer)], [4, 5]);
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
});

test('pipeline compilation rejection never dispatches or invalidates untouched output', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.failPipeline = true;
  const job = runtime.submitSaxpy({ x, y, a: 1, length: 2 });
  await assert.rejects(job.wait(), { code: 'PIPELINE_FAILED' });
  assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false);
  assert.equal(runtime.inspect(y).validity, 'valid');
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
});

test('granted limits and request failures have typed negative selection reasons', async () => {
  await assert.rejects(GpuRuntime.create({ gpu: createFakeGpu({ noAdapter: true }).gpu }), { code: 'ADAPTER_UNAVAILABLE' });
  await assert.rejects(GpuRuntime.create({ gpu: createFakeGpu({ rejectDevice: true }).gpu }), { code: 'DEVICE_REQUEST_FAILED' });
  await assert.rejects(GpuRuntime.create({ gpu: createFakeGpu({ grantedLimits: { maxComputeInvocationsPerWorkgroup: 32 } }).gpu }), { code: 'LIMIT_UNAVAILABLE' });
  await assert.rejects(GpuRuntime.create({ gpu: createFakeGpu().gpu, requiredFeatures: ['timestamp-query'] }), { code: 'FEATURE_UNAVAILABLE' });
});

test('budget exhaustion before dispatch releases leases without losing valid input', async () => {
  const { runtime, x, y } = await setup({ runtime: { budgetBytes: 24 } });
  const job = runtime.submitSaxpy({ x, y, a: 1, length: 2 });
  await assert.rejects(job.wait(), { code: 'BUDGET_EXCEEDED' });
  assert.equal(runtime.inspect(y).validity, 'valid');
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
});

test('uninitialized and uniform handles cannot be treated as initialized storage', async () => {
  const { runtime, y } = await setup();
  const blank = await runtime.createStorage({ byteLength: 8 });
  await assert.rejects(runtime.read(blank), { code: 'INVALID_RESULT' });
  await runtime.write(blank, bytes([1]));
  await assert.rejects(runtime.read(blank), { code: 'INVALID_RESULT' });
  const uniform = await runtime.createUniform({ byteLength: 16 });
  assert.throws(() => runtime.submitSaxpy({ x: uniform, y, a: 1, length: 1 }), { code: 'ROLE_MISMATCH' });
  runtime.destroy();
});

test('zero length is an explicit no-dispatch path, and queue budget is bounded', async () => {
  const { fake, runtime, x, y } = await setup({ runtime: { maxQueuedJobs: 1 } });
  await runtime.submitSaxpy({ x, y, a: 1, length: 0 }).wait();
  assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false);
  const z = await runtime.createStorage({ byteLength: 8 }); await runtime.write(z, bytes([1, 2]));
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 1, length: 2 });
  assert.throws(() => runtime.submitSaxpy({ x, y: z, a: 1, length: 2 }), { code: 'QUEUE_BUDGET' });
  fake.finish(); await job.wait(); runtime.destroy();
});

test('uncaptured error makes all resources unusable instead of reporting success', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 1, length: 2 });
  await turn(); fake.uncaptured();
  await assert.rejects(job.wait(), { code: 'GPU_UNCAPTURED' });
  await assert.rejects(runtime.read(y), { code: 'GPU_UNCAPTURED' });
  runtime.destroy();
});

test('input uploads are copied before queued execution, with no escaped mutable alias', async () => {
  const fake = createFakeGpu(); const runtime = await GpuRuntime.create({ gpu: fake.gpu });
  const handle = await runtime.createStorage({ byteLength: 8 });
  const input = bytes([1, 2]); const upload = runtime.write(handle, input); input.fill(0);
  await upload; assert.deepEqual([...new Float32Array((await runtime.read(handle)).buffer)], [1, 2]);
  runtime.destroy();
});

test('cancel before scheduled execution submits no work and releases leases', async () => {
  const { fake, runtime, x, y } = await setup();
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  assert.equal(job.cancel(), true);
  await assert.rejects(job.wait(), { code: 'CANCELLED' });
  assert.equal(job.snapshot().status, 'cancelled-before-submit');
  assert.equal(runtime.inspect(y).validity, 'valid');
  assert.equal(runtime.inspect(y).leases, 0);
  assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false);
  runtime.destroy();
});

test('destroy during submitted work rejects jobs and never resurrects a resource', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({ x, y, a: 2, length: 2 });
  await turn(); runtime.destroy();
  await assert.rejects(job.wait(), { code: 'DESTROYED' });
  fake.finish(); await turn();
  assert.equal(runtime.inspect(y).state, 'destroyed');
  assert.equal(runtime.snapshot().allocatedBytes, 0);
});

test('abandoned failure remains visible through runtime diagnostics', async () => {
  const { fake, runtime, x, y } = await setup();
  fake.nextScopeError = { message: 'validation failed' };
  runtime.submitSaxpy({ x, y, a: 1, length: 2 }).abandon();
  await turn();
  assert.equal(runtime.snapshot().lastFailure.code, 'GPU_VALIDATION');
  assert.equal(runtime.inspect(y).validity, 'invalid');
  runtime.destroy();
});

test('checked WGSL/reflection fixture matches the browser-importable module', async () => {
  const { readFile } = await import('node:fs/promises');
  const { SAXPY_WGSL, SAXPY_REFLECTION } = await import('../shaders/saxpy.mjs');
  assert.equal(await readFile(new URL('../shaders/saxpy.wgsl', import.meta.url), 'utf8'), SAXPY_WGSL);
  assert.deepEqual(JSON.parse(await readFile(new URL('../shaders/saxpy.reflect.json', import.meta.url), 'utf8')), SAXPY_REFLECTION);
});

function run(program, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(program, args, {stdio: ['ignore', 'pipe', 'pipe']}); const stdout = [], stderr = [];
    const timer = setTimeout(() => {child.kill(); reject(new Error('Compiler/validator timed out'));}, 30000);
    child.stdout.on('data', bytes => stdout.push(bytes)); child.stderr.on('data', bytes => stderr.push(bytes));
    child.on('error', error => {clearTimeout(timer); reject(error);});
    child.on('close', status => {clearTimeout(timer); status === 0 ? resolve(Buffer.concat(stdout).toString()) : reject(new Error(Buffer.concat(stderr).toString()));});
  });
}
let fixturePromise;
async function compilerFixtures() {
  if (fixturePromise) return fixturePromise;
  fixturePromise = (async () => {
    const dir = await mkdtemp(join(tmpdir(), 'khan-webgpu-host-'));
    try {
      const compiler = compilerPath();
      const sources = {
        saxpy: await readFile(new URL('../../examples/saxpy.kh', import.meta.url), 'utf8'),
        increment: 'kernel increment(in x Buffer<u32>,inout y Buffer<u32>){y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}',
        pair: 'kernel pair(in x Buffer<i32>,inout y Buffer<i32>,inout z Buffer<i32>){y gpu.index x gpu.index gpu.load 1i32 gpu.add.wrap gpu.store z gpu.index x gpu.index gpu.load 1i32 gpu.sub.wrap gpu.store}',
        choice: 'kernel choice(inout y Buffer<f32>,flag bool,low f32,high f32){y gpu.index low high flag select gpu.store}',
        float_temp: 'kernel float_temp(inout y Buffer<u32>){y gpu.index 0u32 1u32 0f32 1f32 < select gpu.store}',
      };
      const fixtures = {};
      for (const [name, source] of Object.entries(sources)) {
        const path = join(dir, `${name}.kh`), output = join(dir, `${name}.wgsl`); await writeFile(path, source);
        await run(compiler, ['build', path, '--target', 'webgpu-wgsl', '-o', output]);
        assert.match(await run('naga', ['--capabilities', 'none', output]), /Validation successful/);
        const code = new Uint8Array(await readFile(output)), reflection = JSON.parse(await readFile(join(dir, `${name}.reflect.json`), 'utf8'));
        const sha256 = createHash('sha256').update(code).digest('hex');
        fixtures[name] = {code, reflection, sha256, package: await loadKernelPackage(code, reflection, {sha256})};
      }
      return fixtures;
    } finally {await rm(dir, {recursive: true, force: true});}
  })();
  return fixturePromise;
}
const domain = Object.freeze({mode: 'caller-assumed-finite'});
function cpuKernelModel({reflection, buffers}) {
  // Independent arithmetic for these known sources. This does not execute WGSL.
  const count = reflection.bindings.length - 2, params = new DataView(buffers[count].bytes.buffer);
  const length = params.getUint32(0, true), name = Buffer.from(reflection.entryPoint.slice('khan_kernel_'.length), 'hex').toString();
  if (name === 'saxpy') {
    const a = params.getFloat32(reflection.parameters[0].offset, true), x = new Float32Array(buffers[0].bytes.buffer), y = new Float32Array(buffers[1].bytes.buffer);
    for (let i = 0; i < length; i++) y[i] = Math.fround(Math.fround(a * x[i]) + y[i]);
  } else if (name === 'increment') {
    const x = new Uint32Array(buffers[0].bytes.buffer), y = new Uint32Array(buffers[1].bytes.buffer);
    for (let i = 0; i < length; i++) y[i] = (x[i] + 1) >>> 0;
  } else if (name === 'pair') {
    const x = new Int32Array(buffers[0].bytes.buffer), y = new Int32Array(buffers[1].bytes.buffer), z = new Int32Array(buffers[2].bytes.buffer);
    for (let i = 0; i < length; i++) {y[i] = (x[i] + 1) | 0; z[i] = (x[i] - 1) | 0;}
  } else if (name === 'choice') {
    const y = new Float32Array(buffers[0].bytes.buffer), flag = params.getUint32(4, true) !== 0, low = params.getFloat32(8, true), high = params.getFloat32(12, true);
    for (let i = 0; i < length; i++) y[i] = flag ? high : low;
  } else if (name === 'float_temp') {
    new Uint32Array(buffers[0].bytes.buffer).fill(1, 0, length);
  } else throw new Error('No independent known-source arithmetic model');
}
async function kernelSetup(name = 'saxpy', options = {}) {
  const fixture = (await compilerFixtures())[name], fake = createFakeGpu({kernelModel: cpuKernelModel, ...options});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, kernelPackage: fixture.package, budgetBytes: 4096, ...options.runtime});
  const handles = [];
  for (const binding of fixture.reflection.bindings.slice(0, -2)) {
    const handle = await runtime.createTypedStorage({elementType: binding.elementType, length: 2}); handles.push(handle);
    const Type = {f32: Float32Array, i32: Int32Array, u32: Uint32Array}[binding.elementType];
    await runtime.write(handle, new Uint8Array(new Type(binding.access === 'read' ? [2, 3] : [4, 5]).buffer));
  }
  return {fixture, fake, runtime, handles};
}

test('actual compiler package is copied, hash-pinned and semantically bound', async () => {
  const fixture = (await compilerFixtures()).saxpy;
  const code = new Uint8Array(fixture.code), reflection = structuredClone(fixture.reflection);
  const loading = loadKernelPackage(code, reflection, {sha256: fixture.sha256}); code.fill(0); reflection.parameters[0].type = 'i32';
  const packageHandle = await loading; assert.equal(packageHandle.snapshot().sha256, fixture.sha256);
  assert.equal(packageHandle.code, undefined); assert.equal(packageHandle.reflection, undefined);
  await assert.rejects(loadKernelPackage(fixture.code, fixture.reflection), {code: 'KERNEL_DIGEST'});
  const changed = structuredClone(fixture.reflection); changed.bindings[0].elementType = 'i32';
  await assert.rejects(loadKernelPackage(fixture.code, changed, {sha256: fixture.sha256}), {code: 'KERNEL_ABI'});
  const duplicate = new Uint8Array([...fixture.code, ...new TextEncoder().encode(new TextDecoder().decode(fixture.code).split('\n').find(line => line.startsWith('// khan.abi ')) + '\n')]);
  await assert.rejects(loadKernelPackage(duplicate, fixture.reflection, {sha256: createHash('sha256').update(duplicate).digest('hex')}), {code: 'KERNEL_ABI'});
  const missing = new TextEncoder().encode(new TextDecoder().decode(fixture.code).split('\n').filter(line => !line.startsWith('// khan.abi ')).join('\n'));
  await assert.rejects(loadKernelPackage(missing, fixture.reflection, {sha256: createHash('sha256').update(missing).digest('hex')}), {code: 'KERNEL_ABI'});
});

test('compiler package host path dispatches exact1D and returns owned protocol-model outputs', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup();
  const before = runtime.snapshot().allocatedBytes;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain});
  const result = await job.wait(); assert.equal(result.status, 'completed');
  const output = result.value.outputs[0]; assert.deepEqual([...new Float32Array(output.bytes.buffer)], [8, 11]);
  output.bytes.fill(0); assert.deepEqual([...await runtime.readTyped(handles[1])], [8, 11]);
  assert.equal(runtime.snapshot().allocatedBytes, before); assert.equal(runtime.inspect(handles[1]).leases, 0);
  const dispatch = fake.calls.find(call => call.name === 'dispatchWorkgroups'); assert.deepEqual(dispatch.detail, {x: 1, y: 1, z: 1});
  assert.ok(fake.calls.some(call => call.name === 'compilerKernelCpuModel'));
  assert.equal(runtime.device, undefined); assert.equal(handles[0].buffer, undefined);
  const buffers = fake.calls.filter(call => call.name === 'createBuffer').map(call => call.detail);
  assert.ok(buffers.some(b => b.label === 'Khan fault' && b.size === 4 && b.usage === 140));
  assert.ok(buffers.some(b => b.label === 'Khan readback' && b.usage === 9)); runtime.destroy();
});

test('integer compiler packages need no float grant and preserve explicit wrapping model values', async () => {
  const {fixture, runtime, handles} = await kernelSetup('increment');
  await runtime.write(handles[0], new Uint8Array(new Uint32Array([0xffffffff, 7]).buffer));
  const result = await runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, length: 2}).wait();
  assert.deepEqual([...new Uint32Array(result.value.outputs[0].bytes.buffer)], [0, 8]);
  assert.equal(result.value.numericDomain, 'integer'); runtime.destroy();
});

test('typed resources, numeric grants, packing and live admission reject invalid kernels', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup();
  const args = {kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2};
  assert.throws(() => runtime.submitKernel(args), {code: 'NUMERIC_DOMAIN_GRANT'});
  assert.throws(() => runtime.submitKernel({...args, numericDomain: {mode: 'caller-assumed-finite', proof: true}}), {code: 'NUMERIC_DOMAIN_GRANT'});
  assert.throws(() => runtime.submitKernel({...args, bindings: [handles[0], handles[0]], numericDomain: domain}), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => runtime.submitKernel({...args, length: 3, numericDomain: domain}), {code: 'BOUNDS'});
  const raw = await runtime.createStorage({byteLength: 8}); await runtime.write(raw, bytes([1, 2]));
  assert.throws(() => runtime.submitKernel({...args, bindings: [raw, handles[1]], numericDomain: domain}), {code: 'TYPE_MISMATCH'});
  await assert.rejects(runtime.write(handles[0], bytes([Infinity, 1])), {code: 'NUMERIC_DOMAIN'});
  assert.equal(fake.calls.some(call => call.name === 'dispatchWorkgroups'), false);
  const packed = packKernelParameters(fixture.package, 2, [0.1]); assert.equal(new DataView(packed.buffer).getFloat32(4, true), Math.fround(0.1)); assert.ok(packed.slice(8).every(byte => byte === 0));
  runtime.destroy();
  const temp = await kernelSetup('float_temp');
  assert.equal(temp.fixture.reflection.numericContract.requiresFloatDomain, true);
  assert.throws(() => temp.runtime.submitKernel({kernelPackage: temp.fixture.package, bindings: temp.handles, length: 2}), {code: 'NUMERIC_DOMAIN_GRANT'}); temp.runtime.destroy();
});

test('compiler kernel bounds fault invalidates every output and never replays', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup('pair'); fake.faultLane = 1;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, length: 2});
  await assert.rejects(job.wait(), {code: 'R005', lane: 1});
  for (const handle of handles.slice(1)) {assert.equal(runtime.inspect(handle).validity, 'invalid'); await assert.rejects(runtime.read(handle), {code: 'INVALID_RESULT'});}
  assert.equal(fake.calls.filter(call => call.name === 'compilerKernelCpuModel').length, 1); runtime.destroy();
});

test('unknown compiler completion and unmap cleanup retain leases and private budgets', async () => {
  for (const mode of ['rejectCompletion', 'rejectUnmap']) {
    const {fixture, fake, runtime, handles} = await kernelSetup(); const before = runtime.snapshot().allocatedBytes; fake[mode] = true;
    const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain});
    await assert.rejects(job.wait(), {code: mode === 'rejectCompletion' ? 'COMPLETION_UNKNOWN' : 'UNMAP_FAILED'});
    assert.equal(runtime.inspect(handles[1]).state, 'quarantined'); assert.equal(runtime.inspect(handles[1]).leases, 1);
    assert.ok(runtime.snapshot().allocatedBytes > before); assert.throws(() => runtime.dispose(handles[1]), {code: 'QUARANTINED'});
    runtime.destroy(); assert.equal(runtime.snapshot().allocatedBytes, 0);
  }
});

test('compiler jobs stay rooted through pending fault map, abandonment and device loss', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup(); fake.holdMap = true;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}); job.abandon();
  await turn(); assert.equal(runtime.inspect(handles[1]).leases, 1); await assert.rejects(runtime.write(handles[1], bytes([1, 2])), {code: 'LEASE_CONFLICT'});
  fake.lose(); await assert.rejects(job.wait(), {code: 'DEVICE_LOST'}); assert.equal(runtime.inspect(handles[1]).validity, 'invalid');
  runtime.destroy(); fake.finishMap(); await turn(); assert.equal(runtime.snapshot().allocatedBytes, 0);
});

test('compiler cancellation before submit, including pipeline wait, preserves initialized outputs', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup(); fake.holdPipeline = true;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain});
  await turn(); assert.equal(job.snapshot().status, 'compiling'); assert.equal(job.cancel(), true); fake.finishPipeline();
  await assert.rejects(job.wait(), {code: 'CANCELLED'}); assert.equal(runtime.inspect(handles[1]).validity, 'valid');
  assert.equal(runtime.inspect(handles[1]).leases, 0); assert.equal(fake.calls.some(call => call.name === 'dispatchWorkgroups'), false); runtime.destroy();
});

test('zero logical typed handles and compiler work create no buffers or dispatch', async () => {
  const fixture = (await compilerFixtures()).saxpy, fake = createFakeGpu({kernelModel: cpuKernelModel}), runtime = await GpuRuntime.create({gpu: fake.gpu, kernelPackage: fixture.package});
  const x = await runtime.createTypedStorage({elementType: 'f32', length: 0}), y = await runtime.createTypedStorage({elementType: 'f32', length: 0});
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: [x, y], parameters: [2], length: 0, numericDomain: domain});
  assert.equal((await job.wait()).value.outputs[0].bytes.length, 0); assert.equal(job.cancel(), false);
  assert.equal(fake.calls.some(call => ['createBuffer', 'createShaderModule', 'dispatchWorkgroups'].includes(call.name)), false); runtime.destroy();
});

test('caller parameter hooks cannot submit after destruction or bypass existing leases', async () => {
  const {fixture, runtime, handles} = await kernelSetup();
  const parameters = [2]; Object.defineProperty(parameters, 0, {get() {runtime.destroy(); return 2;}});
  assert.throws(() => runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters, length: 2, numericDomain: domain}), {code: 'DESTROYED'});
});

test('closed compiler reflection rejects forged grants, widths, dispatch and private layouts', async () => {
  const fixture = (await compilerFixtures()).saxpy;
  const mutations = [
    r => {r.unknown = true;}, r => {r.parameterBytes = 32;}, r => {r.parameters[0].offset = 0;},
    r => {r.bindings[0].elementBytes = 8;}, r => {r.bindings[0].elementType = 'bool';},
    r => {r.bindings[2].usage = 140;}, r => {r.bindings[3].binding = 0;},
    r => {r.dispatchContract.workgroupsY = 2;}, r => {r.workgroupSize[0] = 0;},
    r => {r.requiredLimits.maxStorageBuffersPerShaderStage = 2;}, r => {r.requiredFeatures = ['subgroups'];},
    r => {r.numericContract.domainProof = 'verified';}, r => {r.numericContract.requiresFloatDomain = false;},
    r => {r.faultProtocol.initialValue = 0;}, r => {r.aliasPolicy = 'unchecked';},
  ];
  for (const mutate of mutations) {
    const reflection = structuredClone(fixture.reflection); mutate(reflection);
    await assert.rejects(loadKernelPackage(fixture.code, reflection, {sha256: fixture.sha256}), {code: 'KERNEL_SCHEMA'});
  }
  const falseTemp = (await compilerFixtures()).float_temp;
  const reflection = structuredClone(falseTemp.reflection); reflection.numericContract.requiresFloatDomain = false;
  await assert.rejects(loadKernelPackage(falseTemp.code, reflection, {sha256: falseTemp.sha256}), {code: 'KERNEL_ABI'});
});

test('kernel identifiers require strings even when malformed metadata is rebound to bytes', async () => {
  const fixture = (await compilerFixtures()).saxpy;
  const mutations = [
    r => {r.buildId = [r.buildId];}, r => {r.entryPoint = [r.entryPoint];},
    r => {r.parameters[0].name = [r.parameters[0].name];}, r => {r.bindings[0].name = [r.bindings[0].name];},
  ];
  for (const mutate of mutations) {
    const reflection = structuredClone(fixture.reflection); mutate(reflection);
    // Deliberately mutated compiler output exercises schema validation, not producer authentication.
    const code = new TextEncoder().encode(new TextDecoder().decode(fixture.code).split('\n').map(line =>
      line.startsWith('// khan.abi ') ? '// khan.abi ' + JSON.stringify({schemaVersion: 1, kind: 'khan-wgsl-abi', reflection}) : line).join('\n'));
    await assert.rejects(loadKernelPackage(code, reflection, {sha256: createHash('sha256').update(code).digest('hex')}), {code: 'KERNEL_SCHEMA'});
    await assert.rejects(loadKernelPackage(fixture.code, reflection, {sha256: fixture.sha256}), {code: 'KERNEL_SCHEMA'});
  }
});

test('compiler bool uniforms follow exact packing and source type policy', async () => {
  const {fixture, runtime, handles} = await kernelSetup('choice');
  const packed = packKernelParameters(fixture.package, 2, [false, -0, 0.1]), view = new DataView(packed.buffer);
  assert.equal(view.getUint32(4, true), 0); assert.equal(view.getUint32(8, true), 0x80000000); assert.equal(view.getFloat32(12, true), Math.fround(0.1));
  assert.throws(() => packKernelParameters(fixture.package, 2, [1, 0, 0.1]), {code: 'KERNEL_PARAMETERS'});
  await assert.rejects(runtime.createTypedStorage({elementType: 'bool', length: 2}), {code: 'TYPE_MISMATCH'});
  const result = await runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [true, -0, 0.1], length: 2, numericDomain: domain}).wait();
  assert.deepEqual([...new Float32Array(result.value.outputs[0].bytes.buffer)], [Math.fround(0.1), Math.fround(0.1)]); runtime.destroy();
});

test('actual granted device limits and private peak budget fail before computation', async () => {
  const fixture = (await compilerFixtures()).pair;
  await assert.rejects(GpuRuntime.create({gpu: createFakeGpu({grantedLimits: {maxStorageBuffersPerShaderStage: 3}}).gpu, kernelPackage: fixture.package}), {code: 'LIMIT_UNAVAILABLE'});
  const {fixture: kernel, fake, runtime, handles} = await kernelSetup('saxpy', {runtime: {budgetBytes: 40}});
  const before = runtime.snapshot().allocatedBytes;
  await assert.rejects(runtime.submitKernel({kernelPackage: kernel.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}).wait(), {code: 'BUDGET_EXCEEDED'});
  assert.equal(runtime.snapshot().allocatedBytes, before); assert.equal(runtime.inspect(handles[1]).validity, 'valid');
  assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false); runtime.destroy();
});

test('compiler shader/pipeline and postsubmit validation errors cannot yield valid results', async () => {
  for (const [flag, expected, touched] of [['failShader', 'SHADER_COMPILE_FAILED', false], ['failPipeline', 'PIPELINE_FAILED', false], ['nextScopeError', 'GPU_VALIDATION', true]]) {
    const {fixture, fake, runtime, handles} = await kernelSetup(); fake[flag] = flag === 'nextScopeError' ? {message: 'validation after compute'} : true;
    await assert.rejects(runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}).wait(), {code: expected});
    assert.equal(runtime.inspect(handles[1]).validity, touched ? 'invalid' : 'valid'); assert.equal(runtime.inspect(handles[1]).leases, 0); runtime.destroy();
  }
});

test('compiler readback failures and finite output violations invalidate all written storage', async () => {
  for (const flag of ['rejectMap', 'rejectMapAt']) {
    const {fixture, fake, runtime, handles} = await kernelSetup(); const before = runtime.snapshot().allocatedBytes;
    fake[flag] = flag === 'rejectMapAt' ? 2 : true;
    await assert.rejects(runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}).wait(), {code: 'MAP_FAILED'});
    assert.equal(runtime.inspect(handles[1]).validity, 'invalid'); assert.equal(runtime.snapshot().allocatedBytes, before); runtime.destroy();
  }
  const {fixture, runtime, handles} = await kernelSetup(); await runtime.write(handles[0], bytes([3.4028234663852886e38, 1]));
  await assert.rejects(runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}).wait(), {code: 'NUMERIC_DOMAIN'});
  assert.equal(runtime.inspect(handles[1]).validity, 'invalid'); runtime.destroy();
});

test('compiler parameter getters cannot overfill queue or acquire an incompatible second lease', async () => {
  const {fixture, runtime, handles} = await kernelSetup(); let inner;
  const parameters = [2]; Object.defineProperty(parameters, 0, {get() {
    inner = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}); return 2;
  }});
  assert.throws(() => runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters, length: 2, numericDomain: domain}), {code: 'LEASE_CONFLICT'});
  await inner.wait(); runtime.destroy();
});

test('compiler handles are device-local and zero-size metadata also has a bound', async () => {
  const a = await kernelSetup(), b = await kernelSetup();
  assert.throws(() => b.runtime.submitKernel({kernelPackage: b.fixture.package, bindings: [a.handles[0], b.handles[1]], parameters: [2], length: 2, numericDomain: domain}), {code: 'FOREIGN_HANDLE'});
  a.runtime.dispose(a.handles[0]); assert.throws(() => a.runtime.submitKernel({kernelPackage: a.fixture.package, bindings: a.handles, parameters: [2], length: 2, numericDomain: domain}), {code: 'DISPOSED'});
  a.runtime.destroy(); b.runtime.destroy();
  const fake = createFakeGpu(), runtime = await GpuRuntime.create({gpu: fake.gpu, maxResourceHandles: 1});
  const empty = await runtime.createTypedStorage({elementType: 'u32', length: 0});
  await assert.rejects(runtime.createTypedStorage({elementType: 'u32', length: 0}), {code: 'RESOURCE_BUDGET'});
  runtime.dispose(empty); await runtime.createTypedStorage({elementType: 'u32', length: 0}); runtime.destroy();
});

test('destroy during compiler fault mapping cannot resurrect resources or release a result', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup(); fake.holdMap = true;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain});
  await turn(); runtime.destroy(); await assert.rejects(job.wait(), {code: 'DESTROYED'});
  fake.finishMap(); await turn(); assert.equal(runtime.inspect(handles[1]).state, 'destroyed'); assert.equal(runtime.snapshot().allocatedBytes, 0);
  assert.ok([...fake.buffers].every(buffer => !buffer.destroyed || buffer.state === 'destroyed'));
});

test('allocator rejects physical data/aux/staging aliases before acquiring cleanup authority', async () => {
  for (const alias of ['data', 'aux']) {
    let enable = false;
    const {fixture, fake, runtime, handles} = await kernelSetup('saxpy', {bufferHook(descriptor, controller) {
      if (!enable) return;
      if (alias === 'data' && descriptor.label === 'Khan uniform') return [...controller.buffers].filter(b => b.label === 'Khan storage')[1];
      if (alias === 'aux' && descriptor.label === 'Khan readback') return [...controller.buffers].find(b => b.label === 'Khan uniform');
    }});
    const before = runtime.snapshot().allocatedBytes; enable = true;
    await assert.rejects(runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}).wait(), {code: 'ALIAS_CONFLICT'});
    enable = false;
    const data = [...fake.buffers].filter(b => b.label === 'Khan storage');
    assert.ok(data.every(b => !b.destroyed)); assert.equal(runtime.snapshot().allocatedBytes, before);
    assert.equal(runtime.inspect(handles[1]).validity, 'valid'); assert.deepEqual([...await runtime.readTyped(handles[1])], [4, 5]);
    assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false); runtime.destroy();
  }
});

test('serialized allocation requests have a bounded queue and recover after completion', async () => {
  const {fixture, fake, runtime, handles} = await kernelSetup('saxpy', {runtime: {maxQueuedJobs: 1}});
  fake.holdCompletion = true;
  const job = runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain});
  await turn(); const creating = runtime.createTypedStorage({elementType: 'u32', length: 1});
  await assert.rejects(runtime.createTypedStorage({elementType: 'u32', length: 1}), {code: 'QUEUE_BUDGET'});
  fake.finish(); await job.wait(); const created = await creating; assert.equal(runtime.inspect(created).length, 1); runtime.destroy();
});

test('explicit transpose bit upload never grants old elementwise finite-input authority', async () => {
  const {packageFor} = await import('./transpose-fixture.mjs');
  const transposePackage = await packageFor(1, 2);
  const {fixture, runtime, handles} = await kernelSetup();
  try {
    const input = new Uint8Array(8), view = new DataView(input.buffer);
    view.setUint32(0, 0x7fc01234, true); view.setUint32(4, 0x3f800000, true);
    await runtime.writeTransposeInput({transposePackage, handle: handles[0], bytes: input});
    assert.equal(runtime.inspect(handles[0]).knownFinite, false);
    assert.throws(() => runtime.submitKernel({kernelPackage: fixture.package, bindings: handles, parameters: [2], length: 2, numericDomain: domain}), {code: 'NUMERIC_DOMAIN'});
    await assert.rejects(runtime.readTyped(handles[0]), {code: 'NUMERIC_DOMAIN'});
    await runtime.write(handles[0], bytes([1, 2]));
    assert.equal(runtime.inspect(handles[0]).knownFinite, true);
  } finally {runtime.destroy();}
});
