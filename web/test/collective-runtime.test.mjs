import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {GpuRuntime} from '../runtime.mjs';
import {loadCollectivePackage, collectivePackageData} from '../collective-package.mjs';
import {COLLECTIVE_WGSL} from '../shaders/collective-u32-w64.mjs';
import {createFakeGpu} from './fake-gpu.mjs';

const bytes = values => new Uint8Array(new Uint32Array(values).buffer);
const sha = input => createHash('sha256').update(input).digest('hex');
const encode = value => new TextEncoder().encode(JSON.stringify(value) + '\n');
const turn = () => new Promise(resolve => setImmediate(resolve));
// Independent protocol fixture. This is not compiler or WGSL execution evidence.
function fixture(length) {
  return {
    schemaVersion: 1, kind: 'khan-collective-package', reflection: {
      schemaVersion: 1, kind: 'khan-wgsl-collective', profile: 'modulo-add-u32-w64-0',
      entryPoint: 'khan_collective_u32_w64', logicalLength: length, workgroupSize: [64, 1, 1], passes: 1, scratchBytes: 512,
      bindings: ['input-u32-read', 'mask-u32-read', 'aggregate-u32-read-write', 'aggregate-valid-u32-read-write', 'private-uniform-16', 'private-atomic-fault-4'],
      requiredLimits: {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxComputeWorkgroupStorageSize: 512, maxStorageBuffersPerShaderStage: 5, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 6},
      faultProtocol: {kind: 'collective-fault-min-site-0', binding: 5, initialValue: 4294967295, pass: 0, site: 0, class: 'NonCanonicalMask', key: 'logical-index', keyCount: length, completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
      numericContract: 'u32-modulo-2^32-fixed-adjacent-tree', aliasPolicy: 'all-bindings-disjoint', zeroLength: 'validate-no-dispatch-no-allocation',
    }, wgsl: COLLECTIVE_WGSL,
  };
}
async function packageFor(length) {const input = encode(fixture(length)); return loadCollectivePackage(input, {sha256: sha(input)});}
function protocolModel({buffers, groups}) {
  assert.deepEqual(groups, [1, 1, 1]);
  const length = new DataView(buffers[4].bytes.buffer).getUint32(0, true);
  const [input, mask, output, valid] = buffers.slice(0, 4).map(buffer => new Uint32Array(buffer.bytes.buffer));
  const fault = new DataView(buffers[5].bytes.buffer);
  assert.equal(fault.getUint32(0, true), 0xffffffff);
  let total = 0, any = 0, key = 0xffffffff;
  // Sequential modular arithmetic deliberately does not reproduce the shader tree.
  for (let i = 0; i < length; i++) {
    if (mask[i] > 1) key = Math.min(key, i);
    else if (mask[i] === 1) {total = (total + input[i]) >>> 0; any = 1;}
  }
  fault.setUint32(0, key, true); output.fill(total); valid.fill(any);
}
async function setup(values = [0xffffffff, 2, 99], masks = [1, 1, 0], options = {}) {
  const collectivePackage = await packageFor(values.length);
  const fake = createFakeGpu({collectiveModel: protocolModel, ...options});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, collectivePackage, budgetBytes: 4096, ...options.runtime});
  const handles = [];
  for (const data of [values, masks, values.map(() => 91), values.map(() => 92)]) {
    const handle = await runtime.createTypedStorage({elementType: 'u32', length: data.length});
    await runtime.write(handle, bytes(data)); handles.push(handle);
  }
  return {fake, runtime, handles, collectivePackage, args: {collectivePackage, bindings: handles}};
}

test('collective package owns bytes before await and exposes no mutable authority', async () => {
  const input = encode(fixture(3)), digest = sha(input), loading = loadCollectivePackage(input, {sha256: digest});
  input.fill(0); const handle = await loading;
  assert.equal(handle.snapshot().sha256, digest); assert.equal(handle.code, undefined);
  assert.equal(handle.reflection, undefined); assert.ok(Object.isFrozen(collectivePackageData(handle).reflection.faultProtocol));
  assert.throws(() => collectivePackageData({...handle}), {code: 'COLLECTIVE_PACKAGE'});
  await assert.rejects(loadCollectivePackage(encode(fixture(3))), {code: 'COLLECTIVE_DIGEST'});
  await assert.rejects(loadCollectivePackage(encode(fixture(3)), {sha256: '0'.repeat(64)}), {code: 'COLLECTIVE_DIGEST'});
});

test('package admission rejects spoofed byte lengths and typed-array impostors before materialization', async () => {
  const oversized = new Uint8Array(16385);
  Object.defineProperty(oversized, 'byteLength', {value: 1});
  await assert.rejects(loadCollectivePackage(oversized, {sha256: '0'.repeat(64)}), {code: 'COLLECTIVE_SCHEMA'});
  let iterated = false;
  const impostor = Object.create(Uint8Array.prototype);
  Object.defineProperty(impostor, 'byteLength', {value: 1});
  impostor[Symbol.iterator] = function* () {iterated = true; yield 0;};
  await assert.rejects(loadCollectivePackage(impostor, {sha256: '0'.repeat(64)}), {code: 'COLLECTIVE_SCHEMA'});
  assert.equal(iterated, false);
});

test('canonical collective package rejects UTF-8 BOM even with a matching trusted digest', async () => {
  const canonical = encode(fixture(3));
  const prefixed = new Uint8Array(canonical.length + 3);
  prefixed.set([0xef, 0xbb, 0xbf]); prefixed.set(canonical, 3);
  await assert.rejects(loadCollectivePackage(prefixed, {sha256: sha(prefixed)}), {code: 'COLLECTIVE_SCHEMA'});
});

test('closed package rejects malformed shader, schema, roles, fault keys and resource limits', async () => {
  const mutations = [
    p => {p.schemaVersion = 2;}, p => {p.extra = true;}, p => {p.reflection.extra = true;},
    p => {p.reflection.profile = 'elementwise-wgsl-0';}, p => {p.reflection.logicalLength = 65;},
    p => {p.reflection.logicalLength = -1;}, p => {p.reflection.logicalLength = 0.5;},
    p => {p.reflection.workgroupSize = [32, 1, 1];}, p => {p.reflection.passes = 2;},
    p => {p.reflection.scratchBytes = 0;}, p => {p.reflection.bindings.reverse();},
    p => {p.reflection.requiredLimits.maxStorageBuffersPerShaderStage = 4;},
    p => {p.reflection.faultProtocol.kind = 'bounds-min-lane-v0';},
    p => {p.reflection.faultProtocol.initialValue = 0;}, p => {p.reflection.faultProtocol.keyCount = 4;},
    p => {p.reflection.numericContract = 'f32';}, p => {p.wgsl += '\n';},
    p => {p.wgsl = p.wgsl.replace('atomicMin', 'atomicMax');},
  ];
  for (const mutate of mutations) {const p = fixture(3); mutate(p); const input = encode(p); await assert.rejects(loadCollectivePackage(input, {sha256: sha(input)}), {code: 'COLLECTIVE_SCHEMA'});}
  for (const input of [new Uint8Array([255]), new TextEncoder().encode('{'), new TextEncoder().encode(JSON.stringify(fixture(3)).replace('{', '{"schemaVersion":1,') + '\n')]) {
    await assert.rejects(loadCollectivePackage(input, {sha256: sha(input)}), {code: 'COLLECTIVE_SCHEMA'});
  }
});

test('one-pass protocol model returns independent exact modular results at every supported boundary', async () => {
  for (const length of [1, 3, 17, 63, 64]) {
    const values = Array.from({length}, (_, i) => i === 0 ? 0xffffffff : i + 1);
    const masks = values.map((_, i) => i % 3 === 2 ? 0 : 1);
    const {runtime, fake, handles, args} = await setup(values, masks);
    const baseline = runtime.snapshot().allocatedBytes;
    const result = (await runtime.submitCollective(args).wait()).value;
    const expected = Number(values.reduce((sum, value, i) => sum + (masks[i] ? BigInt(value) : 0n), 0n) & 0xffffffffn);
    assert.deepEqual([...new Uint32Array(result.outputs[0].bytes.buffer)], Array(length).fill(expected));
    assert.deepEqual([...new Uint32Array(result.outputs[1].bytes.buffer)], Array(length).fill(1));
    assert.equal(result.faultVerified, true); assert.equal(result.numericDomain, 'u32-modulo');
    assert.deepEqual(fake.calls.filter(c => c.name === 'dispatchWorkgroups').map(c => c.detail), [{x: 1, y: 1, z: 1}]);
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    result.outputs[0].bytes.fill(0); assert.deepEqual([...await runtime.readTyped(handles[2])], Array(length).fill(expected));
    assert.equal(runtime.inspect(handles[2]).leases, 0); runtime.destroy();
  }
});

test('invalid callers receive aggregate while an all-invalid group receives initialized neutral values', async () => {
  for (const [masks, expected, valid] of [[[1, 1, 0], 1, 1], [[0, 0, 0], 0, 0]]) {
    const {runtime, handles, args} = await setup([0xffffffff, 2, 99], masks);
    await runtime.submitCollective(args).wait();
    assert.deepEqual([...await runtime.readTyped(handles[2])], [expected, expected, expected]);
    assert.deepEqual([...await runtime.readTyped(handles[3])], [valid, valid, valid]); runtime.destroy();
  }
});

test('real protocol faults select minimum key and invalidate every output before any result readback', async () => {
  const {runtime, fake, handles, args} = await setup([9, 8, 7], [2, 1, 0xffffffff]);
  const start = fake.calls.length;
  await assert.rejects(runtime.submitCollective(args).wait(), {code: 'COLLECTIVE_FAULT', key: 0, pass: 0, site: 0, logicalIndex: 0, faultClass: 'NonCanonicalMask'});
  const calls = fake.calls.slice(start);
  assert.equal(calls.filter(c => c.name === 'mapAsync').length, 1);
  assert.ok(calls.findIndex(c => c.name === 'onSubmittedWorkDone') < calls.findIndex(c => c.name === 'mapAsync'));
  for (const handle of handles.slice(2)) {assert.equal(runtime.inspect(handle).validity, 'invalid'); await assert.rejects(runtime.readTyped(handle), {code: 'INVALID_RESULT'});}
  runtime.destroy();
});

test('zero extent performs full admission without shader, private allocation or dispatch', async () => {
  const {runtime, fake, handles, args} = await setup([], []);
  assert.throws(() => runtime.submitCollective({...args, bindings: [handles[0], handles[0], ...handles.slice(2)]}), {code: 'ALIAS_CONFLICT'});
  const wrong = await runtime.createTypedStorage({elementType: 'i32', length: 0});
  assert.throws(() => runtime.submitCollective({...args, bindings: [wrong, ...handles.slice(1)]}), {code: 'TYPE_MISMATCH'});
  assert.deepEqual((await runtime.submitCollective(args).wait()).value.outputs.map(output => output.bytes.length), [0, 0]);
  assert.equal(fake.calls.some(c => ['createBuffer', 'createShaderModule', 'dispatchWorkgroups'].includes(c.name)), false);
  runtime.destroy();
});

test('admission rejects uninitialized, alias, foreign, disposed and mismatched extent resources', async () => {
  const a = await setup(), b = await setup();
  assert.throws(() => a.runtime.submitKernel({kernelPackage: a.collectivePackage, bindings: a.handles, length: 3}), {code: 'KERNEL_PACKAGE'});
  assert.throws(() => a.runtime.submitCollective({...a.args, bindings: [a.handles[0], a.handles[0], ...a.handles.slice(2)]}), {code: 'ALIAS_CONFLICT'});
  assert.throws(() => a.runtime.submitCollective({...a.args, bindings: [b.handles[0], ...a.handles.slice(1)]}), {code: 'FOREIGN_HANDLE'});
  const uninitialized = await a.runtime.createTypedStorage({elementType: 'u32', length: 3});
  assert.throws(() => a.runtime.submitCollective({...a.args, bindings: [uninitialized, ...a.handles.slice(1)]}), {code: 'INVALID_RESULT'});
  const wrong = await a.runtime.createTypedStorage({elementType: 'u32', length: 0});
  assert.throws(() => a.runtime.submitCollective({...a.args, bindings: [wrong, ...a.handles.slice(1)]}), {code: 'BOUNDS'});
  a.runtime.dispose(a.handles[0]); assert.throws(() => a.runtime.submitCollective(a.args), {code: 'DISPOSED'});
  a.runtime.destroy(); b.runtime.destroy();
});

test('granted scratch limits and complete peak reservations fail before dispatch', async () => {
  const p = await packageFor(0);
  await assert.rejects(GpuRuntime.create({gpu: createFakeGpu({grantedLimits: {maxComputeWorkgroupStorageSize: 511}}).gpu, collectivePackage: p}), {code: 'LIMIT_UNAVAILABLE'});
  await assert.rejects(GpuRuntime.create({gpu: createFakeGpu().gpu, collectivePackage: p, kernelPackage: {}}), {code: 'INVALID_CONSTRUCTION'});
  for (const [runtimeOptions, code] of [[{budgetBytes: 48}, 'BUDGET_EXCEEDED'], [{maxResourceHandles: 8}, 'RESOURCE_BUDGET']]) {
    const {runtime, fake, args} = await setup(undefined, undefined, {runtime: runtimeOptions});
    const before = runtime.snapshot().allocatedBytes;
    await assert.rejects(runtime.submitCollective(args).wait(), {code});
    assert.equal(runtime.snapshot().allocatedBytes, before); assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false); runtime.destroy();
  }
});

test('fault protocol, compilation, submission, scope and mapping failures cannot authorize outputs', async () => {
  for (const [flag, value, code, touched] of [
    ['faultLane', 3, 'FAULT_PROTOCOL', true], ['failShader', true, 'SHADER_COMPILE_FAILED', false],
    ['failPipeline', true, 'PIPELINE_FAILED', false], ['failDispatch', true, 'GPU_OPERATION_FAILED', false],
    ['nextScopeError', {message: 'injected validation'}, 'GPU_VALIDATION', true],
    ['rejectMapAt', 1, 'MAP_FAILED', true], ['rejectMapAt', 2, 'MAP_FAILED', true], ['rejectMapAt', 3, 'MAP_FAILED', true],
  ]) {
    const {runtime, fake, handles, args} = await setup(); fake[flag] = value;
    await assert.rejects(runtime.submitCollective(args).wait(), {code});
    for (const handle of handles.slice(2)) {assert.equal(runtime.inspect(handle).validity, touched ? 'invalid' : 'valid'); assert.equal(runtime.inspect(handle).leases, 0);}
    runtime.destroy();
  }
});

test('unknown completion and unmap retain private budgets, output invalidity and all leases', async () => {
  for (const flag of ['rejectCompletion', 'rejectUnmap']) {
    const {runtime, fake, handles, args} = await setup(); const before = runtime.snapshot().allocatedBytes; fake[flag] = true;
    await assert.rejects(runtime.submitCollective(args).wait(), {code: flag === 'rejectCompletion' ? 'COMPLETION_UNKNOWN' : 'UNMAP_FAILED'});
    for (const handle of handles) {assert.equal(runtime.inspect(handle).state, 'quarantined'); assert.equal(runtime.inspect(handle).leases, 1);}
    assert.ok(runtime.snapshot().allocatedBytes > before); assert.throws(() => runtime.dispose(handles[2]), {code: 'QUARANTINED'}); runtime.destroy();
  }
});

test('leases survive abandonment and fault readback gaps; completion releases them', async () => {
  const {runtime, fake, handles, args} = await setup(); fake.holdMap = true;
  const job = runtime.submitCollective(args); job.abandon(); await turn();
  assert.equal(runtime.inspect(handles[2]).leases, 1);
  await assert.rejects(runtime.write(handles[0], bytes([1, 2, 3])), {code: 'LEASE_CONFLICT'});
  await assert.rejects(runtime.write(handles[2], bytes([1, 2, 3])), {code: 'LEASE_CONFLICT'});
  fake.finishMap(); assert.equal((await job.wait()).abandoned, true);
  assert.equal(runtime.inspect(handles[2]).leases, 0); runtime.destroy();
});

test('cancellation before submit releases leases without writing outputs', async () => {
  const {runtime, fake, handles, args} = await setup(); fake.holdPipeline = true;
  const job = runtime.submitCollective(args); await turn(); assert.equal(job.snapshot().status, 'compiling');
  assert.equal(job.cancel(), true); fake.finishPipeline(); await assert.rejects(job.wait(), {code: 'CANCELLED'});
  assert.equal(fake.calls.some(c => c.name === 'dispatchWorkgroups'), false);
  assert.equal(runtime.inspect(handles[2]).validity, 'valid'); assert.equal(runtime.inspect(handles[2]).leases, 0); runtime.destroy();
});

test('device loss during private readback never exposes outputs or recycles unresolved resources', async () => {
  const {runtime, fake, handles, args} = await setup(); fake.holdMap = true;
  const job = runtime.submitCollective(args); await turn(); fake.lose();
  await assert.rejects(job.wait(), {code: 'DEVICE_LOST'});
  assert.equal(runtime.inspect(handles[2]).validity, 'invalid');
  assert.ok(runtime.snapshot().allocatedBytes > 0); fake.finishMap(); await turn(); runtime.destroy();
});

test('caller binding getters finish before leases and lifetime are rechecked', async () => {
  const {runtime, handles, args} = await setup();
  const bindings = [...handles]; Object.defineProperty(bindings, 0, {get() {runtime.destroy(); return handles[0];}});
  assert.throws(() => runtime.submitCollective({...args, bindings}), {code: 'DESTROYED'});
});
