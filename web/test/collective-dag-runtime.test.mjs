import test from 'node:test';
import assert from 'node:assert/strict';
import {GpuRuntime} from '../runtime.mjs';
import {collectiveDagPackageData} from '../collective-dag-package.mjs';
import {createFakeGpu} from './fake-gpu.mjs';
import {packageFor} from './collective-dag-fixture.mjs';

const turn = () => new Promise(resolve => setImmediate(resolve));
async function until(predicate) {
  for (let i = 0; i < 200; i++) {if (predicate()) return; await turn();}
  assert.fail('Instrumented lifecycle did not reach its requested boundary');
}
const bytes = values => {
  const result = new Uint8Array(values.length * 4), view = new DataView(result.buffer);
  values.forEach((value, i) => view.setUint32(i * 4, value, true)); return result;
};
const words = value => Array.from(new Uint32Array(value.buffer, value.byteOffset, value.byteLength / 4));
const valuesFor = length => Array.from({length}, (_, i) => [0xffffffff, 2, 0x80000001, 0, 63, 0xfffffffe, 7][i % 7]);
function oracle(operation, values) {
  let sum = 0n;
  const prefix = values.map(value => {const before = Number(sum & 0xffffffffn); sum += BigInt(value); return before;});
  return operation === 'reduce' ? [Number(sum & 0xffffffffn)] : prefix;
}
/** Independent serial protocol model. Not WGSL execution or GPU qualification. */
function protocolModel({entryPoint, buffers, groups}) {
  if (entryPoint === 'khan_dag_fill') {new DataView(buffers[0].bytes.buffer).setUint32(0, 0, true); return;}
  const input = new Uint32Array(buffers[0].bytes.buffer), output = new Uint32Array(buffers[1].bytes.buffer);
  const scan = entryPoint === 'khan_dag_scan';
  const length = new DataView(buffers[scan ? 3 : 2].bytes.buffer).getUint32(0, true);
  if (entryPoint === 'khan_dag_offset') {
    for (let i = 0; i < length; i++) output[i] = (output[i] + input[Math.floor(i / 64)]) >>> 0;
    return;
  }
  const totals = scan ? new Uint32Array(buffers[2].bytes.buffer) : null;
  for (let group = 0; group < groups[0]; group++) {
    let sum = 0;
    for (let i = group * 64; i < Math.min(length, (group + 1) * 64); i++) {
      if (entryPoint !== 'khan_dag_reduce') output[i] = sum;
      sum = (sum + input[i]) >>> 0;
    }
    if (entryPoint === 'khan_dag_reduce') output[group] = sum;
    else if (totals) totals[group] = sum;
  }
}
async function setup(operation = 'scan', length = 65, options = {}) {
  const collectivePackage = await packageFor(operation, length);
  const fake = createFakeGpu({collectiveDagModel: protocolModel, ...options.fake});
  const runtime = await GpuRuntime.create({gpu: fake.gpu, collectiveDagPackage: collectivePackage, budgetBytes: 16 * 1024 * 1024, ...options.runtime});
  const inputValues = valuesFor(length), outputLength = operation === 'reduce' ? 1 : length;
  const input = await runtime.createTypedStorage({elementType: 'u32', length});
  const output = await runtime.createTypedStorage({elementType: 'u32', length: outputLength});
  await runtime.write(input, bytes(inputValues)); await runtime.write(output, bytes(Array(outputLength).fill(91)));
  return {runtime, fake, input, output, inputValues, collectivePackage, args: {collectivePackage, bindings: [input, output]}};
}

for (const operation of ['reduce', 'scan']) for (const length of [0, 1, 63, 64, 65, 4095, 4096, 4097, 262145]) {
  test(`actual compiler ${operation}/${length} plan preserves public shape and independent modular oracle`, async () => {
    const {runtime, input, output, inputValues, args} = await setup(operation, length, {fake: {limits: {maxBufferSize: 16 * 1024 * 1024, maxStorageBufferBindingSize: 16 * 1024 * 1024}}});
    const baseline = runtime.snapshot().allocatedBytes;
    const result = (await runtime.submitCollectiveDag(args).wait()).value;
    assert.deepEqual(words(result.outputs[0].bytes), oracle(operation, inputValues));
    assert.deepEqual([...await runtime.readTyped(output)], oracle(operation, inputValues));
    assert.deepEqual([...await runtime.readTyped(input)], inputValues);
    assert.equal(runtime.inspect(input).leases, 0); assert.equal(runtime.inspect(output).leases, 0);
    assert.equal(runtime.snapshot().allocatedBytes, baseline); assert.equal(runtime.snapshot().pendingJobs, 0);
    runtime.destroy();
  });
}

test('empty scan validates exact descriptors but creates no compute state', async () => {
  const {runtime, fake, input, output, args} = await setup('scan', 0);
  assert.throws(() => runtime.submitCollectiveDag({...args, bindings: [input, input]}), {code: 'ALIAS_CONFLICT'});
  const wrong = await runtime.createTypedStorage({elementType: 'i32', length: 0});
  assert.throws(() => runtime.submitCollectiveDag({...args, bindings: [wrong, output]}), {code: 'TYPE_MISMATCH'});
  const start = fake.calls.length;
  assert.deepEqual(words((await runtime.submitCollectiveDag(args).wait()).value.outputs[0].bytes), []);
  assert.equal(fake.calls.slice(start).some(call => ['createBuffer', 'createShaderModule', 'dispatchWorkgroups'].includes(call.name)), false);
  runtime.destroy();
});

test('closed family and exact roles reject lookalikes, extra mask, wrong shape and foreign handles', async () => {
  const a = await setup(), b = await setup();
  assert.throws(() => a.runtime.submitCollective({collectivePackage: a.collectivePackage, bindings: a.args.bindings}), {code: 'COLLECTIVE_PACKAGE'});
  assert.throws(() => a.runtime.submitKernel({kernelPackage: a.collectivePackage, bindings: a.args.bindings, length: 65}), {code: 'KERNEL_PACKAGE'});
  assert.throws(() => a.runtime.submitCollectiveDag({...a.args, collectivePackage: {...a.collectivePackage}}), {code: 'COLLECTIVE_DAG_PACKAGE'});
  assert.throws(() => a.runtime.submitCollectiveDag({...a.args, bindings: [a.input, a.output, a.input]}), {code: 'BINDING_COUNT'});
  assert.throws(() => a.runtime.submitCollectiveDag({...a.args, bindings: [b.input, a.output]}), {code: 'FOREIGN_HANDLE'});
  const short = await a.runtime.createTypedStorage({elementType: 'u32', length: 64}); await a.runtime.write(short, bytes(valuesFor(64)));
  assert.throws(() => a.runtime.submitCollectiveDag({...a.args, bindings: [short, a.output]}), {code: 'BOUNDS'});
  const uninitialized = await a.runtime.createTypedStorage({elementType: 'u32', length: 65});
  assert.throws(() => a.runtime.submitCollectiveDag({...a.args, bindings: [uninitialized, a.output]}), {code: 'INVALID_RESULT'});
  a.runtime.destroy(); b.runtime.destroy();
});

test('whole-job private bytes and handles stay reserved through first fault-readback gap', async () => {
  const {runtime, fake, input, output, collectivePackage, args} = await setup();
  const reflection = collectiveDagPackageData(collectivePackage).reflection, baseline = runtime.snapshot().allocatedBytes;
  fake.holdMap = true;
  const job = runtime.submitCollectiveDag(args); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  assert.equal(runtime.snapshot().allocatedBytes, baseline + reflection.privateBytes);
  assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
  await assert.rejects(runtime.write(input, bytes(valuesFor(65))), {code: 'LEASE_CONFLICT'});
  assert.throws(() => runtime.dispose(output), {code: 'LEASE_CONFLICT'});
  fake.finishMap(); await job.wait();
  assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
});

test('complete peak preflight rejects bytes and handles before device writes or dispatch', async () => {
  for (const [runtimeOptions, code] of [[{budgetBytes: 600}, 'BUDGET_EXCEEDED'], [{maxResourceHandles: 5}, 'RESOURCE_BUDGET'], [{maxKernelPackages: 2}, 'KERNEL_BUDGET']]) {
    const {runtime, fake, args} = await setup('scan', 65, {runtime: runtimeOptions});
    const baseline = runtime.snapshot().allocatedBytes, start = fake.calls.length;
    await assert.rejects(runtime.submitCollectiveDag(args).wait(), {code});
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    assert.equal(fake.calls.slice(start).some(call => ['writeBuffer', 'submit', 'dispatchWorkgroups'].includes(call.name)), false);
    runtime.destroy();
  }
});

test('lower granted one-dimensional limits admit 64 and reject 65 before submission', async () => {
  for (const operation of ['reduce', 'scan']) {
    const admitted = await setup(operation, 64, {fake: {grantedLimits: {maxComputeWorkgroupsPerDimension: 1}}});
    assert.deepEqual(words((await admitted.runtime.submitCollectiveDag(admitted.args).wait()).value.outputs[0].bytes), oracle(operation, admitted.inputValues));
    admitted.runtime.destroy();
    const rejected = await setup(operation, 65, {fake: {grantedLimits: {maxComputeWorkgroupsPerDimension: 1}}});
    const start = rejected.fake.calls.length;
    assert.throws(() => rejected.runtime.submitCollectiveDag(rejected.args), {code: 'LIMIT_UNAVAILABLE'});
    assert.equal(rejected.fake.calls.slice(start).some(call => ['createBuffer', 'writeBuffer', 'submit'].includes(call.name)), false);
    assert.equal(rejected.runtime.inspect(rejected.output).validity, 'valid');
    rejected.runtime.destroy();
  }
});

test('sentinel corruption and readback failures suppress descendants and invalidate output', async () => {
  for (const [flag, value, code] of [['copyFaultValue', 0, 'FAULT_PROTOCOL'], ['rejectMapAt', 1, 'MAP_FAILED'], ['rejectMapAt', 2, 'MAP_FAILED']]) {
    const {runtime, fake, input, output, args} = await setup('scan', 4097);
    const baseline = runtime.snapshot().allocatedBytes; fake[flag] = value;
    await assert.rejects(runtime.submitCollectiveDag(args).wait(), {code});
    assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(input).leases, 0);
    assert.equal(runtime.inspect(output).leases, 0); assert.equal(runtime.snapshot().allocatedBytes, baseline);
    const executed = fake.calls.filter(call => call.name === 'createComputePipelineAsync').map(call => call.detail.compute.entryPoint);
    assert.equal(executed.includes('khan_dag_offset'), false);
    runtime.destroy();
  }
});

test('later compilation, encoding and error-scope failures release only known-complete work', async () => {
  for (const [flag, value, code] of [['failShader', true, 'SHADER_COMPILE_FAILED'], ['failPipeline', true, 'PIPELINE_FAILED'], ['failDispatch', true, 'GPU_OPERATION_FAILED'], ['nextScopeError', {message: 'later validation failure'}, 'GPU_VALIDATION']]) {
    const {runtime, fake, input, output, args} = await setup('scan', 65, {fake: {onMap(fake, index) {if (index === 1) fake[flag] = value;}}});
    const baseline = runtime.snapshot().allocatedBytes;
    await assert.rejects(runtime.submitCollectiveDag(args).wait(), {code});
    assert.equal(runtime.inspect(output).validity, 'invalid');
    assert.equal(runtime.inspect(input).leases, 0); assert.equal(runtime.inspect(output).leases, 0);
    assert.equal(runtime.snapshot().allocatedBytes, baseline);
    assert.equal(fake.calls.some(call => call.name === 'createComputePipelineAsync' && call.detail.compute.entryPoint === 'khan_dag_offset'), false);
    runtime.destroy();
  }
});

test('a completed pass never authorizes cleanup after later unknown completion or queue write', async () => {
  for (const failure of ['completion', 'write']) {
    let armed = false, completed = 0;
    const hooks = {
      onCompletion(fake) {if (armed && ++completed === 2 && failure === 'completion') fake.rejectCompletion = true;},
      onSubmit(fake) {if (armed && completed === 0 && failure === 'write') fake.rejectWriteAt = fake.calls.filter(call => call.name === 'writeBuffer').length + 2;},
    };
    const {runtime, fake, input, output, args} = await setup('scan', 4097, {fake: hooks});
    const baseline = runtime.snapshot().allocatedBytes; armed = true;
    const job = runtime.submitCollectiveDag(args);
    await assert.rejects(job.wait(), {code: failure === 'completion' ? 'COMPLETION_UNKNOWN' : 'GPU_OPERATION_FAILED'});
    assert.equal(job.snapshot().completionKnown, false);
    for (const handle of [input, output]) {assert.equal(runtime.inspect(handle).state, 'quarantined'); assert.equal(runtime.inspect(handle).leases, 1);}
    assert.ok(runtime.snapshot().allocatedBytes > baseline); assert.equal(runtime.inspect(output).validity, 'invalid');
    assert.equal(fake.calls.some(call => call.name === 'createComputePipelineAsync' && call.detail.compute.entryPoint === 'khan_dag_offset'), false);
    runtime.destroy();
  }
});

test('unknown readback cleanup quarantines all retained resources and budgets', async () => {
  const {runtime, fake, input, output, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  fake.rejectUnmap = true;
  await assert.rejects(runtime.submitCollectiveDag(args).wait(), {code: 'UNMAP_FAILED'});
  assert.ok(runtime.snapshot().allocatedBytes > baseline);
  for (const handle of [input, output]) {assert.equal(runtime.inspect(handle).state, 'quarantined'); assert.equal(runtime.inspect(handle).leases, 1);}
  assert.equal(runtime.inspect(output).validity, 'invalid'); runtime.destroy();
});

test('cancel between passes drains current fault gate then suppresses descendants and releases safe leases', async () => {
  const {runtime, fake, input, output, args} = await setup('scan', 4097); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdMap = true;
  const job = runtime.submitCollectiveDag(args); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  assert.equal(job.cancel(), true); assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
  fake.finishMap(); await assert.rejects(job.wait(), {code: 'CANCELLED'});
  assert.equal(job.snapshot().status, 'cancelled-after-submit'); assert.equal(runtime.inspect(output).validity, 'invalid');
  assert.equal(runtime.inspect(output).leases, 0); assert.equal(runtime.snapshot().allocatedBytes, baseline);
  assert.equal(fake.calls.some(call => call.name === 'createComputePipelineAsync' && call.detail.compute.entryPoint === 'khan_dag_scan_top'), false);
  runtime.destroy();
});

test('cancel during unresolved completion keeps leases until the current pass drains', async () => {
  const {runtime, fake, input, output, args} = await setup('scan', 4097); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdCompletion = true;
  const job = runtime.submitCollectiveDag(args); await until(() => job.snapshot().status === 'submitted');
  assert.equal(job.cancel(), true); assert.equal(job.snapshot().completionKnown, false);
  assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
  assert.ok(runtime.snapshot().allocatedBytes > baseline);
  fake.finish(); await assert.rejects(job.wait(), {code: 'CANCELLED'});
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(output).leases, 0);
  assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
});

test('abandon drains owned work but publishes no output authority', async () => {
  const {runtime, fake, input, output, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdMap = true;
  const job = runtime.submitCollectiveDag(args); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  job.abandon(); assert.equal(runtime.inspect(input).leases, 1); fake.finishMap();
  await assert.rejects(job.wait(), {code: 'ABANDONED'});
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(output).leases, 0);
  assert.equal(runtime.snapshot().allocatedBytes, baseline); runtime.destroy();
});

for (const action of ['cancel', 'abandon']) test(`${action} in final scheduler gap cannot publish empty-scan authority`, async () => {
  const {runtime, input, output, args} = await setup('scan', 0);
  try {
    const job = runtime.submitCollectiveDag(args);
    let accepted;
    queueMicrotask(() => {accepted = action === 'cancel' ? job.cancel() : job.abandon();});
    await assert.rejects(job.wait(), {code: action === 'cancel' ? 'CANCELLED' : 'ABANDONED'});
    if (action === 'cancel') assert.equal(accepted, true);
    assert.equal(runtime.inspect(output).validity, 'invalid');
    assert.equal(runtime.inspect(input).leases, 0);
    assert.equal(runtime.inspect(output).leases, 0);
    assert.equal(runtime.snapshot().pendingJobs, 0);
  } finally {runtime.destroy();}
});

test('forgotten handle does not release work, leases or peak before scheduler drains', async () => {
  const {runtime, fake, input, output, inputValues, args} = await setup(); const baseline = runtime.snapshot().allocatedBytes;
  const start = fake.calls.length; fake.holdCompletion = true;
  runtime.submitCollectiveDag(args);
  await until(() => fake.calls.slice(start).some(call => call.name === 'onSubmittedWorkDone'));
  assert.equal(runtime.inspect(input).leases, 1); assert.equal(runtime.inspect(output).leases, 1);
  assert.ok(runtime.snapshot().allocatedBytes > baseline);
  fake.finish(); await until(() => runtime.snapshot().pendingJobs === 0);
  assert.equal(runtime.inspect(output).leases, 0); assert.equal(runtime.snapshot().allocatedBytes, baseline);
  assert.deepEqual([...await runtime.readTyped(output)], oracle('scan', inputValues)); runtime.destroy();
});

test('device loss during a fault readback never admits descendants or recycles unresolved resources', async () => {
  const {runtime, fake, input, output, args} = await setup('scan', 4097); const baseline = runtime.snapshot().allocatedBytes;
  fake.holdMap = true;
  const job = runtime.submitCollectiveDag(args); await until(() => fake.calls.some(call => call.name === 'mapAsync'));
  fake.lose(); await assert.rejects(job.wait(), {code: 'DEVICE_LOST'}); await turn();
  // D-GPU-LOSS-LEASES: a lost device completes nothing, so its leases are void; the bytes stay allocated and unrecycled.
  assert.equal(runtime.inspect(output).validity, 'invalid'); assert.equal(runtime.inspect(input).state, 'lost'); assert.equal(runtime.inspect(input).leases, 0);
  assert.ok(runtime.snapshot().allocatedBytes > baseline);
  assert.equal(fake.calls.some(call => call.name === 'createComputePipelineAsync' && call.detail.compute.entryPoint === 'khan_dag_offset'), false);
  fake.finishMap(); await turn(); runtime.destroy();
});
