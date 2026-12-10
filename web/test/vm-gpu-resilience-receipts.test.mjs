import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {LOSS_CYCLES_PSS_BUDGET_KB, UNMEASURED_GATES, gpuProcessCrashes, pssRow, summarise} from '../../vm/web/gpu-resilience-run.mjs';

// Honesty checks over the committed GPU VM device-loss and memory-pressure receipts (gpu-resilience-run.mjs, P012-T04). No browser is started:
// every verdict is recomputed from the recorded row details. The receipts claim no qualification; the first run, made before the runtime released
// the leases of a lost device, is retained under attempts/pre-lease-fix/ with its failures. A software-adapter run made without --disable-gpu-watchdog,
// whose GPU process was killed by Chromium's watchdog during a SwiftShader pipeline compilation, is retained under attempts/gpu-watchdog-crash/.
const root = fileURLToPath(new URL('../../', import.meta.url));
const directory = join(root, 'evidence/web/vm-gpu-resilience/');
const load = dir => readdirSync(dir).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(name => ({name, receipt: JSON.parse(readFileSync(join(dir, name), 'utf8'))}));
const receipts = load(directory), ran = receipts.filter(({receipt}) => receipt.rows?.length);
const FORMS = ['switch', 'select-chain'];
const IDS = ['undisposed-session-is-detected-as-leak', 'loss-at-creation-then-recovery', 'loss-between-quanta-then-recovery', 'loss-mid-dispatch-then-recovery', 'loss-during-session-creation', 'repeated-loss-and-recovery-cycles',
  'allocation-budget-exhaustion-typed-and-reclaimed', 'resource-handle-budget-exhaustion-typed-and-reclaimed', 'concurrent-creation-burst-above-the-queue-bound', 'injected-out-of-memory-scope-error'];
const rowsOf = (receipt, id, form) => receipt.rows.filter(row => row.id === id && row.form === form);
const LOSS_CODES = ['DEVICE_LOST', 'VM_GENERATION', 'VM_FAILED', 'GPU_VALIDATION', 'GPU_ERROR_SCOPE', 'CANCELLED', 'DESTROYED'];

test('the index lists every receipt and gate, binds the declared budget and nothing claims qualification', () => {
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.equal(index.kind, 'khan-gpu-vm-resilience-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.equal(index.pss_budget.threshold, LOSS_CYCLES_PSS_BUDGET_KB);
  assert.deepEqual(index.unmeasured_gates.map(gate => gate.id), UNMEASURED_GATES.map(gate => gate.id));
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), receipts.map(entry => entry.name).sort());
  assert.ok(ran.length >= 4, `${ran.length} engines ran the scenarios`);
  for (const {name, receipt} of receipts) {
    assert.equal(receipt.kind, 'khan-gpu-vm-resilience-receipt', name);
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
    if (!receipt.rows?.length) { assert.ok(['unmeasured', 'adapter-unavailable'].includes(receipt.status), name); assert.ok(receipt.reason.length > 10, name); }
  }
  assert.ok(ran.some(({receipt}) => receipt.adapter_kind === 'hardware-or-driver-reported' && receipt.adapter.vendor === 'nvidia' && receipt.experimental === true), 'a physical adapter ran the scenarios');
  const software = ran.filter(({receipt}) => receipt.adapter_kind === 'sw-adapter');
  assert.ok(software.length >= 1, 'a software adapter ran the scenarios, labelled as such');
  for (const {name, receipt} of software) {
    assert.deepEqual([receipt.adapter.vendor, receipt.adapter.architecture, receipt.adapter.isFallbackAdapter], ['google', 'swiftshader', true], `${name}: the adapter itself reports a software fallback`);
    assert.ok(receipt.flags.includes('--use-webgpu-adapter=swiftshader') && receipt.flags.includes('--disable-gpu-watchdog'), `${name}: the flags that made the run survive are in the receipt`);
    assert.ok(Array.isArray(receipt.gpu_process_crashes), `${name}: the browser's own crash log was read`);
  }
});

test('every engine that ran has exactly one row per scenario and form, a status that follows from its violations, and no failure', () => {
  for (const {name, receipt} of ran) {
    for (const id of IDS) for (const form of FORMS) assert.equal(rowsOf(receipt, id, form).length, ['loss-between-quanta-then-recovery', 'loss-mid-dispatch-then-recovery'].includes(id) ? 2 : 1, `${name} ${id} ${form}`);
    assert.equal(receipt.rows.length, 24, `${name}: 12 rows per dispatch form`);
    for (const row of receipt.rows) {
      assert.equal(row.status === 'passed', Array.isArray(row.detail.violations) && row.detail.violations.length === 0 && !row.detail.error, `${name} ${row.id} ${row.form}: status follows from the recorded violations`);
    }
    assert.equal(receipt.failures.length, receipt.rows.filter(row => row.status !== 'passed').length, name);
    assert.deepEqual(receipt.totals, {rows: receipt.rows.length, passed: receipt.rows.length - receipt.failures.length, failed: receipt.failures.length}, name);
    assert.deepEqual(receipt.counts, summarise(receipt.rows), name);
    assert.deepEqual(receipt.unexpected_loopback_requests, [], name);
    assert.deepEqual(receipt.gpu_process_crashes ?? [], [], `${name}: the browser logged no GPU process crash during the run`);
    assert.equal(receipt.failures.length, 0, `${name}: failures are retained, never hidden; the committed final run has none (${receipt.failures.map(row => `${row.id}/${row.form}`).join(', ')})`);
    assert.equal(receipt.status, receipt.pss_row.verdict === 'over-budget' ? 'observed-with-over-budget' : 'observed-all-passed', name);
  }
});

test('the PSS verdict is recomputed from the stage samples and the declared threshold', () => {
  for (const {name, receipt} of ran) {
    assert.deepEqual(receipt.pss_row, pssRow(receipt.stages), name);
    assert.equal(receipt.pss_row.threshold, LOSS_CYCLES_PSS_BUDGET_KB, name);
    assert.ok(receipt.pss_row.verdict !== 'unmeasured', `${name}: the loop markers were sampled`);
    assert.equal(receipt.inputs.pss_budget_kb, LOSS_CYCLES_PSS_BUDGET_KB, name);
  }
});

test('device loss rows: typed refusals, a bounded generation step, a rerun equal to the oracle and no buffer left undestroyed', () => {
  for (const {name, receipt} of ran) for (const form of FORMS) {
    const at = rowsOf(receipt, 'loss-at-creation-then-recovery', form)[0].detail;
    assert.equal(at.creationCode, 'DEVICE_LOST', name);
    assert.equal(at.ledgerLost.buffersCreated, 0, `${name}: no buffer on a lost device`);
    assert.equal(at.recoveredGeneration, at.lostGeneration + 1, name);
    assert.equal(at.recoveredStatus, 'Complete', name);
    assert.equal(at.ledgerRecovered.leakedBuffers, 0, name);

    for (const row of rowsOf(receipt, 'loss-between-quanta-then-recovery', form)) {
      const d = row.detail;
      assert.equal(d.hadContinuation, true, `${name} ${row.case}`);
      for (const operation of ['run', 'snapshot', 'observation', 'resume']) assert.equal(d.refusals[operation], 'VM_GENERATION', `${name} ${row.case} ${operation}`);
      assert.equal(d.inspected.runtimeState, 'lost', name);
      assert.deepEqual([d.afterDispose.allocatedBytes, d.afterDispose.pendingJobs], [0, 0], name);
      assert.equal(d.disposal, 'ok', `${name} ${row.case}: disposing a session of a lost runtime does not throw`);
      assert.equal(d.ledger.leakedBuffers, 0, name);
      assert.equal(d.ledger.buffersCreated, d.ledger.buffersDestroyed, name);
      assert.equal(d.foreignTicket, 'VM_CONTINUATION', `${name}: a ticket of the lost runtime is refused by the recovered one`);
      assert.equal(d.recoveredGeneration, d.lostGeneration + 1, name);
      assert.equal(d.ledgerRecovered.leakedBuffers, 0, name);
    }
    assert.deepEqual(rowsOf(receipt, 'loss-between-quanta-then-recovery', form).map(row => row.detail.recoveredStatus).sort(), ['Complete', 'Faulted'], `${name}: the fault case is rerun to the same Faulted status`);

    for (const row of rowsOf(receipt, 'loss-mid-dispatch-then-recovery', form)) {
      const d = row.detail;
      assert.equal(d.iterations, 8, name);
      assert.equal(Object.values(d.outcomes).reduce((a, b) => a + b, 0), 8, name);
      for (const kind of Object.keys(d.outcomes)) assert.ok(kind === 'completed-before-loss' || (kind.startsWith('rejected:') && LOSS_CODES.includes(kind.slice('rejected:'.length))), `${name}: outcome ${kind} is typed`);
      assert.ok((d.outcomes['rejected:DEVICE_LOST'] ?? 0) >= 1, `${name}: a loss during the quantum was observed as DEVICE_LOST`);
      assert.equal(d.byDelay.length, 8, name);
      assert.equal(d.buffersLeakedTotal, 0, name);
      assert.equal(d.ledgerRecovered.leakedBuffers, 0, name);
    }

    const creation = rowsOf(receipt, 'loss-during-session-creation', form)[0].detail;
    assert.equal(creation.buffersLeakedTotal, 0, name);
    for (const kind of Object.keys(creation.outcomes)) assert.ok(kind === 'created-before-loss' || LOSS_CODES.includes(kind.slice('rejected:'.length)), name);
    assert.ok(creation.bytesHeldByLostRuntimeUntilDestroy.every(bytes => bytes >= 0), 'recorded as an observation: a refused creation on a lost runtime holds its buffers until runtime.destroy()');

    const cycles = rowsOf(receipt, 'repeated-loss-and-recovery-cycles', form)[0].detail;
    assert.equal(cycles.cycles, 25, name);
    assert.equal(cycles.devices, 26, name);
    assert.equal(cycles.buffersLeakedTotal, 0, name);
    assert.ok(cycles.buffersCreatedTotal > 25 * 9, `${name}: ${cycles.buffersCreatedTotal} buffers were created and accounted`);
    assert.equal(cycles.finalStatus, 'Complete', name);
  }
});

test('memory pressure rows: typed refusals, unchanged accounting, correct sessions under pressure, room after disposal and an injected report labelled as injected', () => {
  for (const {name, receipt} of ran) for (const form of FORMS) {
    for (const [id, code] of [['allocation-budget-exhaustion-typed-and-reclaimed', 'BUDGET_EXCEEDED'], ['resource-handle-budget-exhaustion-typed-and-reclaimed', 'RESOURCE_BUDGET']]) {
      const d = rowsOf(receipt, id, form)[0].detail;
      assert.equal(d.refusal.code, code, `${name} ${id}`);
      assert.ok(d.admitted >= 1 && d.correctUnderPressure === d.admitted, `${name} ${id}: every admitted session equals the oracle`);
      assert.equal(d.reclaimedAfterDispose, 'created', name);
      assert.equal(d.ledger.leakedBuffers, 0, name);
      assert.equal(d.ledger.buffersCreated, d.ledger.buffersDestroyed, name);
    }
    const burst = rowsOf(receipt, 'concurrent-creation-burst-above-the-queue-bound', form)[0].detail;
    assert.deepEqual(Object.keys(burst.refusedCodes), ['QUEUE_BUDGET'], name);
    assert.equal(burst.admitted + burst.refusedCodes.QUEUE_BUDGET, burst.requested, name);
    assert.equal(burst.correct, burst.admitted, name);
    assert.equal(burst.allocatedAfterDispose, 0, name);
    const oom = rowsOf(receipt, 'injected-out-of-memory-scope-error', form)[0];
    assert.match(oom.detail.injected, /not a real device allocation failure/, name);
    assert.equal(oom.detail.injectionsFired, 1, name);
    assert.equal(oom.detail.refusalCode, 'GPU_VALIDATION', name);
    assert.equal(oom.detail.bytesAfterRefusal, oom.detail.bytesBefore, name);
    assert.equal(oom.detail.buffersUndestroyedInRefusedAttempt, 0, name);
    assert.equal(oom.detail.nextCreation, 'created', name);
    assert.equal(oom.detail.nextStatus, 'matches-oracle', name);
  }
});

test('the accounting itself is controlled: a session that is never disposed shows up as outstanding buffers and disposal clears it', () => {
  for (const {name, receipt} of ran) for (const form of FORMS) {
    const d = rowsOf(receipt, 'undisposed-session-is-detected-as-leak', form)[0].detail;
    assert.ok(d.held.runtimeBytes > 0 && d.held.ledger.leakedBuffers > 0 && d.held.ledger.leakedBytes === d.held.runtimeBytes, name);
    assert.deepEqual([d.released.runtimeBytes, d.released.ledger.leakedBuffers], [0, 0], name);
  }
});

test('the first run is retained: before the lease release a session disposed after a loss during a quantum threw LEASE_CONFLICT and left its buffers undestroyed', () => {
  const dir = join(directory, 'attempts/pre-lease-fix/');
  assert.ok(existsSync(dir));
  const earlier = load(dir).filter(({receipt}) => receipt.rows?.length);
  assert.ok(earlier.length >= 3, `${earlier.length} engines ran before the fix`);
  const currentHash = ran[0].receipt.inputs.harness_sha256['khan/web/runtime.mjs'];
  for (const {name, receipt} of earlier) {
    assert.notEqual(receipt.inputs.harness_sha256['khan/web/runtime.mjs'], currentHash, `${name}: ran against the runtime before the fix`);
    assert.ok(receipt.failures.length >= 1, `${name}: the defect is visible as failures`);
    const mid = receipt.failures.filter(row => row.id === 'loss-mid-dispatch-then-recovery');
    assert.ok(mid.length >= 1, name);
    assert.ok(mid.every(row => row.detail.violations.some(text => text.includes('LEASE_CONFLICT'))), `${name}: the failing violation names the thrown LEASE_CONFLICT`);
    assert.ok(mid.every(row => row.detail.violations.some(text => /buffers never destroyed/.test(text))), `${name}: and the buffers left undestroyed`);
  }
});

test('the Chromium GPU process crash log is parsed into typed events and only those lines', () => {
  const log = ['[1:1:1210/121500.000000:INFO:content/x.cc:1] GPU process exited unexpectedly: exit_code=7', '[2731974:2731974:1210/144553.895628:ERROR:content/browser/gpu/gpu_process_host.cc:1042] GPU process exited unexpectedly: exit_code=512',
    '[2731974:2731974:1210/144553.895657:WARNING:content/browser/gpu/gpu_process_host.cc:1501] The GPU process has crashed 1 time(s)', '[2731974:2731974:1210/144554.200784:WARNING:content/browser/gpu/gpu_process_host.cc:1064] Reinitialized the GPU process after a crash. The reported initialization time was 301 ms',
    '[2731974:2731974:1210/144709.611632:INFO:CONSOLE:0] "Failed to create WebGPU Context Provider"'].join('\n');
  const events = gpuProcessCrashes(log, 2026);
  assert.deepEqual(events.map(event => event.exit_code), [512, null, null]);
  assert.deepEqual(events.map(event => event.message), ['GPU process exited unexpectedly: exit_code=512', 'The GPU process has crashed 1 time(s)', 'Reinitialized the GPU process after a crash. The reported initialization time was 301 ms']);
  assert.deepEqual(gpuProcessCrashes('', 2026), []);
});

test('the watchdog crash attempt is retained: without --disable-gpu-watchdog the software adapter lost its GPU process and the later select-chain rows failed', () => {
  const dir = join(directory, 'attempts/gpu-watchdog-crash/');
  assert.ok(existsSync(dir));
  const attempts = load(dir).filter(({receipt}) => receipt.rows?.length);
  assert.ok(attempts.length >= 1);
  for (const {name, receipt} of attempts) {
    assert.equal(receipt.adapter_kind, 'sw-adapter', name);
    assert.ok(!receipt.flags.includes('--disable-gpu-watchdog'), `${name}: the run that crashed did not disable the watchdog`);
    assert.equal(receipt.status, 'observed-with-failures', name);
    assert.ok(receipt.failures.length >= 1 && receipt.failures.every(row => row.form === 'select-chain'), `${name}: the failures are all of the select-chain form, the one whose pipeline compilation outlasts the watchdog`);
    assert.ok(receipt.failures.every(row => row.detail.code === 'ADAPTER_UNAVAILABLE' && /No WebGPU adapter is available/.test(row.detail.error)), `${name}: each failure is the adapter vanishing, typed ADAPTER_UNAVAILABLE`);
    assert.ok(receipt.rows.filter(row => row.form === 'switch').every(row => row.status === 'passed'), `${name}: the switch form ran clean before the crash`);
    const events = gpuProcessCrashes(readFileSync(join(dir, name.replace(/\.json$/, '.chrome.log')), 'utf8'), 2026);
    assert.ok(events.some(event => event.exit_code === 512), `${name}: the browser log records the GPU process exit`);
  }
});
