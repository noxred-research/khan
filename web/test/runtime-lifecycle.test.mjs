import test from 'node:test';
import assert from 'node:assert/strict';
import {GpuRuntime} from '../runtime.mjs';
import {createFakeGpu} from './fake-gpu.mjs';

// Wipe, role initialization, pool checkout/reuse, adapter consumption and recovery (P010-T04) on the instrumented fake.
// Real-device versions run in qualification/run-webgpu-runtime.mjs. The fake's clear/copy semantics are protocol models,
// not evidence about GPU memory; the real-browser runs read the cleared bytes back from the device.
const bytes = values => new Uint8Array(new Uint32Array(values).buffer);
const turn = () => new Promise(resolve => setImmediate(resolve));
const none = (fake, name) => fake.calls.every(call => call.name !== name);
async function make(options = {}) {
  const fake = createFakeGpu(options);
  const runtime = await GpuRuntime.create({gpu: fake.gpu, budgetBytes: 1 << 20, ...options.runtime});
  return {fake, runtime};
}

test('a new resource is uninitialized, and wipe makes it valid zeros with GPU completion proven', async () => {
  const {fake, runtime} = await make();
  const handle = await runtime.createStorage({byteLength: 16});
  assert.equal(runtime.inspect(handle).validity, 'uninitialized');
  await assert.rejects(runtime.read(handle), {code: 'INVALID_RESULT'});
  await runtime.write(handle, bytes([7, 8, 9, 10]));
  assert.deepEqual([...new Uint32Array((await runtime.read(handle)).buffer)], [7, 8, 9, 10]);
  const completions = fake.calls.filter(call => call.name === 'onSubmittedWorkDone').length;
  await runtime.wipe(handle);
  assert.ok(fake.calls.filter(call => call.name === 'onSubmittedWorkDone').length > completions, 'wipe waits for completion');
  assert.ok(fake.calls.some(call => call.name === 'clearBuffer'));
  assert.equal(runtime.inspect(handle).validity, 'valid');
  assert.deepEqual([...new Uint32Array((await runtime.read(handle)).buffer)], [0, 0, 0, 0]);
  const uniform = await runtime.createUniform({byteLength: 16});
  await runtime.wipe(uniform);
  assert.equal(runtime.inspect(uniform).validity, 'valid');
  const empty = await runtime.createTypedStorage({elementType: 'f32', length: 0});
  await runtime.wipe(empty);
  await assert.rejects(runtime.wipe({kind: 'KhanGpuResource'}), {code: 'FOREIGN_HANDLE'});
  runtime.destroy();
});

test('wipe is refused while GPU work holds the resource and while the resource is not available', async () => {
  const {fake, runtime} = await make();
  const x = await runtime.createStorage({byteLength: 8}), y = await runtime.createStorage({byteLength: 8});
  await runtime.write(x, new Uint8Array(new Float32Array([1, 2]).buffer)); await runtime.write(y, new Uint8Array(new Float32Array([3, 4]).buffer));
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({x, y, a: 2, length: 2});
  await turn();
  await assert.rejects(runtime.wipe(y), {code: 'LEASE_CONFLICT'});
  await assert.rejects(runtime.wipe(x), {code: 'LEASE_CONFLICT'});
  fake.finish();
  await job.wait();
  runtime.dispose(x);
  await assert.rejects(runtime.wipe(x), {code: 'DISPOSED'});
  runtime.destroy();
  await assert.rejects(runtime.wipe(y), {code: 'DESTROYED'});
});

test('a failed wipe quarantines the resource: it is neither valid nor reusable', async () => {
  const {fake, runtime} = await make();
  const handle = await runtime.createStorage({byteLength: 16});
  await runtime.write(handle, bytes([1, 2, 3, 4]));
  fake.rejectCompletion = true;
  await assert.rejects(runtime.wipe(handle), {code: 'COMPLETION_UNKNOWN'});
  fake.rejectCompletion = false;
  assert.equal(runtime.inspect(handle).state, 'quarantined');
  assert.equal(runtime.inspect(handle).validity, 'invalid');
  await assert.rejects(runtime.read(handle), {code: 'QUARANTINED'});
  runtime.destroy();
});

test('pool rows are handed out zeroed, reused only after a proven release, and destroyed when unproven', async () => {
  const {fake, runtime} = await make();
  const pool = runtime.createPool({byteLength: 16, capacity: 2});
  const a = await pool.checkout();
  assert.deepEqual([...new Uint32Array((await runtime.read(a)).buffer)], [0, 0, 0, 0], 'a fresh row is explicitly zeroed');
  await runtime.write(a, bytes([0xdeadbeef, 1, 2, 3]));
  const b = await pool.checkout();
  await assert.rejects(pool.checkout(), {code: 'POOL_EXHAUSTED'});
  await pool.release(a);
  assert.deepEqual(pool.snapshot().rows.map(row => row.state), ['free', 'leased']);
  const again = await pool.checkout();
  assert.equal(again, a, 'the freed row is reused');
  assert.deepEqual([...new Uint32Array((await runtime.read(again)).buffer)], [0, 0, 0, 0], 'no data of the previous lease survives');
  await assert.rejects(pool.release({kind: 'KhanGpuResource'}), {code: 'POOL_FOREIGN'});
  await assert.rejects(pool.release(await runtime.createStorage({byteLength: 16})), {code: 'POOL_FOREIGN'});
  // Unproven completion: the row is destroyed, never reused, and its capacity slot is free again.
  fake.rejectCompletion = true;
  await assert.rejects(pool.release(b), {code: 'COMPLETION_UNKNOWN'});
  fake.rejectCompletion = false;
  assert.deepEqual(pool.snapshot().rows.map(row => row.state), ['leased', 'destroyed']);
  assert.equal(runtime.inspect(b).state, 'quarantined');
  const c = await pool.checkout();
  assert.notEqual(c, b); assert.notEqual(c, again);
  pool.discard(c);
  assert.deepEqual(pool.snapshot().rows.map(row => row.state), ['leased', 'destroyed', 'destroyed']);
  assert.throws(() => pool.discard(c), {code: 'POOL_FOREIGN'});
  runtime.destroy();
});

test('a leased pool row with GPU work in flight cannot be released or reused', async () => {
  const {fake, runtime} = await make();
  const pool = runtime.createPool({byteLength: 8, capacity: 2});
  const x = await pool.checkout(), y = await pool.checkout();
  await runtime.write(x, new Uint8Array(new Float32Array([1, 2]).buffer)); await runtime.write(y, new Uint8Array(new Float32Array([3, 4]).buffer));
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({x, y, a: 1, length: 2});
  await turn();
  await assert.rejects(pool.release(y), {code: 'LEASE_CONFLICT'});
  assert.deepEqual(pool.snapshot().rows.map(row => row.state), ['leased', 'leased'], 'the row stays leased while its work runs');
  assert.throws(() => pool.discard(y), {code: 'LEASE_CONFLICT'});
  await assert.rejects(pool.checkout(), {code: 'POOL_EXHAUSTED'});
  fake.finish();
  await job.wait();
  await pool.release(y); await pool.release(x);
  assert.deepEqual(pool.snapshot().rows.map(row => row.state), ['free', 'free']);
  runtime.destroy();
});

test('a pool of a lost runtime hands out nothing and destroys the row it tried to take', async () => {
  const {runtime, fake} = await make({lostAtRequest: true});
  await turn();
  const pool = (() => { try { return runtime.createPool({byteLength: 8}); } catch (error) { return error; } })();
  assert.equal(pool.code, 'DEVICE_LOST');
  assert.ok(none(fake, 'createBuffer'));
});

test('an adapter produces at most one device, and an expired adapter is a typed failure', async () => {
  const fake = createFakeGpu();
  const first = await GpuRuntime.create({gpu: fake.gpu});
  first.destroy();
  await assert.rejects(GpuRuntime.create({gpu: fake.gpu}), {code: 'ADAPTER_CONSUMED'});
  assert.equal(fake.calls.filter(call => call.name === 'requestDevice').length, 1, 'the consumed adapter is refused before requestDevice');
  const expired = createFakeGpu({rejectDevice: true});
  await assert.rejects(GpuRuntime.create({gpu: expired.gpu}), {code: 'DEVICE_REQUEST_FAILED'});
  const none_ = createFakeGpu({noAdapter: true});
  await assert.rejects(GpuRuntime.create({gpu: none_.gpu}), {code: 'ADAPTER_UNAVAILABLE'});
});

test('recovery restarts at requestAdapter, continues the generation counter and orphans every old handle', async () => {
  const lostFake = createFakeGpu({lostAtRequest: true});
  const lost = await GpuRuntime.create({gpu: lostFake.gpu, budgetBytes: 4096});
  await turn();
  assert.equal(lost.snapshot().state, 'lost');
  const oldGeneration = lost.snapshot().generation;
  const active = await GpuRuntime.create({gpu: createFakeGpu().gpu});
  await assert.rejects(GpuRuntime.recover({previous: active, gpu: createFakeGpu().gpu}), {code: 'NOT_LOST'});
  active.destroy();
  await assert.rejects(GpuRuntime.recover({previous: {}, gpu: createFakeGpu().gpu}), {code: 'RECOVER_PREVIOUS'});
  // The lost runtime's adapter cannot be used again.
  await assert.rejects(GpuRuntime.recover({previous: lost, gpu: lostFake.gpu}), {code: 'ADAPTER_CONSUMED'});
  const next = createFakeGpu();
  const recovered = await GpuRuntime.recover({previous: lost, gpu: next.gpu, budgetBytes: 4096});
  assert.equal(recovered.snapshot().state, 'active');
  assert.equal(recovered.snapshot().generation, oldGeneration + 1);
  assert.equal(recovered.deviceReport().recoveredFromGeneration, oldGeneration);
  assert.equal(next.calls.filter(call => call.name === 'requestAdapter').length, 1);
  const handle = await recovered.createStorage({byteLength: 16});
  assert.equal(recovered.inspect(handle).generation, oldGeneration + 1);
  await assert.rejects(lost.read(handle), {code: 'DEVICE_LOST'});
  const stale = await GpuRuntime.create({gpu: createFakeGpu().gpu});
  const staleHandle = await stale.createStorage({byteLength: 16});
  await assert.rejects(recovered.write(staleHandle, new Uint8Array(16)), {code: 'FOREIGN_HANDLE'}, 'a handle of another runtime or generation is never accepted');
  recovered.destroy(); stale.destroy();
});

test('a device lost while GPU work holds resources voids the leases and destroying the runtime then returns every buffer (P012-T04)', async () => {
  const {fake, runtime} = await make();
  const x = await runtime.createStorage({byteLength: 8}), y = await runtime.createStorage({byteLength: 8});
  await runtime.write(x, new Uint8Array(new Float32Array([1, 2]).buffer)); await runtime.write(y, new Uint8Array(new Float32Array([3, 4]).buffer));
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({x, y, a: 2, length: 2});
  await turn();
  assert.equal(runtime.inspect(x).leases, 1, 'the in-flight job holds a lease');
  fake.lose();
  await assert.rejects(job.wait(), {code: 'DEVICE_LOST'});
  await turn();
  assert.equal(runtime.snapshot().state, 'lost');
  assert.equal(runtime.inspect(x).state, 'lost');
  assert.equal(runtime.inspect(x).leases, 0, 'a lost device completes nothing: the lease is void');
  assert.equal(runtime.inspect(y).leases, 0);
  runtime.destroy();
  assert.equal(runtime.snapshot().allocatedBytes, 0, 'destroying the lost runtime returns every accounted byte');
  assert.equal([...fake.buffers].filter(buffer => !buffer.destroyed).length, 0, 'every buffer the runtime created was destroyed');
});

test('a faulted runtime keeps its leases: its device work is unknown, not gone', async () => {
  const {fake, runtime} = await make();
  const x = await runtime.createStorage({byteLength: 8}), y = await runtime.createStorage({byteLength: 8});
  await runtime.write(x, new Uint8Array(new Float32Array([1, 2]).buffer)); await runtime.write(y, new Uint8Array(new Float32Array([3, 4]).buffer));
  fake.holdCompletion = true;
  const job = runtime.submitSaxpy({x, y, a: 2, length: 2});
  await turn();
  fake.uncaptured();
  await job.wait().catch(() => {});
  await turn();
  assert.equal(runtime.snapshot().state, 'faulted');
  assert.equal(runtime.inspect(x).state, 'quarantined');
  assert.equal(runtime.inspect(x).leases, 1, 'the unknown device work still holds its lease');
  runtime.destroy();
  assert.equal(runtime.snapshot().allocatedBytes, 0);
});
