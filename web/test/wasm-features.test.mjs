import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {featureView, validateWebManifest} from '../web-manifest.mjs';
import {createHash} from 'node:crypto';
import {
  FEATURE_SETS, PREFERENCE, assertFeatureSet, inspectModule, instantiateFeatureSet, probeHost,
  selectFeatureSet,
} from '../wasm-features.mjs';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {featureFixtures} from './support.mjs';

// Artifacts come from tests/wasm_features.rs (real compiler output), like the other Wasm tests.
const root = new URL('../../target/wasm-tests/features/', import.meta.url);
const read = async name => { featureFixtures(); return new Uint8Array(await readFile(new URL(name, root))); };
const readJson = async name => { featureFixtures(); return JSON.parse(await readFile(new URL(name, root), 'utf8')); };
// Bundles are web-dist directories (`<name>-dist/khan.web.json`); selection works on the manifest's feature view.
const webManifest = async name => validateWebManifest(await readJson(`${name}-dist/khan.web.json`));
const bundleView = async name => featureView(await webManifest(name));
const readModule = async (name, featureSet) => read(`${name}-dist/${(await webManifest(name))._modules.get(featureSet).file.path}`);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const clone = value => structuredClone(value);
const loader = async name => readModule('add', name);

/** A WebAssembly stand-in whose validate() reports the named probe features as unsupported. */
function engineWithout(missing, {sharedMemory = true} = {}) {
  return {
    validate(bytes) {
      const text = Buffer.from(bytes).toString('hex');
      for (const feature of missing) if (text === PROBES[feature]) return false;
      return WebAssembly.validate(bytes);
    },
    Memory: sharedMemory ? WebAssembly.Memory : class { constructor() { throw new TypeError('shared memory unavailable'); } },
  };
}
const PROBES = (await import('../wasm-opcodes.json', {with: {type: 'json'}})).default.probes;

test('compiler bundle: every entry declares exactly the optional features its module uses', async () => {
  const manifest = await bundleView('add');
  assert.deepEqual(manifest.entries.map(e => e.feature_set), ['mvp', 'simd128', 'threads']);
  for (const entry of manifest.entries) {
    const bytes = await readModule('add', entry.feature_set);
    assert.equal(sha256(bytes), entry.package.module.sha256);
    const inspection = inspectModule(bytes);
    assertFeatureSet(inspection, entry.feature_set);
    // The Rust inspector wrote observed_features at build time; both decoders must agree.
    assert.deepEqual(inspection.features, entry.observed_features);
    assert.deepEqual(entry.requires, FEATURE_SETS[entry.feature_set].requires);
  }
  assert.deepEqual(inspectModule(await readModule('add', 'mvp')).features, []);
  assert.deepEqual(inspectModule(await readModule('add', 'threads')).features, ['shared-memory']);
});

test('both inspectors agree on every mutated baseline', async () => {
  const expected = await readJson('mutants/expected.json');
  for (const [name, features] of Object.entries(expected)) {
    const bytes = await read(`mutants/${name}.wasm`);
    const inspection = inspectModule(bytes);
    assert.deepEqual(inspection.features, features, name);
    assert.throws(() => assertFeatureSet(inspection, 'mvp'), new RegExp(`F001.*${features[0]}`), name);
  }
});

test('probe modules are real minimal modules and the engine validates them', () => {
  const probes = probeHost();
  assert.deepEqual(Object.keys(probes.features).sort(), ['atomics', 'bulk-memory', 'memory64', 'shared-memory', 'simd128']);
  for (const [feature, supported] of Object.entries(probes.features)) assert.equal(typeof supported, 'boolean', feature);
  assert.equal(probes.crossOriginIsolated, null, 'Node has no cross-origin isolation concept');
  assert.equal(probes.features.simd128, true);
  assert.equal(probes.features['shared-memory'], true);
});

test('full-featured host selects threads, runs it on shared memory, and loads one module', async () => {
  const manifest = await bundleView('add');
  assert.equal(selectFeatureSet(manifest).feature_set, 'threads');
  const loaded = [];
  let output = '';
  const {instance, selection} = await instantiateFeatureSet(manifest, async name => { loaded.push(name); return loader(name); }, {output: text => { output += text; }});
  assert.equal(selection.feature_set, 'threads');
  assert.deepEqual(loaded, ['threads']);
  assert.equal(instance.call('add', [40n, 2n]), 42n);
  instance.call('main', []);
  assert.equal(output, '42\n');
});

const SCENARIOS = [
  {name: 'no SIMD', host: {webAssembly: engineWithout(['simd128'])}, expected: 'threads'},
  {name: 'no SIMD and not isolated', host: {webAssembly: engineWithout(['simd128']), crossOriginIsolated: false}, expected: 'mvp'},
  {name: 'not isolated', host: {crossOriginIsolated: false}, expected: 'simd128', missing: ['cross-origin-isolated']},
  {name: 'no atomics', host: {webAssembly: engineWithout(['atomics'])}, expected: 'simd128', missing: ['atomics']},
  {name: 'no bulk memory', host: {webAssembly: engineWithout(['bulk-memory'])}, expected: 'simd128', missing: ['bulk-memory']},
  {name: 'no shared memory declaration', host: {webAssembly: engineWithout(['shared-memory'])}, expected: 'simd128', missing: ['shared-memory']},
  {name: 'shared Memory not constructible', host: {webAssembly: engineWithout([], {sharedMemory: false})}, expected: 'simd128', missing: ['shared-memory']},
  {name: 'no SharedArrayBuffer', host: {sharedArrayBuffer: null}, expected: 'simd128', missing: ['shared-memory']},
  {name: 'no SIMD and no atomics', host: {webAssembly: engineWithout(['simd128', 'atomics'])}, expected: 'mvp'},
  {name: 'validate throws', host: {webAssembly: {validate() { throw new Error('engine refused'); }, Memory: WebAssembly.Memory}}, expected: 'mvp'},
  {name: 'no WebAssembly feature at all', host: {webAssembly: {validate: () => false, Memory: class { constructor() { throw new TypeError('no'); } }}, crossOriginIsolated: false}, expected: 'mvp'},
];

for (const scenario of SCENARIOS) {
  test(`forced-missing feature (${scenario.name}) selects ${scenario.expected} and never loads an incompatible module`, async () => {
    const manifest = await bundleView('add');
    assert.equal(selectFeatureSet(manifest, scenario.host).feature_set, scenario.expected);
    const loaded = [];
    let output = '';
    const {instance, selection} = await instantiateFeatureSet(manifest, async name => { loaded.push(name); return loader(name); }, {...scenario.host, output: text => { output += text; }});
    assert.equal(selection.feature_set, scenario.expected);
    assert.deepEqual(loaded, [scenario.expected], 'only the selected artifact is fetched');
    assert.equal(instance.call('add', [40n, 2n]), 42n);
    if (scenario.missing) assert.deepEqual(selection.rejected.find(r => r.feature_set === 'threads')?.missing, scenario.missing);
    assert.equal(PREFERENCE.at(-1), 'mvp');
  });
}

const SCALAR_HOST = {webAssembly: {validate: () => false, Memory: class { constructor() { throw new TypeError('no'); } }}, crossOriginIsolated: false};

test('scalar fallback is deterministic across repeated selection', async () => {
  const manifest = await bundleView('add');
  const host = SCALAR_HOST;
  const first = selectFeatureSet(manifest, host);
  for (let i = 0; i < 5; i++) assert.deepEqual(selectFeatureSet(manifest, host), first);
  assert.deepEqual(first.rejected.map(r => r.feature_set), ['threads', 'simd128']);
  assert.deepEqual(first.rejected[0].missing, ['atomics', 'bulk-memory', 'cross-origin-isolated', 'shared-memory']);
  assert.deepEqual(first.rejected[1].missing, ['simd128']);
});

test('a candidate that passes its probes but fails engine validation falls back', async () => {
  const manifest = await bundleView('add');
  const probeHexes = new Set(Object.values(PROBES));
  const engine = {
    validate: bytes => probeHexes.has(Buffer.from(bytes).toString('hex')),
    Memory: WebAssembly.Memory,
  };
  const {selection} = await instantiateFeatureSet(manifest, loader, {webAssembly: engine, output() {}});
  assert.equal(selection.feature_set, 'mvp');
  assert.deepEqual(selection.rejected.map(r => [r.feature_set, ...r.missing]), [['threads', 'engine-validation'], ['simd128', 'engine-validation']]);
});

function replaced(manifest, bytes, name = 'mvp') {
  const forged = clone(manifest);
  const entry = forged.entries.find(e => e.feature_set === name);
  entry.package.module.sha256 = sha256(bytes);
  return forged;
}

for (const name of ['simd-opcode', 'atomic-opcode', 'bulk-memory-opcode', 'shared-memory-flag', 'memory64-flag', 'sign-extension-opcode']) {
  test(`baseline mutated with ${name} is rejected even with a matching digest`, async () => {
    const manifest = await bundleView('add');
    const mutant = await read(`mutants/${name}.wasm`);
    const forged = replaced(manifest, mutant);
    // A host with no optional feature reaches the baseline, which must reject the mutant itself.
    await assert.rejects(instantiateFeatureSet(forged, async load => load === 'mvp' ? mutant : loader(load), {...SCALAR_HOST, output() {}}), /F001/);
    // And so does the standalone inspector gate that the loader applies.
    assert.throws(() => assertFeatureSet(inspectModule(mutant), 'mvp'), /F001/);
  });
}

test('the engine alone would accept a baseline with a SIMD opcode; the loader does not', async () => {
  const mutant = await read('mutants/simd-opcode.wasm');
  assert.equal(WebAssembly.validate(mutant), true);
  const manifest = await bundleView('add');
  const forged = replaced(manifest, mutant);
  await assert.rejects(instantiateFeatureSet(forged, async load => load === 'mvp' ? mutant : loader(load), {...SCALAR_HOST, output() {}}), /F001: mvp module uses optional features outside its feature set: simd128/);
  // The same bytes are legal under the simd128 set's allowance; only the baseline forbids them.
  assertFeatureSet(inspectModule(mutant), 'simd128');
});

test('selection refuses forged requirements, duplicate sets and a missing baseline', async () => {
  const manifest = await bundleView('add');
  const weakened = clone(manifest);
  weakened.entries[2].requires = weakened.entries[2].requires.filter(r => r !== 'cross-origin-isolated');
  assert.throws(() => selectFeatureSet(weakened), /F003.*requirements differ/);
  const unknown = clone(manifest);
  unknown.entries[1].feature_set = 'gc';
  assert.throws(() => selectFeatureSet(unknown), /F004: unknown/);
  const noBaseline = clone(manifest);
  noBaseline.entries.shift();
  assert.throws(() => selectFeatureSet(noBaseline), /baseline/);
  const duplicate = clone(manifest);
  duplicate.entries[1] = clone(duplicate.entries[0]);
  assert.throws(() => selectFeatureSet(duplicate), /duplicate/);
  // Strict manifest-level refusals (memory64, unknown fields, bad requirements) live in web-manifest.test.mjs.
});

test('observed-feature declarations must match the module and custom sections must fit the set', async () => {
  const manifest = await bundleView('add');
  const lying = clone(manifest);
  lying.entries[2].observed_features = ['atomics', 'shared-memory'];
  await assert.rejects(instantiateFeatureSet(lying, loader, {output() {}}), /observed-feature declaration differs/);
  // A simd128 module relabeled as the baseline carries target_features the baseline forbids.
  const simd = await readModule('add', 'simd128');
  const relabeled = replaced(manifest, simd);
  await assert.rejects(instantiateFeatureSet(relabeled, async load => load === 'mvp' ? simd : loader(load), {...SCALAR_HOST, output() {}}), /F002/);
  // A threads module is no simd module.
  const threads = await readModule('add', 'threads');
  assert.throws(() => assertFeatureSet(inspectModule(threads), 'simd128'), /F001/);
  const baseline = inspectModule(await readModule('add', 'mvp'));
  assert.throws(() => assertFeatureSet(baseline, 'threads'), /lacks required/);
});

test('loader admits optional feature sets only for the scalar and resource schema 1 ABIs', async () => {
  const resource = await bundleView('buffers');
  assert.deepEqual(resource.entries.map(e => e.feature_set), ['mvp', 'simd128']);
  const threadsForResource = clone(resource.entries[0].package);
  threadsForResource.feature_set = 'threads';
  const bytes = await readModule('buffers', 'mvp');
  await assert.rejects(instantiatePackage(threadsForResource, bytes, {output() {}}), /invalid feature\/memory contract/);
  const recordPackage = clone(resource.entries[0].package);
  recordPackage.schema_version = 2;
  recordPackage.feature_set = 'simd128';
  await assert.rejects(instantiatePackage(recordPackage, bytes, {output() {}}));
  const entry = resource.entries[1];
  let output = '';
  const {instance, selection} = await instantiateFeatureSet(resource, async name => readModule('buffers', name), {output: text => { output += text; }});
  assert.equal(selection.feature_set, 'simd128');
  instance.call('main', []);
  assert.equal(output, '10\n4\n4\n');
  assert.equal(entry.observed_features.length, 0);
});

test('a threads module cannot be instantiated without its shared memory declaration', async () => {
  const manifest = await bundleView('add');
  const entry = manifest.entries[2];
  const threads = await readModule('add', 'threads');
  const asMvp = clone(entry.package);
  asMvp.feature_set = 'mvp';
  await assert.rejects(instantiatePackage(asMvp, threads, {output() {}}), /undeclared Wasm host import/);
  const instance = await instantiatePackage(entry.package, threads, {output() {}});
  assert.equal(instance.call('add', [5n, 6n]), 11n);
});
