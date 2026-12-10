// GPU VM device-loss and memory-pressure scenarios (P012-T04). Everything here runs in a page with a real WebGPU adapter and drives the
// production host (createGpuVmSession on a GpuRuntime) and the P010 runtime recovery (GpuRuntime.recover); nothing here qualifies an adapter.
// The device is wrapped by a recording proxy so every GPUBuffer the runtime creates is accounted for: a buffer that was created and never
// destroyed by the runtime's own disposal path is a leak, whatever the engine later reclaims on its own.
import {GpuRuntime} from '../../web/runtime.mjs';
import {createGpuVmSession} from './gpu-host.mjs';
import {firstDifference, loadCasePackage} from './gpu-qualification-lib.mjs';

export {GpuRuntime};
export const LOSS_ALLOWED_CODES = Object.freeze(['DEVICE_LOST', 'VM_GENERATION', 'VM_FAILED', 'GPU_VALIDATION', 'GPU_ERROR_SCOPE', 'CANCELLED', 'DESTROYED']);
export const LOSS_DELAYS_MS = Object.freeze([0, 3, 8, 15, 30, 60, 120, 250]);
const turn = () => new Promise(resolve => setTimeout(resolve, 0));
/** Settles a promise or a thunk; a synchronous throw of the thunk is a rejection like any other (the host refuses some calls before returning a promise). */
const settle = work => (typeof work === 'function' ? (async () => work())() : work).then(value => ({value}), error => ({error}));
const code = error => (typeof error?.code === 'string' ? error.code : null);

/**
 * A recording wrapper around a GPU. `ledger.buffers` has one entry per createBuffer with the number of destroy() calls it received; `hooks`:
 * `afterRequestDevice(device)` (e.g. destroy it at once) and `oom` (`{armed, fired}`), which makes the next popErrorScope of an `out-of-memory`
 * scope report an injected out-of-memory error. The injection is at the WebGPU API boundary and is labelled as such in every row that uses it.
 */
export function recordingGpu(gpu, hooks = {}, ledger = {devices: [], buffers: [], scopes: []}) {
  const wrapDevice = device => {
    ledger.devices.push(device);
    return new Proxy(device, {
      get(target, key) {
        const value = Reflect.get(target, key);
        if (typeof value !== 'function') return value;
        if (key === 'createBuffer') {
          return (...args) => {
            const buffer = value.apply(target, args);
            const entry = {label: args[0].label ?? '', size: args[0].size, destroyed: 0, device: ledger.devices.indexOf(device)};
            ledger.buffers.push(entry);
            const destroy = buffer.destroy.bind(buffer);
            buffer.destroy = () => { entry.destroyed += 1; return destroy(); };
            return buffer;
          };
        }
        if (key === 'pushErrorScope') return filter => { ledger.scopes.push(filter); return value.call(target, filter); };
        if (key === 'popErrorScope') {
          return () => {
            const filter = ledger.scopes.pop(), real = value.call(target);
            if (filter === 'out-of-memory' && hooks.oom?.armed) { hooks.oom.armed = false; hooks.oom.fired += 1; return real.then(() => ({message: 'injected GPUOutOfMemoryError (resilience harness, not a real device allocation failure)'})); }
            return real;
          };
        }
        return value.bind(target);
      },
    });
  };
  const wrapAdapter = adapter => new Proxy(adapter, {
    get(target, key) {
      if (key === 'requestDevice') return async descriptor => { const device = await target.requestDevice(descriptor); hooks.afterRequestDevice?.(device); return wrapDevice(device); };
      const value = Reflect.get(target, key);
      return typeof value === 'function' ? value.bind(target) : value;
    },
  });
  return {gpu: {requestAdapter: async options => { const adapter = await gpu.requestAdapter(options); return adapter ? wrapAdapter(adapter) : adapter; }}, ledger, hooks};
}

/** Buffers created through `ledger` that never saw a destroy(), with their byte total. Created and destroyed counts are returned for the receipt. */
export function ledgerSummary(ledger) {
  const leaked = ledger.buffers.filter(entry => entry.destroyed === 0);
  return {devices: ledger.devices.length, buffersCreated: ledger.buffers.length, buffersDestroyed: ledger.buffers.filter(entry => entry.destroyed > 0).length, doubleDestroyed: ledger.buffers.filter(entry => entry.destroyed > 1).length,
    leakedBuffers: leaked.length, leakedBytes: leaked.reduce((sum, entry) => sum + entry.size, 0), bytesCreated: ledger.buffers.reduce((sum, entry) => sum + entry.size, 0)};
}

async function waitFor(predicate, ms = 5000) {
  const started = performance.now();
  while (!predicate()) { if (performance.now() - started > ms) return false; await turn(); }
  return true;
}
const lost = runtime => runtime.snapshot().state === 'lost';
const sessionOptions = (c, vmPackage, runtime) => ({vmPackage, runtime, ...structuredClone(c.options)});

/** Runs `session` through the case's recorded refills and compares every observation with the native CPU oracle. */
export async function replayAgainstOracle(session, c) {
  let result = await session.run();
  const first = firstDifference(result.observation, c.cpu[0]);
  if (first) throw new Error(`step 0 differs from the CPU oracle at ${first.path}: got ${first.got} want ${first.want}`);
  for (const [index, refill] of c.refills.entries()) {
    result = await session.resume(result.continuation, refill);
    const diff = firstDifference(result.observation, c.cpu[index + 1]);
    if (diff) throw new Error(`step ${index + 1} differs from the CPU oracle at ${diff.path}: got ${diff.got} want ${diff.want}`);
  }
  return result.observation.status;
}

function row(family, id, form, caseName, detail = {}) { return {family, id, form, case: caseName, status: 'failed', detail}; }
/**
 * Every scenario has a stall bound: a promise that never settles is a retained failure of that row, never a hung page. The bound restarts each
 * time a runtime is created or recovered, so it limits how long one device, one pipeline compilation or one recovery may take and not how many
 * of them a scenario cycles through (mid-dispatch loss creates 8 runtimes, the recovery loop 26 devices; on a software adapter one select-chain
 * pipeline compilation takes 15 to 30 s, so a whole-scenario bound of the same 120 s failed rows that were making steady progress).
 */
export const SCENARIO_STALL_MS = 120_000;
let scenarioProgress = () => {};
async function guarded(target, body) {
  const started = performance.now();
  let timer, expire;
  const timeout = new Promise((_, reject) => { expire = reject; });
  const arm = () => { clearTimeout(timer); timer = setTimeout(() => expire(Object.assign(new Error(`scenario made no progress within ${SCENARIO_STALL_MS} ms`), {code: 'SCENARIO_TIMEOUT'})), SCENARIO_STALL_MS); };
  arm(); scenarioProgress = arm;
  try { await Promise.race([body(target.detail), timeout]); if (target.status === 'failed' && target.detail.violations?.length === 0) target.status = 'passed'; }
  catch (error) { target.detail.error = String(error?.stack ?? error).slice(0, 500); target.detail.code = code(error); }
  finally { clearTimeout(timer); scenarioProgress = () => {}; }
  target.detail.elapsedMs = Math.round(performance.now() - started);
  return target;
}
const verdict = (detail, violations) => { detail.violations = violations.filter(Boolean); };

/** A fresh recording runtime for one scenario; `release()` destroys it and returns the final ledger summary. */
async function scenarioRuntime(gpu, vmPackage, hooks = {}, options = {}) {
  const recorder = recordingGpu(gpu, hooks);
  const runtime = await GpuRuntime.create({gpu: recorder.gpu, vmPackage, maxKernelPackages: 128, ...options});
  scenarioProgress();
  return {recorder, runtime};
}
async function recoverRuntime(previous, gpu, vmPackage, hooks = {}, options = {}) {
  const recorder = recordingGpu(gpu, hooks);
  const runtime = await GpuRuntime.recover({previous, gpu: recorder.gpu, vmPackage, maxKernelPackages: 128, ...options});
  scenarioProgress();
  return {recorder, runtime};
}

/**
 * The post-loss contract of a session on a lost runtime: every operation is refused with a typed code, nothing is replayed, the runtime
 * reports `lost`, and disposal returns every byte (runtime accounting and recording ledger).
 */
async function postLossChecks(session, runtime, recorder, ticket) {
  const refusals = {};
  const attempts = {run: () => session.run(), snapshot: async () => session.snapshot(), observation: async () => session.observation(), cancel: async () => session.cancel(), abandon: async () => session.abandon(), ...(ticket ? {resume: () => session.resume(ticket, 0)} : {})};
  for (const [name, action] of Object.entries(attempts)) refusals[name] = code((await settle((async () => action())())).error) ?? 'accepted';
  const inspected = session.inspect();
  const disposal = await settle(() => session.dispose());
  const after = runtime.snapshot();
  return {disposal: disposal.error ? {code: code(disposal.error) ?? 'untyped', message: String(disposal.error?.message).slice(0, 160), runtimeState: after.state, quarantinedResources: after.quarantinedResources} : 'ok', refusals, inspected: {state: inspected.state, runtimeState: inspected.runtime.state, busy: inspected.busy}, afterDispose: {allocatedBytes: after.allocatedBytes, pendingJobs: after.pendingJobs, quarantinedResources: after.quarantinedResources}, ledger: ledgerSummary(recorder.ledger)};
}

/** Loss at creation: the device is destroyed inside requestDevice, so the runtime exists but is lost before any resource. */
async function lossAtCreation(gpu, c, vmPackage, form) {
  return guarded(row('device-loss', 'loss-at-creation-then-recovery', form, c.name), async detail => {
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage, {afterRequestDevice: device => device.destroy()});
    const noticed = await waitFor(() => lost(runtime));
    const attempt = await settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
    const lostSnapshot = runtime.snapshot();
    if (attempt.value) attempt.value.dispose();
    const recovered = await recoverRuntime(runtime, gpu, vmPackage);
    runtime.destroy();
    const status = await replayWithSession(c, vmPackage, recovered.runtime);
    const recoveredGeneration = recovered.runtime.snapshot().generation;
    recovered.runtime.destroy();
    Object.assign(detail, {lossNoticed: noticed, creationCode: code(attempt.error) ?? 'accepted', lostGeneration: lostSnapshot.generation, recoveredGeneration, recoveredStatus: status, ledgerLost: ledgerSummary(recorder.ledger), ledgerRecovered: ledgerSummary(recovered.recorder.ledger)});
    verdict(detail, [!noticed && 'loss was not observed within 5 s', attempt.value && 'a session was created on a lost device', !attempt.value && code(attempt.error) !== 'DEVICE_LOST' && `creation on a lost device failed with ${code(attempt.error)} not DEVICE_LOST`,
      detail.ledgerLost.buffersCreated !== 0 && 'buffers were created on an already lost device', recoveredGeneration !== lostSnapshot.generation + 1 && 'recovery did not continue the generation counter by exactly one',
      detail.ledgerRecovered.leakedBuffers !== 0 && 'recovered runtime leaked buffers']);
  });
}
async function replayWithSession(c, vmPackage, runtime) {
  const session = await createGpuVmSession(sessionOptions(c, vmPackage, runtime));
  try { return await replayAgainstOracle(session, c); } finally { session.dispose(); }
}

/** Loss between two quanta, with a live continuation ticket: refusal of every operation, no leak, recovery from scratch, ticket cannot cross runtimes. */
async function lossBetweenQuanta(gpu, c, vmPackage, form) {
  return guarded(row('device-loss', 'loss-between-quanta-then-recovery', form, c.name), async detail => {
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage);
    const session = await createGpuVmSession(sessionOptions(c, vmPackage, runtime));
    const first = await session.run();
    const firstDiff = firstDifference(first.observation, c.cpu[0]);
    const generationBefore = runtime.snapshot().generation, liveBytes = runtime.snapshot().allocatedBytes;
    recorder.ledger.devices[0].destroy();
    const noticed = await waitFor(() => lost(runtime));
    const checks = await postLossChecks(session, runtime, recorder, first.continuation);
    const lostSnapshot = runtime.snapshot();
    const recovered = await recoverRuntime(runtime, gpu, vmPackage);
    runtime.destroy();
    const fresh = await createGpuVmSession(sessionOptions(c, vmPackage, recovered.runtime));
    const foreignTicket = code((await settle((async () => fresh.resume(first.continuation, 0))())).error) ?? 'accepted';
    fresh.dispose();
    const status = await replayWithSession(c, vmPackage, recovered.runtime);
    const recoveredGeneration = recovered.runtime.snapshot().generation;
    recovered.runtime.destroy();
    Object.assign(detail, {firstQuantumStatus: first.observation.status, hadContinuation: first.continuation !== null, generationBefore, lostGeneration: lostSnapshot.generation, recoveredGeneration, liveBytesBeforeLoss: liveBytes, ...checks, foreignTicket, recoveredStatus: status,
      ledgerRecovered: ledgerSummary(recovered.recorder.ledger)});
    const refused = Object.entries(checks.refusals).filter(([name, outcome]) => !['cancel', 'abandon'].includes(name) && outcome !== 'VM_GENERATION');
    verdict(detail, [firstDiff && `first quantum differs from the CPU oracle at ${firstDiff.path}`, !noticed && 'loss was not observed within 5 s', first.continuation === null && 'the case has no continuation to lose', refused.length > 0 && `operations not refused with VM_GENERATION: ${JSON.stringify(refused)}`,
      checks.inspected.runtimeState !== 'lost' && 'the session does not report the lost runtime', checks.afterDispose.allocatedBytes !== 0 && 'runtime still accounts bytes after the session was disposed', checks.afterDispose.pendingJobs !== 0 && 'pending jobs remain',
      checks.ledger.leakedBuffers !== 0 && `${checks.ledger.leakedBuffers} buffers were never destroyed`, foreignTicket !== 'VM_CONTINUATION' && `a ticket of the lost runtime was ${foreignTicket} by the recovered one`,
      recoveredGeneration !== lostSnapshot.generation + 1 && 'recovery did not continue the generation counter by exactly one', detail.ledgerRecovered.leakedBuffers !== 0 && 'recovered runtime leaked buffers']);
  });
}

/** Loss while a quantum is in flight, repeated: either a typed failure or a result that equals the oracle; never a wrong success, never a hang. */
async function lossMidDispatch(gpu, c, vmPackage, form, iterations) {
  return guarded(row('device-loss', 'loss-mid-dispatch-then-recovery', form, c.name, {iterations}), async detail => {
    const outcomes = {}, problems = [], ledgers = [], byDelay = [];
    for (let i = 0; i < iterations; i++) {
      const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage);
      const session = await createGpuVmSession(sessionOptions(c, vmPackage, runtime));
      const pending = session.run();
      // Destroying after a growing delay puts the loss before submission, during pipeline creation, during execution and after completion.
      const delayMs = LOSS_DELAYS_MS[i % LOSS_DELAYS_MS.length];
      if (delayMs > 0) await new Promise(resolve => setTimeout(resolve, delayMs));
      recorder.ledger.devices[0].destroy();
      const timeout = new Promise(resolve => setTimeout(() => resolve({hang: true}), 10_000));
      const outcome = await Promise.race([settle(pending), timeout]);
      let kind;
      if (outcome.hang) { kind = 'hang'; problems.push(`iteration ${i}: the quantum neither completed nor failed within 10 s`); }
      else if (outcome.error) {
        kind = `rejected:${code(outcome.error) ?? 'untyped'}`;
        if (!LOSS_ALLOWED_CODES.includes(code(outcome.error))) problems.push(`iteration ${i}: rejection ${code(outcome.error) ?? outcome.error?.message} is not a typed loss code`);
        if (session.inspect().state !== 'Failed' && session.inspect().state !== 'Disposed') problems.push(`iteration ${i}: session state ${session.inspect().state} after a failed quantum`);
      } else {
        kind = 'completed-before-loss';
        const diff = firstDifference(outcome.value.observation, c.cpu[0]);
        if (diff) problems.push(`iteration ${i}: a quantum that reported success differs from the CPU oracle at ${diff.path}`);
      }
      outcomes[kind] = (outcomes[kind] ?? 0) + 1; byDelay.push(`${delayMs}ms:${kind}`);
      await waitFor(() => lost(runtime));
      const checks = await postLossChecks(session, runtime, recorder, null);
      if (checks.afterDispose.allocatedBytes !== 0) problems.push(`iteration ${i}: ${checks.afterDispose.allocatedBytes} bytes still accounted after disposal (dispose: ${JSON.stringify(checks.disposal)}, delay ${delayMs} ms, quantum ${kind})`);
      if (checks.ledger.leakedBuffers !== 0) problems.push(`iteration ${i}: ${checks.ledger.leakedBuffers} buffers never destroyed`);
      if (Object.entries(checks.refusals).some(([name, outcomeCode]) => ['run', 'snapshot', 'observation'].includes(name) && outcomeCode !== 'VM_GENERATION')) problems.push(`iteration ${i}: post-loss operations not refused with VM_GENERATION ${JSON.stringify(checks.refusals)}`);
      ledgers.push(checks.ledger);
      if (i === iterations - 1) {
        const recovered = await recoverRuntime(runtime, gpu, vmPackage);
        runtime.destroy();
        const status = await replayWithSession(c, vmPackage, recovered.runtime);
        recovered.runtime.destroy();
        detail.recoveredStatus = status; detail.ledgerRecovered = ledgerSummary(recovered.recorder.ledger);
        if (detail.ledgerRecovered.leakedBuffers !== 0) problems.push('recovered runtime leaked buffers');
      } else runtime.destroy();
    }
    Object.assign(detail, {outcomes, byDelay, buffersCreatedTotal: ledgers.reduce((sum, ledger) => sum + ledger.buffersCreated, 0), buffersLeakedTotal: ledgers.reduce((sum, ledger) => sum + ledger.leakedBuffers, 0)});
    verdict(detail, problems);
  });
}

/** Loss while the session's resources are being created: typed refusal or a usable session, and either way no stray buffer. */
async function lossDuringCreation(gpu, c, vmPackage, form, iterations) {
  return guarded(row('device-loss', 'loss-during-session-creation', form, c.name, {iterations}), async detail => {
    const outcomes = {}, problems = [], heldUntilDestroy = [];
    let created = 0, leaked = 0;
    for (let i = 0; i < iterations; i++) {
      const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage);
      const creation = settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
      recorder.ledger.devices[0].destroy();
      const outcome = await Promise.race([creation, new Promise(resolve => setTimeout(() => resolve({hang: true}), 10_000))]);
      let kind;
      if (outcome.hang) { kind = 'hang'; problems.push(`iteration ${i}: creation neither finished nor failed within 10 s`); }
      else if (outcome.error) { kind = `rejected:${code(outcome.error) ?? 'untyped'}`; if (!LOSS_ALLOWED_CODES.includes(code(outcome.error))) problems.push(`iteration ${i}: rejection ${code(outcome.error) ?? outcome.error?.message} is not a typed loss code`); }
      else { kind = 'created-before-loss'; outcome.value.dispose(); }
      outcomes[kind] = (outcomes[kind] ?? 0) + 1;
      await waitFor(() => lost(runtime));
      // A refused creation returns no handle: the lost runtime keeps those buffers (state `lost`) until it is destroyed, so the bytes are
      // recorded before destroy() as an observation and must be zero after it.
      heldUntilDestroy.push(runtime.snapshot().allocatedBytes);
      runtime.destroy();
      const afterBytes = runtime.snapshot().allocatedBytes;
      const summary = ledgerSummary(recorder.ledger);
      created += summary.buffersCreated; leaked += summary.leakedBuffers;
      if (afterBytes !== 0) problems.push(`iteration ${i}: ${afterBytes} bytes still accounted after runtime.destroy()`);
      if (summary.leakedBuffers !== 0) problems.push(`iteration ${i}: ${summary.leakedBuffers} buffers never destroyed`);
    }
    Object.assign(detail, {outcomes, buffersCreatedTotal: created, buffersLeakedTotal: leaked, bytesHeldByLostRuntimeUntilDestroy: [...new Set(heldUntilDestroy)].sort((a, b) => a - b)});
    verdict(detail, problems);
  });
}

/** Many loss/recovery cycles on one chain of runtimes: generations strictly increase, every cycle's work equals the oracle, no buffer is ever left over. */
async function recoveryCycles(gpu, c, vmPackage, form, cycles, markers) {
  return guarded(row('device-loss', 'repeated-loss-and-recovery-cycles', form, c.name, {cycles}), async detail => {
    const problems = [], generations = [];
    const ledgers = [];
    let {recorder, runtime} = await scenarioRuntime(gpu, vmPackage);
    await markers?.begin();
    for (let i = 0; i < cycles; i++) {
      const status = await replayWithSession(c, vmPackage, runtime);
      if (status !== c.cpu.at(-1).status) problems.push(`cycle ${i}: final status ${status} differs from the oracle ${c.cpu.at(-1).status}`);
      const session = await createGpuVmSession(sessionOptions(c, vmPackage, runtime));
      await session.run().catch(() => {});
      recorder.ledger.devices[0].destroy();
      await waitFor(() => lost(runtime));
      const lostSnapshot = runtime.snapshot();
      session.dispose();
      const afterBytes = runtime.snapshot().allocatedBytes;
      const next = await recoverRuntime(runtime, gpu, vmPackage);
      runtime.destroy();
      ledgers.push(ledgerSummary(recorder.ledger));
      if (afterBytes !== 0) problems.push(`cycle ${i}: ${afterBytes} bytes accounted after disposal`);
      const generation = next.runtime.snapshot().generation;
      if (generation !== lostSnapshot.generation + 1) problems.push(`cycle ${i}: recovered generation ${generation} is not lost generation ${lostSnapshot.generation} + 1`);
      if (generations.length && generation <= generations.at(-1)) problems.push(`cycle ${i}: generation ${generation} did not increase past ${generations.at(-1)}`);
      generations.push(generation);
      ({recorder, runtime} = next);
    }
    const finalStatus = await replayWithSession(c, vmPackage, runtime);
    runtime.destroy();
    ledgers.push(ledgerSummary(recorder.ledger));
    await markers?.end();
    const total = ledgers.reduce((sum, ledger) => ({created: sum.created + ledger.buffersCreated, leaked: sum.leaked + ledger.leakedBuffers, bytes: sum.bytes + ledger.bytesCreated}), {created: 0, leaked: 0, bytes: 0});
    if (total.leaked !== 0) problems.push(`${total.leaked} buffers were created and never destroyed over ${cycles} cycles`);
    Object.assign(detail, {generations: generations.length > 8 ? [...generations.slice(0, 4), '…', ...generations.slice(-3)] : generations, finalStatus, devices: ledgers.reduce((sum, ledger) => sum + ledger.devices, 0), buffersCreatedTotal: total.created, buffersLeakedTotal: total.leaked, bytesCreatedTotal: total.bytes});
    verdict(detail, problems);
  });
}

/** Control for the accounting itself: a session that is never disposed MUST show up as a leak in both ledgers, and disposal must clear both. */
async function accountingControl(gpu, c, vmPackage, form) {
  return guarded(row('accounting-control', 'undisposed-session-is-detected-as-leak', form, c.name), async detail => {
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage);
    const session = await createGpuVmSession(sessionOptions(c, vmPackage, runtime));
    const held = {runtimeBytes: runtime.snapshot().allocatedBytes, ledger: ledgerSummary(recorder.ledger)};
    session.dispose();
    const released = {runtimeBytes: runtime.snapshot().allocatedBytes, ledger: ledgerSummary(recorder.ledger)};
    runtime.destroy();
    Object.assign(detail, {held, released});
    verdict(detail, [!(held.runtimeBytes > 0) && 'a live session is not accounted by the runtime', !(held.ledger.leakedBuffers > 0) && 'a live session is not visible as outstanding buffers in the ledger', released.runtimeBytes !== 0 && 'disposal left bytes accounted',
      released.ledger.leakedBuffers !== 0 && 'disposal left buffers undestroyed']);
  });
}

// ---- memory pressure ------------------------------------------------------------------------------------------------------------

/** Sessions are created until the host refuses: the refusal is typed, earlier sessions stay correct, disposal frees room, and all bytes return. */
async function budgetPressure(gpu, c, vmPackage, form, label, runtimeOptions, expectedCodes, limit) {
  return guarded(row('memory-pressure', label, form, c.name), async detail => {
    const probe = await scenarioRuntime(gpu, vmPackage);
    const probeSession = await createGpuVmSession(sessionOptions(c, vmPackage, probe.runtime));
    const perSession = probe.runtime.snapshot().allocatedBytes;
    probeSession.dispose(); probe.runtime.destroy();
    const options = runtimeOptions(perSession);
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage, {}, options);
    const sessions = [], problems = [];
    let refusal = null;
    for (let i = 0; i < limit; i++) {
      const before = runtime.snapshot().allocatedBytes;
      const attempt = await settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
      if (attempt.error) { refusal = {code: code(attempt.error), atSession: i}; if (runtime.snapshot().allocatedBytes !== before) problems.push(`the refused creation changed the accounted bytes (${before} to ${runtime.snapshot().allocatedBytes})`); break; }
      sessions.push(attempt.value);
      if (options.budgetBytes !== undefined && runtime.snapshot().allocatedBytes > options.budgetBytes) problems.push('accounted bytes exceed the budget');
    }
    if (!refusal) problems.push(`no refusal within ${limit} sessions: the pressure was not reached`);
    else if (!expectedCodes.includes(refusal.code)) problems.push(`refusal code ${refusal.code} is not one of ${expectedCodes.join('/')}`);
    // Every admitted session still computes exactly the oracle result while the runtime is at its limit.
    let correct = 0;
    for (const session of sessions) { if (await replayAgainstOracle(session, c).then(() => true, () => false)) correct += 1; }
    if (correct !== sessions.length) problems.push(`${sessions.length - correct} of ${sessions.length} admitted sessions differ from the CPU oracle under pressure`);
    // Releasing one session makes room again.
    let reclaimed = null;
    if (sessions.length) {
      sessions.shift().dispose();
      const again = await settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
      reclaimed = again.value ? 'created' : code(again.error);
      if (again.value) sessions.push(again.value);
      if (reclaimed !== 'created') problems.push(`creation after a disposal was ${reclaimed}`);
    }
    for (const session of sessions) session.dispose();
    const idle = runtime.snapshot();
    runtime.destroy();
    const summary = ledgerSummary(recorder.ledger);
    if (idle.allocatedBytes !== 0) problems.push(`${idle.allocatedBytes} bytes accounted after every session was disposed`);
    if (summary.leakedBuffers !== 0) problems.push(`${summary.leakedBuffers} buffers never destroyed`);
    Object.assign(detail, {bytesPerSession: perSession, options, admitted: sessions.length + (reclaimed === 'created' ? 0 : 0), refusal, correctUnderPressure: correct, reclaimedAfterDispose: reclaimed, ledger: summary});
    verdict(detail, problems);
  });
}

/** Concurrent session creation above the pending-allocation bound: surplus requests are refused with QUEUE_BUDGET, admitted ones are correct, no leak. */
async function queueBurst(gpu, c, vmPackage, form) {
  return guarded(row('memory-pressure', 'concurrent-creation-burst-above-the-queue-bound', form, c.name), async detail => {
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage, {}, {maxQueuedJobs: 2});
    const attempts = await Promise.all(Array.from({length: 8}, () => settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)))));
    const admitted = attempts.filter(attempt => attempt.value), refused = attempts.filter(attempt => attempt.error);
    const codes = {}; refused.forEach(attempt => { codes[code(attempt.error) ?? 'untyped'] = (codes[code(attempt.error) ?? 'untyped'] ?? 0) + 1; });
    let correct = 0;
    for (const attempt of admitted) if (await replayAgainstOracle(attempt.value, c).then(() => true, () => false)) correct += 1;
    admitted.forEach(attempt => attempt.value.dispose());
    const idle = runtime.snapshot(); runtime.destroy();
    const summary = ledgerSummary(recorder.ledger);
    Object.assign(detail, {requested: 8, admitted: admitted.length, refusedCodes: codes, correct, ledger: summary, allocatedAfterDispose: idle.allocatedBytes});
    verdict(detail, [admitted.length < 1 && 'no creation was admitted', refused.length < 1 && 'the burst was not refused anywhere: the bound was not reached', Object.keys(codes).some(name => name !== 'QUEUE_BUDGET') && `refusal codes other than QUEUE_BUDGET: ${JSON.stringify(codes)}`,
      correct !== admitted.length && 'an admitted session differs from the CPU oracle', idle.allocatedBytes !== 0 && 'bytes accounted after disposal', summary.leakedBuffers !== 0 && `${summary.leakedBuffers} buffers never destroyed`]);
  });
}

/** An out-of-memory report at the WebGPU error scope while the session's buffers are allocated: typed failure, every buffer released, the next creation works. */
async function injectedOutOfMemory(gpu, c, vmPackage, form) {
  return guarded(row('memory-pressure', 'injected-out-of-memory-scope-error', form, c.name, {injected: 'popErrorScope(out-of-memory) reports an error; this is not a real device allocation failure'}), async detail => {
    const hooks = {oom: {armed: false, fired: 0}};
    const {recorder, runtime} = await scenarioRuntime(gpu, vmPackage, hooks);
    const bytesBefore = runtime.snapshot().allocatedBytes, createdBefore = recorder.ledger.buffers.length;
    hooks.oom.armed = true;
    const attempt = await settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
    const afterBytes = runtime.snapshot().allocatedBytes;
    const attemptBuffers = recorder.ledger.buffers.slice(createdBefore);
    const next = await settle(createGpuVmSession(sessionOptions(c, vmPackage, runtime)));
    let status = null;
    if (next.value) { status = await replayAgainstOracle(next.value, c).then(() => 'matches-oracle', error => `differs: ${error.message.slice(0, 120)}`); next.value.dispose(); }
    const idle = runtime.snapshot(); runtime.destroy();
    const summary = ledgerSummary(recorder.ledger);
    Object.assign(detail, {injectionsFired: hooks.oom.fired, refusalCode: code(attempt.error) ?? (attempt.value ? 'accepted' : 'untyped'), refusalMessage: attempt.error?.message?.slice(0, 120) ?? null, buffersInRefusedAttempt: attemptBuffers.length, buffersUndestroyedInRefusedAttempt: attemptBuffers.filter(entry => entry.destroyed === 0).length,
      bytesBefore, bytesAfterRefusal: afterBytes, nextCreation: next.value ? 'created' : code(next.error), nextStatus: status, ledger: summary});
    verdict(detail, [hooks.oom.fired !== 1 && `injection fired ${hooks.oom.fired} times`, attempt.value && 'the creation succeeded although an out-of-memory error was reported', attempt.error && code(attempt.error) !== 'GPU_VALIDATION' && `refusal code ${code(attempt.error)} is not the runtime's allocation-failure code GPU_VALIDATION`,
      afterBytes !== bytesBefore && `accounted bytes changed from ${bytesBefore} to ${afterBytes} by the refused creation`, detail.buffersUndestroyedInRefusedAttempt !== 0 && 'buffers of the refused attempt were not destroyed', !next.value && 'the next creation failed after the injected error',
      status !== null && status !== 'matches-oracle' && `the next session ${status}`, idle.allocatedBytes !== 0 && 'bytes accounted after disposal', summary.leakedBuffers !== 0 && `${summary.leakedBuffers} buffers never destroyed`]);
  });
}

/** All scenarios for one corpus case/form pair set; `cases` maps role names to corpus case records, `markers` brackets the cycle loop for an OS-level memory sample. */
export async function resilienceRows({gpu, cases, fetchBytes, markers, progress, cycles = 25, midIterations = 8}) {
  const rows = [];
  const packages = {};
  const pack = async (c, form) => { const info = c.packages.find(candidate => candidate.form === form); return (packages[`${c.name}/${form}`] ??= await loadCasePackage(fetchBytes, info)); };
  for (const form of ['switch', 'select-chain']) {
    const small = await pack(cases.small, form), resumed = await pack(cases.resumed, form), fault = await pack(cases.fault, form), wide = await pack(cases.wide, form);
    const steps = [
      ['accounting-control', () => accountingControl(gpu, cases.small, small, form)],
      ['loss-at-creation', () => lossAtCreation(gpu, cases.small, small, form)],
      ['loss-between-quanta-resumed', () => lossBetweenQuanta(gpu, cases.resumed, resumed, form)],
      ['loss-between-quanta-fault', () => lossBetweenQuanta(gpu, cases.fault, fault, form)],
      ['loss-mid-dispatch-wide', () => lossMidDispatch(gpu, cases.wide, wide, form, midIterations)],
      ['loss-mid-dispatch-resumed', () => lossMidDispatch(gpu, cases.resumed, resumed, form, midIterations)],
      ['loss-during-creation', () => lossDuringCreation(gpu, cases.small, small, form, midIterations)],
      ['recovery-cycles', () => recoveryCycles(gpu, cases.small, small, form, cycles, form === 'switch' ? markers : undefined)],
      ['budget-exhaustion', () => budgetPressure(gpu, cases.small, small, form, 'allocation-budget-exhaustion-typed-and-reclaimed', bytes => ({budgetBytes: Math.floor(bytes * 3.5)}), ['BUDGET_EXCEEDED'], 64)],
      ['handle-exhaustion', () => budgetPressure(gpu, cases.small, small, form, 'resource-handle-budget-exhaustion-typed-and-reclaimed', () => ({maxResourceHandles: 27}), ['RESOURCE_BUDGET'], 64)],
      ['queue-burst', () => queueBurst(gpu, cases.small, small, form)],
      ['injected-oom', () => injectedOutOfMemory(gpu, cases.small, small, form)],
    ];
    for (const [name, scenario] of steps) { await progress?.(`p-${form}-${name}`); rows.push(await scenario()); }
  }
  return rows;
}
