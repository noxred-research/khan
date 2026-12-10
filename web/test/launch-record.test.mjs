import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createTaskScheduler} from '../worker-runtime.mjs';
import {featureView} from '../web-manifest.mjs';
import {probeHost, selectFeatureSet} from '../wasm-features.mjs';
import {featureSetFromProbes, planExecution} from '../execution-plan.mjs';
import {mintProbe} from '../implementation-selection.mjs';
import {LaunchRecordError, THREAD_REQUIRED, launchRecord, predictScheduler, workerPolicy} from '../launch-record.mjs';
import {tasksDist} from './scheduler-fixture.mjs';

// The scheduler half of a launch is predicted from the manifest's declared `scheduler` section and the deployment facts, then
// compared with what the real scheduler does on real Workers and real Wasm (tasks.kh built by the production compiler).
const dist = tasksDist();
const scheduler = dist.manifest.scheduler;
const MODES = ['shared-memory-workers', 'dedicated-worker', 'main-realm'];
const code = fn => { try { fn(); } catch (error) { return error.code; } return 'no error'; };

test('the CSP worker-src fallback chain and its sources are evaluated for a same-origin Worker script', () => {
  const origin = 'http://127.0.0.1:8080';
  const cases = [
    ["default-src 'none'; script-src 'self'; worker-src 'self'", 'allowed'],
    ["default-src 'none'; script-src 'self'; worker-src 'none'", 'denied'],
    ["default-src 'none'; script-src 'self'", 'allowed'],                      // no worker-src and no child-src: script-src decides
    ["default-src 'none'; script-src 'self'; child-src 'self'", 'allowed'],
    ["default-src 'none'; script-src 'self'; child-src 'none'", 'denied'],     // child-src precedes script-src
    ["default-src 'none'; script-src 'none'; child-src 'self'; worker-src 'none'", 'denied'],   // worker-src wins over child-src
    ["default-src 'none'", 'denied'],
    ["default-src 'self'", 'allowed'],
    ["worker-src blob:", 'denied'],
    ["worker-src http://127.0.0.1:8080", 'allowed'],
    ["worker-src http://127.0.0.1:9", 'denied'],
    ["worker-src http:", 'allowed'],
    ["worker-src https:", 'denied'],
    ["worker-src *", 'allowed'],
    ["worker-src 'nonce-abc' 'strict-dynamic'", 'denied'],
    ["worker-src", 'denied'],
    ["img-src 'none'", 'allowed'],                                              // no fetch directive that governs Workers
    ["", 'allowed'],
    [undefined, 'allowed'],
    ["WORKER-SRC 'NONE'", 'denied'],
    ["worker-src 'none'; worker-src 'self'", 'denied'],                         // the first occurrence of a directive counts
  ];
  for (const [policy, expected] of cases) assert.equal(workerPolicy(policy, origin), expected, String(policy));
});

test('prediction equals the real scheduler for every request x task kind x disabled capability, on real Workers', {timeout: 300000}, async () => {
  const items = {'parallel-map': {entry: 'square', items: [3n, 4n, 5n, 6n], grain: 2}, 'ordered-reduce': {entry: 'addi', items: [1n, 2n, 3n, 4n], init: 0n, grain: 2}, 'shared-map': {entry: 'steps', items: [27n, 27n], grain: 1}};
  const requests = [...MODES, undefined];
  let compared = 0, fallbacks = 0, refusals = 0;
  for (const workers of [true, false]) for (const isolated of [true, false]) for (const sharedArrayBuffer of [true, false]) {
    const facts = {workers, isolated, sharedArrayBuffer};
    const live = createTaskScheduler({scheduler: structuredClone(scheduler), manifest: dist.abi, bytes: dist.bytes, platform: 'node', maxWorkers: 2, capabilities: {workers, isolated, sharedArrayBuffer}});
    try {
      for (const [kind, task] of Object.entries(items)) for (const requested of kind === 'shared-map' ? [undefined, 'shared-memory-workers'] : requests) {
        const result = await live.submit({kind, ...task, ...(requested ? {mode: requested} : {}), output: () => {}}).result;
        const observed = {selected: result.declared_mode ?? null, attempts: result.selection.attempts, refusal: result.error?.code === THREAD_REQUIRED ? THREAD_REQUIRED : null};
        const record = launchRecord({execution: null, scheduler, kind, requested, facts, observed});
        const label = `${kind} ${requested ?? 'default'} ${JSON.stringify(facts)}`;
        assert.equal(record.scheduler.agreement.matches, true, `${label}: predicted ${JSON.stringify(record.scheduler.predicted)} observed ${JSON.stringify(record.scheduler.observed)}`);
        compared += 1; fallbacks += observed.attempts.length > 1 ? 1 : 0; refusals += observed.refusal ? 1 : 0;
      }
    } finally { await live.dispose(); }
  }
  assert.equal(compared, 8 * (4 + 4 + 2));
  assert.ok(fallbacks >= 20 && refusals >= 8, `${fallbacks} fallbacks and ${refusals} thread-required refusals were compared`);
});

test('a CSP-denied or constructor-failed Worker falls back along the same declared rows and is classified apart', () => {
  const origin = 'http://127.0.0.1:1';
  const deny = {workers: true, isolated: true, sharedArrayBuffer: true, workerPolicy: workerPolicy("worker-src 'none'", origin)};
  const shared = predictScheduler({scheduler, kind: 'parallel-map', requested: 'shared-memory-workers', facts: deny});
  assert.deepEqual(shared.attempts, [{mode: 'shared-memory-workers', outcome: 'unavailable', reason: 'worker-csp-denied'}, {mode: 'main-realm', outcome: 'selected'}]);   // the manifest declares shared -> main-realm on this reason
  const broken = predictScheduler({scheduler, kind: 'parallel-map', requested: 'dedicated-worker', facts: {workers: true, isolated: true, sharedArrayBuffer: true, workerConstructorThrows: true}});
  assert.deepEqual(broken.attempts.map(attempt => attempt.reason ?? attempt.outcome), ['worker-create-failed', 'selected']);
  const map = predictScheduler({scheduler, kind: 'shared-map', facts: {workers: true, isolated: false, sharedArrayBuffer: true}});
  assert.deepEqual({selected: map.selected, refusal: map.refusal, reason: map.attempts[0].reason}, {selected: null, refusal: 'W010', reason: 'not-cross-origin-isolated'});
  assert.equal(code(() => predictScheduler({scheduler, kind: 'nonsense', facts: {}})), 'UNKNOWN_KIND');
  const undeclared = predictScheduler({scheduler: {...structuredClone(scheduler), modes: scheduler.modes.filter(mode => mode.name !== 'shared-memory-workers')}, kind: 'parallel-map', requested: 'shared-memory-workers', facts: {}});
  assert.equal(undeclared.refusal, 'W010');
});

test('a launch record refuses an attempt chain that is not a path through the declared fallbacks and flags a mismatch instead of hiding it', () => {
  const facts = {workers: true, isolated: false, sharedArrayBuffer: true};
  const good = [{mode: 'shared-memory-workers', outcome: 'unavailable', reason: 'not-cross-origin-isolated'}, {mode: 'dedicated-worker', outcome: 'selected'}];
  const record = launchRecord({execution: null, scheduler, kind: 'parallel-map', requested: 'shared-memory-workers', facts, observed: {selected: 'dedicated-worker', attempts: good, refusal: null}});
  assert.equal(record.scheduler.agreement.matches, true);
  const base = {execution: null, scheduler, kind: 'parallel-map', requested: 'shared-memory-workers', facts};
  const refused = [
    ['reason outside the mode vocabulary', [{mode: 'dedicated-worker', outcome: 'unavailable', reason: 'not-cross-origin-isolated'}], 'UNKNOWN_REASON'],
    ['a mode that does not exist', [{mode: 'quantum-workers', outcome: 'selected'}], 'UNKNOWN_MODE'],
    ['a jump no declared fallback allows', [{mode: 'shared-memory-workers', outcome: 'unavailable', reason: 'not-cross-origin-isolated'}, {mode: 'main-realm', outcome: 'selected'}], 'UNDECLARED_FALLBACK'],
    ['a success that names another mode', good, 'SILENT_DOWNGRADE'],
  ];
  for (const [name, attempts, expected] of refused) {
    assert.equal(code(() => launchRecord({...base, observed: {selected: name === 'a success that names another mode' ? 'main-realm' : attempts.at(-1).mode, attempts, refusal: null}})), expected, name);
  }
  const mismatch = launchRecord({...base, observed: {selected: 'main-realm', attempts: [{mode: 'shared-memory-workers', outcome: 'unavailable', reason: 'not-cross-origin-isolated'}, {mode: 'dedicated-worker', outcome: 'unavailable', reason: 'worker-create-failed'}, {mode: 'main-realm', outcome: 'selected'}], refusal: null}});
  assert.deepEqual({matches: mismatch.scheduler.agreement.matches, predicted: mismatch.scheduler.agreement.predicted_selected, observed: mismatch.scheduler.agreement.observed_selected}, {matches: false, predicted: 'dedicated-worker', observed: 'main-realm'});
  assert.ok(new LaunchRecordError('X', 'y') instanceof Error);
});

test('feature sets from reported probes equal selectFeatureSet over the same injected hosts', () => {
  const view = featureView(dist.manifest);
  const reference = probeHost({});
  const names = Object.keys(reference.features);
  let cases = 0;
  for (let mask = 0; mask < 2 ** names.length; mask++) for (const crossOriginIsolated of [true, false, undefined]) {
    const hostFor = () => { let call = 0; return {webAssembly: {validate: () => Boolean(mask & (1 << call++)), Memory: globalThis.WebAssembly.Memory}, crossOriginIsolated, sharedArrayBuffer: globalThis.SharedArrayBuffer}; };
    const direct = (() => { try { return selectFeatureSet(view, hostFor()); } catch (error) { return {error: true}; } })();
    const probes = probeHost(hostFor());
    const mine = (() => { try { return featureSetFromProbes(view, probes); } catch (error) { return {error: true}; } })();
    assert.deepEqual(mine.error ? {error: true} : {feature_set: mine.feature_set, rejected: mine.rejected}, direct.error ? {error: true} : {feature_set: direct.feature_set, rejected: direct.rejected}, `mask ${mask} isolated ${crossOriginIsolated}`);
    cases += 1;
  }
  assert.ok(cases >= 3 * 2 ** 3, `${cases} host combinations`);
});

test('one record: a CPU-only package plans cpu-only, takes its feature set from the probes a page reported and carries the scheduler decision', () => {
  const probes = {features: {...probeHost({}).features, simd128: false, 'shared-memory': false}, crossOriginIsolated: false};
  const execution = planExecution({manifest: dist.manifest, policy: 'cpu-only', probe: mintProbe({ready: false, code: 'NOT_ATTEMPTED'}), host: {probes}});
  assert.deepEqual({backend: execution.backend, reason: execution.reason, order: execution.table_order, feature_set: execution.cpu.feature_set}, {backend: 'cpu', reason: 'CPU_ONLY_POLICY', order: 1, feature_set: 'mvp'});
  assert.deepEqual(execution.cpu.rejected.map(entry => entry.feature_set).sort(), ['simd128', 'threads']);
  const facts = {workers: true, isolated: false, sharedArrayBuffer: false};
  const record = launchRecord({execution, scheduler, kind: 'parallel-map', requested: undefined, facts});
  assert.equal(record.execution.cpu.feature_set, 'mvp');
  assert.deepEqual(record.scheduler.predicted.attempts, [{mode: 'dedicated-worker', outcome: 'selected'}]);
  assert.equal(record.scheduler.observed, null);
  assert.equal(Object.isFrozen(record), true);
});
