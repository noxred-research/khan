import {test} from 'node:test';
import assert from 'node:assert/strict';
import {WebManifestError, validateScheduler, validateWebManifest} from '../web-manifest.mjs';
import {tasksDist} from './scheduler-fixture.mjs';

/**
 * The `scheduler` section (K025-AC02): fallbacks are declared, typed and checked; the producer (khan build
 * --wasm-feature-sets), the strict validator and the JSON schema accept the same shapes.
 */
const dist = tasksDist();
const clone = value => JSON.parse(JSON.stringify(value));
const raw = () => { const {_files, _modules, _granted, ...manifest} = dist.manifest; return clone(manifest); };
const refused = (edit, code = 'M019') => {
  const manifest = raw(); edit(manifest);
  assert.throws(() => validateWebManifest(manifest), error => error instanceof WebManifestError && error.code === code, `expected ${code}`);
};
const section = () => clone(dist.manifest.scheduler);
const shape = {hasWorkers: true, hasThreads: true};

test('the producer declares shared memory, a fallback chain and equivalence for exactly the structured task kinds', () => {
  const scheduler = dist.manifest.scheduler;
  assert.deepEqual(scheduler.fallbacks.map(item => [item.from, item.to]), [['shared-memory-workers', 'dedicated-worker'], ['shared-memory-workers', 'main-realm'], ['dedicated-worker', 'main-realm']]);
  assert.deepEqual(scheduler.fallbacks.map(item => item.reasons), [['not-cross-origin-isolated', 'shared-memory-unavailable'], ['worker-create-failed', 'worker-csp-denied'], ['worker-create-failed', 'worker-csp-denied']]);
  assert.equal(scheduler.default, 'dedicated-worker', 'sustained compute defaults to dedicated Workers; shared memory is never the default');
  assert.deepEqual(scheduler.isolation, {coop: 'same-origin', coep: 'require-corp'});
  validateScheduler(scheduler, shape);
});

test('invalid scheduler declarations are refused', () => {
  refused(m => { m.scheduler.fallbacks[0].equivalent_for.push('shared-map'); });
  refused(m => { m.scheduler.fallbacks[0].equivalent_for = ['reduce-ish']; });
  refused(m => { m.scheduler.fallbacks[0].equivalent_for = []; });
  refused(m => { m.scheduler.fallbacks[0].reasons = []; });
  refused(m => { m.scheduler.fallbacks[0].reasons = ['worker-create-failed']; m.scheduler.fallbacks[1].reasons = ['worker-create-failed']; });
  refused(m => { m.scheduler.fallbacks[2].reasons = ['not-cross-origin-isolated']; }); // dedicated-worker cannot report an isolation failure
  refused(m => { m.scheduler.fallbacks[2].reasons = ['worker-create-failed', 'worker-create-failed']; });
  refused(m => { m.scheduler.fallbacks[2].reasons = ['worker-csp-denied']; m.scheduler.fallbacks.push({...clone(m.scheduler.fallbacks[2]), reasons: ['worker-csp-denied']}); });
  refused(m => { m.scheduler.fallbacks[2] = {from: 'main-realm', to: 'dedicated-worker', reasons: ['worker-create-failed'], equivalent_for: ['parallel-map']}; });
  refused(m => { m.scheduler.fallbacks[2] = {from: 'dedicated-worker', to: 'shared-memory-workers', reasons: ['worker-create-failed'], equivalent_for: ['parallel-map']}; });
  refused(m => { m.scheduler.fallbacks[0] = {from: 'shared-memory-workers', to: 'shared-memory-workers', reasons: ['shared-memory-unavailable'], equivalent_for: ['parallel-map']}; });
  refused(m => { m.scheduler.fallbacks[0].to = 'nowhere'; });
  refused(m => { m.scheduler.modes = m.scheduler.modes.filter(mode => mode.name !== 'shared-memory-workers'); }); // flag and fallbacks still claim it
  refused(m => { m.scheduler.modes.find(mode => mode.name === 'shared-memory-workers').requires = ['worker']; });
  refused(m => { m.scheduler.default = 'shared-memory-workers-v2'; });
  refused(m => { m.scheduler.isolation = null; });
  refused(m => { m.scheduler.isolation.coep = 'credentialless'; });
  refused(m => { m.scheduler.shared_memory_scheduler = false; });
  refused(m => { m.scheduler.fallbacks.length = 0; m.scheduler.fallbacks.push(...Array.from({length: 9}, () => ({}))); }, 'M001');
  refused(m => { m.scheduler.fallbacks[0].surprise = true; }, 'M002');
  refused(m => { delete m.scheduler.fallbacks[0].reasons; }, 'M001');
});

test('a manifest without any fallback or shared mode stays valid, and the isolation rules follow the declared modes', () => {
  const minimal = section();
  minimal.fallbacks = []; minimal.modes = minimal.modes.filter(mode => mode.name !== 'shared-memory-workers'); minimal.shared_memory_scheduler = false;
  validateScheduler(minimal, shape); // a threads module still needs its isolation headers
  const plain = clone(minimal); plain.isolation = null;
  validateScheduler(plain, {hasWorkers: true, hasThreads: false});
  assert.throws(() => validateScheduler(plain, shape), /isolation/);
  assert.throws(() => validateScheduler(minimal, {hasWorkers: true, hasThreads: false}), /isolation headers are declared only/);
  const sharedWithoutThreads = section(); // shared memory alone also needs the COOP/COEP declaration
  validateScheduler(sharedWithoutThreads, {hasWorkers: true, hasThreads: false});
  sharedWithoutThreads.isolation = null;
  assert.throws(() => validateScheduler(sharedWithoutThreads, {hasWorkers: true, hasThreads: false}), /isolation/);
  assert.throws(() => validateScheduler(section(), {hasWorkers: false, hasThreads: true}), /worker file/);
});

test('manifests written before fallbacks existed still validate', () => {
  const legacy = raw();
  legacy.scheduler.fallbacks = []; legacy.scheduler.shared_memory_scheduler = false;
  legacy.scheduler.modes = legacy.scheduler.modes.filter(mode => mode.name !== 'shared-memory-workers');
  validateWebManifest(legacy);
});
