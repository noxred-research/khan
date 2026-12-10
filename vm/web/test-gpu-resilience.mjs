import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {resolve} from 'node:path';
import {createFakeGpu} from '../../web/test/fake-gpu.mjs';
import {GpuRuntime} from '../../web/runtime.mjs';
import {loadGpuVmPackage} from './gpu-package.mjs';
import {createGpuVmSession} from './gpu-host.mjs';
import {ledgerSummary, recordingGpu} from './gpu-resilience-lib.mjs';
import {LOSS_CYCLES_PSS_BUDGET_KB, pssRow, summarise} from './gpu-resilience-run.mjs';

// Device-free checks of the P012-T04 harness: the recording ledger (with seeded leaks it must see), the injected out-of-memory report, the declared
// PSS budget verdict, and the production host's memory-pressure and device-loss behavior on the instrumented fake device (creation only: the fake
// executes no WGSL; real-device execution is in gpu-resilience-run.mjs). The fake's buffers are protocol models, not evidence about GPU memory.
const root = resolve(process.env.KHAN_GPU_VM_CORPUS ?? 'khan/vm/target/gpu-vm');
const manifest = JSON.parse(await readFile(resolve(root, 'gpu-corpus.json'), 'utf8'));
const entry = manifest.cases.find(value => value.name === 'fuel-resume'), info = entry.packages[0];
const vmPackage = await loadGpuVmPackage(new Uint8Array(await readFile(resolve(root, info.artifact))), {sha256: info.sha256});
const options = runtime => ({vmPackage, runtime, ...structuredClone(entry.options)});
const turn = () => new Promise(resolve => setImmediate(resolve));
/** The fake has no mapped-at-creation buffers; the VM program buffer is one, so a minimal mapped model is supplied for it. */
const mappedBuffers = descriptor => descriptor.mappedAtCreation ? (() => {
  const store = new ArrayBuffer(descriptor.size);
  return {...descriptor, destroyed: false, state: 'mapped', getMappedRange: () => store, unmap() { this.state = 'unmapped'; }, destroy() { this.destroyed = true; this.state = 'destroyed'; }};
})() : undefined;
async function make({gpuOptions = {}, runtimeOptions = {}, hooks = {}} = {}) {
  const fake = createFakeGpu({bufferHook: (descriptor, instance) => { const buffer = mappedBuffers(descriptor); if (buffer) instance.buffers.add(buffer); return buffer; }, ...gpuOptions});
  const recorder = recordingGpu(fake.gpu, hooks);
  const runtime = await GpuRuntime.create({gpu: recorder.gpu, vmPackage, budgetBytes: 1 << 20, ...runtimeOptions});
  return {fake, recorder, runtime};
}

test('the ledger sees a buffer that was created and never destroyed, counts a double destroy, and clears when the buffer is destroyed', async () => {
  const fake = createFakeGpu(), recorder = recordingGpu(fake.gpu);
  const adapter = await recorder.gpu.requestAdapter(), device = await adapter.requestDevice();
  const a = device.createBuffer({label: 'a', size: 16, usage: 4}), b = device.createBuffer({label: 'b', size: 32, usage: 4});
  assert.deepEqual(ledgerSummary(recorder.ledger), {devices: 1, buffersCreated: 2, buffersDestroyed: 0, doubleDestroyed: 0, leakedBuffers: 2, leakedBytes: 48, bytesCreated: 48});
  a.destroy();
  assert.equal(ledgerSummary(recorder.ledger).leakedBytes, 32);
  b.destroy(); b.destroy();
  const summary = ledgerSummary(recorder.ledger);
  assert.equal(summary.leakedBuffers, 0);
  assert.equal(summary.doubleDestroyed, 1);
  assert.equal(fake.calls.filter(call => call.name === 'destroyBuffer').length, 3, 'the wrapper forwards every destroy to the real buffer');
});

test('an out-of-memory report is injected only for the armed out-of-memory scope, once, and the real scopes stay balanced', async () => {
  const hooks = {oom: {armed: false, fired: 0}};
  const fake = createFakeGpu(), recorder = recordingGpu(fake.gpu, hooks);
  const device = await (await recorder.gpu.requestAdapter()).requestDevice();
  const scoped = async () => { device.pushErrorScope('out-of-memory'); device.pushErrorScope('validation'); return [await device.popErrorScope(), await device.popErrorScope()]; };
  assert.deepEqual(await scoped(), [null, null], 'nothing is reported while the hook is disarmed');
  hooks.oom.armed = true;
  const [validation, memory] = await scoped();
  assert.equal(validation, null, 'the validation scope is untouched');
  assert.match(memory.message, /injected GPUOutOfMemoryError/);
  assert.deepEqual(hooks.oom, {armed: false, fired: 1});
  assert.deepEqual(await scoped(), [null, null]);
  assert.deepEqual(recorder.ledger.scopes, [], 'every pushed scope was popped');
  assert.equal(fake.calls.filter(call => call.name === 'pushErrorScope').length, fake.calls.filter(call => call.name === 'popErrorScope').length);
});

test('afterRequestDevice runs on the real device before the runtime sees it, and the lost promise is forwarded', async () => {
  const {runtime, fake} = await make({hooks: {afterRequestDevice: device => device.destroy()}});
  await turn();
  assert.equal(runtime.snapshot().state, 'lost');
  assert.equal(fake.calls.filter(call => call.name === 'destroyDevice').length, 1);
});

test('allocation pressure: the budget refuses typed, leaves the accounted bytes unchanged, earlier sessions survive, disposal frees room and every byte returns', async () => {
  const probe = await make(), one = await createGpuVmSession(options(probe.runtime)), perSession = probe.runtime.snapshot().allocatedBytes;
  one.dispose(); probe.runtime.destroy();
  const {runtime, recorder} = await make({runtimeOptions: {budgetBytes: Math.floor(perSession * 3.5)}});
  const sessions = []; let refusal;
  for (let i = 0; i < 16 && !refusal; i++) {
    const before = runtime.snapshot().allocatedBytes;
    try { sessions.push(await createGpuVmSession(options(runtime))); }
    catch (error) { refusal = error; assert.equal(runtime.snapshot().allocatedBytes, before, 'the refused creation changed nothing'); }
  }
  assert.equal(refusal?.code, 'BUDGET_EXCEEDED');
  assert.equal(sessions.length, 3);
  assert.ok(sessions.every(session => session.inspect().state === 'Ready'));
  sessions.shift().dispose();
  sessions.push(await createGpuVmSession(options(runtime)));
  sessions.forEach(session => session.dispose());
  assert.equal(runtime.snapshot().allocatedBytes, 0);
  runtime.destroy();
  assert.equal(ledgerSummary(recorder.ledger).leakedBuffers, 0);
});

test('handle pressure and burst pressure are refused with their own typed codes', async () => {
  const handles = await make({runtimeOptions: {maxResourceHandles: 18}});
  const kept = [await createGpuVmSession(options(handles.runtime)), await createGpuVmSession(options(handles.runtime))];
  await assert.rejects(createGpuVmSession(options(handles.runtime)), {code: 'RESOURCE_BUDGET'});
  kept.forEach(session => session.dispose()); handles.runtime.destroy();
  const burst = await make({runtimeOptions: {maxQueuedJobs: 2}});
  const attempts = await Promise.allSettled(Array.from({length: 6}, () => createGpuVmSession(options(burst.runtime))));
  const refused = attempts.filter(attempt => attempt.status === 'rejected');
  assert.ok(refused.length >= 1 && refused.every(attempt => attempt.reason.code === 'QUEUE_BUDGET'));
  attempts.filter(attempt => attempt.status === 'fulfilled').forEach(attempt => attempt.value.dispose());
  assert.equal(burst.runtime.snapshot().allocatedBytes, 0);
  burst.runtime.destroy();
  assert.equal(ledgerSummary(burst.recorder.ledger).leakedBuffers, 0);
});

test('an injected out-of-memory report refuses the creation typed, releases every buffer of the attempt and leaves the runtime usable', async () => {
  const hooks = {oom: {armed: false, fired: 0}};
  const {runtime, recorder} = await make({hooks});
  hooks.oom.armed = true;
  await assert.rejects(createGpuVmSession(options(runtime)), {code: 'GPU_VALIDATION'});
  assert.equal(hooks.oom.fired, 1);
  assert.equal(runtime.snapshot().allocatedBytes, 0);
  assert.ok(recorder.ledger.buffers.length > 0 && recorder.ledger.buffers.every(buffer => buffer.destroyed > 0), 'every buffer of the refused attempt was destroyed');
  const next = await createGpuVmSession(options(runtime));
  next.dispose(); runtime.destroy();
  assert.equal(ledgerSummary(recorder.ledger).leakedBuffers, 0);
});

test('device loss: creation on a lost device is DEVICE_LOST with no buffer, a session of a lost runtime refuses every operation and disposes cleanly, recovery continues the generation', async () => {
  const {runtime, fake, recorder} = await make();
  const session = await createGpuVmSession(options(runtime));
  fake.lose(); await turn();
  assert.equal(runtime.snapshot().state, 'lost');
  for (const operation of [() => session.run(), () => session.snapshot(), () => session.observation()]) assert.throws(operation, {code: 'VM_GENERATION'});
  session.dispose();
  assert.equal(runtime.snapshot().allocatedBytes, 0);
  assert.equal(ledgerSummary(recorder.ledger).leakedBuffers, 0);
  const createdBefore = recorder.ledger.buffers.length;
  await assert.rejects(createGpuVmSession(options(runtime)), {code: 'DEVICE_LOST'});
  assert.equal(recorder.ledger.buffers.length, createdBefore, 'no buffer was created on a lost device');
  const lostGeneration = runtime.snapshot().generation;
  const fresh = createFakeGpu({bufferHook: (descriptor, instance) => { const buffer = mappedBuffers(descriptor); if (buffer) instance.buffers.add(buffer); return buffer; }});
  const recovered = await GpuRuntime.recover({previous: runtime, gpu: recordingGpu(fresh.gpu).gpu, vmPackage});
  assert.equal(recovered.snapshot().generation, lostGeneration + 1);
  (await createGpuVmSession(options(recovered))).dispose();
  recovered.destroy(); runtime.destroy();
});

test('the declared PSS budget verdict follows from the two loop samples and is unmeasured without them', () => {
  const sample = pss_kb => ({pss_kb, processes: 4});
  assert.equal(pssRow({'loops-begin': sample(1000), 'loops-end': sample(1000 + LOSS_CYCLES_PSS_BUDGET_KB)}).verdict, 'within-budget');
  assert.equal(pssRow({'loops-begin': sample(1000), 'loops-end': sample(1001 + LOSS_CYCLES_PSS_BUDGET_KB)}).verdict, 'over-budget');
  assert.equal(pssRow({'loops-begin': sample(5000), 'loops-end': sample(1000)}).verdict, 'within-budget', 'a decrease is within the maximum');
  assert.equal(pssRow({'loops-begin': sample(1000)}).verdict, 'unmeasured');
  assert.equal(pssRow({'loops-begin': {pss_kb: 0, processes: 0}, 'loops-end': sample(5)}).verdict, 'unmeasured');
  const table = summarise([{family: 'a', id: 'x', form: 'switch', status: 'passed'}, {family: 'a', id: 'x', form: 'switch', status: 'failed'}]);
  assert.deepEqual(table['a/x/switch'], {passed: 1, failed: 1});
});
