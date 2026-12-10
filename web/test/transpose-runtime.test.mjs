import test from 'node:test';
import assert from 'node:assert/strict';
import {GpuRuntime} from '../runtime.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {packageFor} from './transpose-fixture.mjs';
const turn = () => new Promise(resolve => setImmediate(resolve));
async function until(predicate) {
  for (let i = 0; i < 200; i++) {if (predicate()) return; await turn();}
  assert.fail('Instrumented transpose lifecycle did not reach requested boundary');
}
const pack = values => {
  const bytes = new Uint8Array(values.length * 4), view = new DataView(bytes.buffer);
  values.forEach((value, index) => view.setUint32(index * 4, value, true)); return bytes;
};
const words = bytes => Array.from({length: bytes.byteLength / 4}, (_, index) => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(index * 4, true));
const bitsFor = length => Array.from({length}, (_, index) => [0, 0x80000000, 1, 0x80000001, 0x007fffff, 0x807fffff, 0x00800000, 0x80800000, 0x7f7fffff, 0xff7fffff, 0x3f800000][index % 11]);
function oracle(values, rows, columns) {
  return Array.from({length: values.length}, (_, index) => values[(index % rows) * columns + Math.floor(index / rows)]);
}
/** Serial source-order protocol model, independent of tiled shader implementation. Not WGSL execution. */
function protocolModel({buffers, groups}) {
  const [input, output, fault, params] = buffers, view = new DataView(params.bytes.buffer);
  const rows = view.getUint32(0, true), columns = view.getUint32(4, true);
  assert.deepEqual(groups, [Math.ceil(columns / 8), Math.ceil(rows / 8), 1]);
  assert.equal(view.getUint32(8, true), 0); assert.equal(view.getUint32(12, true), 0);
  const source = new DataView(input.bytes.buffer), target = new DataView(output.bytes.buffer), faults = new DataView(fault.bytes.buffer);
  for (let index = 0; index < rows * columns; index++) {
    const bits = source.getUint32(index * 4, true);
    if ((bits & 0x7f800000) === 0x7f800000) {faults.setUint32(0, Math.min(index, faults.getUint32(0, true)), true); continue;}
    const destination = (index % columns) * rows + Math.floor(index / columns);
    target.setUint32(destination * 4, bits, true);
  }
}
async function setup(rows = 2, columns = 3, options = {}) {
  const transposePackage = await packageFor(rows, columns);
  const fake = createFakeGpu({transposeModel: protocolModel, ...options.fake});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, transposePackage, ...options.runtime});
  const input = await runtime.createTypedStorage({elementType: 'f32', length: rows * columns});
  const output = await runtime.createTypedStorage({elementType: 'f32', length: rows * columns});
  const values = bitsFor(rows * columns);
  await runtime.write(input, pack(values)); await runtime.write(output, pack(values.map(() => 0)));
  return {runtime, fake, input, output, values, transposePackage, args: {transposePackage, bindings: [input, output]}};
}

for (const [rows, columns] of [[0, 0], [0, 524280], [524280, 0], [1, 1], [1, 17], [17, 1], [8, 8], [16, 24], [2, 3], [9, 17]]) {
  test(`source-produced transpose ${rows}x${columns} preserves independent exact-bit permutation`, async () => {
    const {runtime, input, output, values, args} = await setup(rows, columns);
    const baseline = runtime.snapshot().allocatedBytes;
    const result = (await runtime.submitTranspose(args).wait()).value;
    assert.deepEqual(words(result.outputs[0].bytes), oracle(values, rows, columns));
    assert.deepEqual(words(await runtime.read(output)), oracle(values, rows, columns));
    assert.deepEqual(words(await runtime.read(input)), values);
    if (result.outputs[0].bytes.length) result.outputs[0].bytes.fill(255);
    assert.deepEqual(words(await runtime.read(output)), oracle(values, rows, columns));
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    assert.equal(runtime.inspect(output).knownFinite, true);
    assert.equal(runtime.inspect(input).leases, 0); assert.equal(runtime.inspect(output).leases, 0);
    runtime.destroy();
  });
}

test('zero handles remain virtual, consume no bytes, validate shape/type/alias and allocate no job state', async () => {
  const {runtime, fake, input, output, args} = await setup(0, 3, {runtime: {budgetBytes: 16}});
  assert.equal(runtime.snapshot().allocatedBytes, 0);
  assert.throws(() => runtime.submitTranspose({...args, bindings: [input, input]}), {code: 'ALIAS_CONFLICT'});
  const wrong = await runtime.createTypedStorage({elementType: 'u32', length: 0});
  assert.throws(() => runtime.submitTranspose({...args, bindings: [wrong, output]}), {code: 'TYPE_MISMATCH'});
  const start = fake.calls.length;
  await runtime.submitTranspose(args).wait();
  assert.equal(fake.calls.slice(start).some(call => ['createBuffer', 'createShaderModule', 'dispatchWorkgroups', 'writeBuffer', 'submit'].includes(call.name)), false);
  assert.equal(runtime.snapshot().allocatedBytes, 0); runtime.destroy();
});

test('closed family, exact typed extents, initialized output and foreign identities remain mandatory', async () => {
  const a = await setup(), b = await setup();
  assert.throws(() => a.runtime.submitTranspose({...a.args, transposePackage: {...a.transposePackage}}), {code: 'TRANSPOSE_PACKAGE'});
  assert.throws(() => a.runtime.submitCollectiveDag({collectivePackage: a.transposePackage, bindings: a.args.bindings}), {code: 'COLLECTIVE_DAG_PACKAGE'});
  assert.throws(() => a.runtime.submitKernel({kernelPackage: a.transposePackage, bindings: a.args.bindings}), {code: 'KERNEL_PACKAGE'});
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: [a.input, a.input]}), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: [b.input, a.output]}), {code: 'FOREIGN_HANDLE'});
  for (const bindings of [[a.input], [a.input, a.output, a.input], [a.input, ,]]) assert.throws(() => a.runtime.submitTranspose({...a.args, bindings}), {code: 'BINDING_COUNT'});
  const wrong = await a.runtime.createTypedStorage({elementType: 'u32', length: 6}); await a.runtime.write(wrong, pack(a.values));
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: [wrong, a.output]}), {code: 'TYPE_MISMATCH'});
  const uninitialized = await a.runtime.createTypedStorage({elementType: 'f32', length: 6});
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: [a.input, uninitialized]}), {code: 'INVALID_RESULT'});
  const short = await a.runtime.createTypedStorage({elementType: 'f32', length: 5}); await a.runtime.write(short, pack(a.values.slice(0, 5)));
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: [short, a.output]}), {code: 'BOUNDS'});
  const handles = [a.input, a.output]; Object.defineProperty(handles, 1, {get() {a.runtime.dispose(a.input); return a.output;}});
  assert.throws(() => a.runtime.submitTranspose({...a.args, bindings: handles}), {code: 'DISPOSED'});
  a.runtime.destroy(); b.runtime.destroy();
});

test('minimum nonfinite fault uses source index, not output traversal; numeric failure invalidates whole output', async () => {
  const {runtime, input, output, values, args} = await setup(2, 3);
  values[1] = 0x7f800000; values[3] = 0xffc01234;
  await assert.rejects(runtime.write(input, pack(values)), {code: 'NUMERIC_DOMAIN'});
  await runtime.writeTransposeInput({transposePackage: args.transposePackage, handle: input, bytes: pack(values)});
  assert.equal(runtime.inspect(input).knownFinite, false);
  assert.deepEqual(words(await runtime.read(input)), values);
  await assert.rejects(runtime.submitTranspose(args).wait(), {code: 'COLLECTIVE_FAULT', key: 1, logicalIndex: 1, site: 0, phase: 'transpose_input'});
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(output).knownFinite, false);
  await assert.rejects(runtime.read(output), {code: 'INVALID_RESULT'});
  assert.equal(runtime.inspect(input).leases, 0); assert.equal(runtime.inspect(output).leases, 0);
  runtime.destroy();
});
test('prototype-disguised shared input cannot cross ordinary or transpose uploads', async () => {
  const {runtime, input, values, args} = await setup(2, 3);
  try {
    const backing = new SharedArrayBuffer(values.length * 4);
    const source = new Uint8Array(backing); source.set(pack(values.map(() => 0x3f800000)));
    Object.setPrototypeOf(backing, ArrayBuffer.prototype);
    await assert.rejects(runtime.write(input, source), {code: 'INVALID_DATA'});
    await assert.rejects(runtime.writeTransposeInput({transposePackage: args.transposePackage, handle: input, bytes: source}), {code: 'INVALID_DATA'});
    assert.deepEqual(words(await runtime.read(input)), values);
  } finally {runtime.destroy();}
});


for (const key of [6, 7, 0xfffffffe]) test(`out-of-range fault ${key} is protocol failure, never invented data diagnostic`, async () => {
  const {runtime, fake, output, args} = await setup(); fake.copyFaultValue = key;
  await assert.rejects(runtime.submitTranspose(args).wait(), error => error.code === 'FAULT_PROTOCOL' && !Object.hasOwn(error, 'logicalIndex'));
  assert.equal(runtime.inspect(output).validity, 'invalid'); runtime.destroy();
});

test('full private bytes and four resource handles reserve before asynchronous compilation and through both maps', async () => {
  const {runtime, fake, input, output, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdPipeline = true;
  const job = runtime.submitTranspose(args);
  await until(() => fake.calls.some(call => call.name === 'createComputePipelineAsync'));
  assert.equal(runtime.snapshot().allocatedBytes, baseline + 4 * 6 + 24);
  assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
  assert.throws(() => runtime.dispose(output), {code: 'LEASE_CONFLICT'});
  await assert.rejects(runtime.write(input, pack(bitsFor(6))), {code: 'LEASE_CONFLICT'});
  fake.holdMap = true; fake.finishPipeline(); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  assert.equal(runtime.snapshot().allocatedBytes, baseline + 48);
  fake.finishMap(); await job.wait(); assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
});

test('byte and handle preflight rejects before queue writes, shader compilation or dispatch', async () => {
  for (const [bounds, code] of [[{budgetBytes: 95}, 'BUDGET_EXCEEDED'], [{maxResourceHandles: 5}, 'RESOURCE_BUDGET']]) {
    const {runtime, fake, args} = await setup(2, 3, {runtime: bounds}); const start = fake.calls.length;
    await assert.rejects(runtime.submitTranspose(args).wait(), {code});
    assert.equal(fake.calls.slice(start).some(call => ['createBuffer', 'createShaderModule', 'writeBuffer', 'submit'].includes(call.name)), false);
    assert.equal(runtime.snapshot().allocatedBytes, 48); runtime.destroy();
  }
});

test('granted workgroup storage stays 544 even for empty and dimensions recheck at admission', async () => {
  const transposePackage = await packageFor(0, 3);
  for (const limits of [{maxComputeWorkgroupStorageSize: 543}, {maxComputeWorkgroupSizeY: 7}]) {
    const fake = createFakeGpu({grantedLimits: limits});
    await assert.rejects(GpuRuntime.create({gpu: fake.gpu, transposePackage}), {code: 'LIMIT_UNAVAILABLE'});
  }
  const fake = createFakeGpu({transposeModel: protocolModel, grantedLimits: {maxComputeWorkgroupsPerDimension: 1}});
  const runtime = await GpuRuntime.create({gpu: fake.gpu});
  const input = await runtime.createTypedStorage({elementType: 'f32', length: 9}), output = await runtime.createTypedStorage({elementType: 'f32', length: 9});
  await runtime.write(input, pack(bitsFor(9))); await runtime.write(output, pack(bitsFor(9)));
  const widerPackage = await packageFor(1, 9);
  assert.throws(() => runtime.submitTranspose({transposePackage: widerPackage, bindings: [input, output]}), {code: 'LIMIT_UNAVAILABLE'});
  runtime.destroy();
});

for (const [flag, value, code] of [['failShader', true, 'SHADER_COMPILE_FAILED'], ['failPipeline', true, 'PIPELINE_FAILED'], ['failDispatch', true, 'GPU_OPERATION_FAILED'], ['nextScopeError', {message: 'validation failure'}, 'GPU_VALIDATION'], ['rejectMapAt', 1, 'MAP_FAILED'], ['rejectMapAt', 2, 'MAP_FAILED']]) {
  test(`known-complete ${flag}/${value} failure suppresses publication and releases safe allocations`, async () => {
    const {runtime, fake, input, output, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
    if (flag === 'nextScopeError') {
      // Arm after allocation scopes so this exercises the submitted pass scope.
      const previous = fake.holdPipeline; fake.holdPipeline = true;
      const job = runtime.submitTranspose(args); await until(() => fake.calls.some(call => call.name === 'createComputePipelineAsync'));
      fake.nextScopeError = value; fake.holdPipeline = previous; fake.finishPipeline(); await assert.rejects(job.wait(), {code});
    } else {fake[flag] = value; await assert.rejects(runtime.submitTranspose(args).wait(), {code});}
    assert.equal(runtime.inspect(output).validity, 'invalid');
    assert.equal(runtime.inspect(input).leases, 0); assert.equal(runtime.inspect(output).leases, 0);
    assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
  });
}

for (const failure of ['completion', 'write', 'unmap']) test(`${failure} uncertainty retains every lease and private budget in quarantine`, async () => {
  const {runtime, fake, input, output, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  if (failure === 'completion') fake.rejectCompletion = true;
  if (failure === 'write') fake.rejectWriteAt = fake.calls.filter(call => call.name === 'writeBuffer').length + 2;
  if (failure === 'unmap') fake.rejectUnmap = true;
  await assert.rejects(runtime.submitTranspose(args).wait(), {code: failure === 'completion' ? 'COMPLETION_UNKNOWN' : failure === 'unmap' ? 'UNMAP_FAILED' : 'GPU_OPERATION_FAILED'});
  for (const handle of [input, output]) {assert.equal(runtime.inspect(handle).state, 'quarantined'); assert.equal(runtime.inspect(handle).leases, 1);}
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.snapshot().allocatedBytes, baseline + 48);
  assert.throws(() => runtime.dispose(input), {code: 'QUARANTINED'}); runtime.destroy();
});

for (const action of ['cancel', 'abandon']) for (const boundary of ['pipeline', 'completion', 'fault-map', 'output-map']) {
  test(`${action} at ${boundary} cannot publish output and drains known work before releasing leases`, async () => {
    const {runtime, fake, input, output, args} = await setup(2, 3, {fake: {onMap(gpu, index) {if (boundary === 'output-map' && index === 2) gpu.holdMap = true;}}});
    const baseline = runtime.snapshot().allocatedBytes, start = fake.calls.length;
    if (boundary === 'pipeline') fake.holdPipeline = true;
    if (boundary === 'completion') fake.holdCompletion = true;
    if (boundary === 'fault-map') fake.holdMap = true;
    const job = runtime.submitTranspose(args);
    await until(() => boundary === 'pipeline' ? fake.calls.slice(start).some(call => call.name === 'createComputePipelineAsync') : boundary === 'completion' ? job.snapshot().status === 'submitted' : fake.calls.slice(start).filter(call => call.name === 'mapAsync').length >= (boundary === 'output-map' ? 2 : 1));
    if (action === 'cancel') assert.equal(job.cancel(), true); else job.abandon();
    assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
    fake.finishPipeline(); fake.finish(); fake.finishMap();
    await assert.rejects(job.wait(), {code: action === 'cancel' ? 'CANCELLED' : 'ABANDONED'});
    assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(output).leases, 0);
    assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
  });
}

for (const action of ['cancel', 'abandon']) test(`${action} in empty final scheduler gap suppresses authority`, async () => {
  const {runtime, input, output, args} = await setup(0, 3);
  const job = runtime.submitTranspose(args);
  queueMicrotask(() => {if (action === 'cancel') assert.equal(job.cancel(), true); else job.abandon();});
  await assert.rejects(job.wait(), {code: action === 'cancel' ? 'CANCELLED' : 'ABANDONED'});
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(input).leases, 0); runtime.destroy();
});

test('forgotten handle remains scheduler-rooted through unresolved completion', async () => {
  const {runtime, fake, input, output, values, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdCompletion = true; const start = fake.calls.length;
  runtime.submitTranspose(args);
  await until(() => fake.calls.slice(start).some(call => call.name === 'onSubmittedWorkDone'));
  assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.snapshot().allocatedBytes, baseline + 48);
  fake.finish(); await until(() => runtime.snapshot().pendingJobs === 0);
  assert.equal(runtime.inspect(output).leases, 0); assert.deepEqual(words(await runtime.read(output)), oracle(values, 2, 3)); runtime.destroy();
});

for (const event of ['lose', 'uncaptured', 'destroy']) test(`${event} while mapping cannot resurrect output or recycle uncertain resources`, async () => {
  const {runtime, fake, input, output, args} = await setup(); fake.holdMap = true;
  const job = runtime.submitTranspose(args); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  if (event === 'destroy') runtime.destroy(); else fake[event]();
  await assert.rejects(job.wait(), {code: event === 'lose' ? 'DEVICE_LOST' : event === 'uncaptured' ? 'GPU_UNCAPTURED' : 'DESTROYED'});
  await turn(); assert.equal(runtime.inspect(output).validity, 'invalid');
  // D-GPU-LOSS-LEASES: device loss voids the leases (the device completes nothing); an uncaptured error keeps them. Bytes stay allocated either way.
  if (event !== 'destroy') {assert.equal(runtime.inspect(input).leases, event === 'lose' ? 0 : 1); assert.ok(runtime.snapshot().allocatedBytes > 48);}
  fake.finishMap(); await turn(); runtime.destroy();
});

test('transpose bit upload requires real package, owned idle f32 handle and exact bounded intrinsic bytes', async () => {
  const a = await setup(), b = await setup();
  const upload = (handle, bytes, transposePackage = a.transposePackage) => a.runtime.writeTransposeInput({transposePackage, handle, bytes});
  await assert.rejects(upload(a.input, pack(a.values), {...a.transposePackage}), {code: 'TRANSPOSE_PACKAGE'});
  await assert.rejects(upload(b.input, pack(a.values)), {code: 'FOREIGN_HANDLE'});
  const wrong = await a.runtime.createTypedStorage({elementType: 'u32', length: 6});
  await assert.rejects(upload(wrong, pack(a.values)), {code: 'TYPE_MISMATCH'});
  await assert.rejects(upload(a.input, pack(a.values.slice(0, 5))), {code: 'BOUNDS'});
  const oversized = new Uint8Array(28);
  Object.defineProperty(oversized, 'byteLength', {value: 24});
  await assert.rejects(upload(a.input, oversized), {code: 'BOUNDS'});
  const shared = new Uint8Array(new SharedArrayBuffer(24));
  await assert.rejects(upload(a.input, shared), {code: 'INVALID_DATA'});
  await assert.rejects(upload(a.input, new Proxy(pack(a.values), {})), {code: 'INVALID_DATA'});
  class Derived extends Uint8Array {}
  await assert.rejects(upload(a.input, new Derived(pack(a.values))), {code: 'INVALID_DATA'});
  const safe = pack(a.values);
  Object.defineProperties(safe, {byteLength: {get() {throw new Error('caller extent');}}, buffer: {get() {throw new Error('caller storage');}}, constructor: {get() {throw new Error('caller constructor');}}});
  await upload(a.input, safe);
  assert.deepEqual(words(await a.runtime.read(a.input)), a.values);
  assert.equal(a.runtime.inspect(a.input).knownFinite, true);
  a.fake.holdCompletion = true;
  const job = a.runtime.submitTranspose(a.args);
  await assert.rejects(upload(a.input, pack(a.values)), {code: 'LEASE_CONFLICT'});
  a.fake.finish(); await job.wait(); a.runtime.destroy(); b.runtime.destroy();
});

test('physical allocator reuse never transfers cleanup authority for public or private storage', async () => {
  let reused;
  const a = await setup(2, 3, {fake: {bufferHook() {return reused;}}});
  reused = [...a.fake.buffers][0];
  await assert.rejects(a.runtime.createTypedStorage({elementType: 'f32', length: 6}), {code: 'ALIAS_CONFLICT'});
  const destroyedBefore = reused.destroyed;
  await assert.rejects(a.runtime.submitTranspose(a.args).wait(), {code: 'ALIAS_CONFLICT'});
  assert.equal(reused.destroyed, destroyedBefore);
  assert.equal(a.runtime.inspect(a.input).validity, 'valid');
  assert.equal(a.runtime.inspect(a.output).validity, 'invalid');
  a.runtime.destroy();
});

test('recorded cancellation never submits; empty handles remain individually quota-bound', async () => {
  const {runtime, fake, output, args} = await setup(); const start = fake.calls.length;
  const job = runtime.submitTranspose(args); assert.equal(job.cancel(), true);
  await assert.rejects(job.wait(), {code: 'CANCELLED'});
  assert.equal(runtime.inspect(output).validity, 'invalid');
  assert.equal(fake.calls.slice(start).some(call => ['writeBuffer', 'submit', 'createBuffer'].includes(call.name)), false);
  runtime.destroy();
  const empty = await setup(0, 3, {runtime: {maxResourceHandles: 2}});
  await assert.rejects(empty.runtime.createTypedStorage({elementType: 'f32', length: 0}), {code: 'RESOURCE_BUDGET'});
  empty.runtime.destroy();
});
