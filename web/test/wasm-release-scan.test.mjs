import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync, realpathSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {PROFILE_PINS, scanReleaseArtifact, describeModule, validateDeclarations} from '../wasm-binary.mjs';
import {instantiatePackage} from '../wasm-runtime.mjs';
import {buildArtifacts, sharedArtifacts} from '../abi/artifacts.mjs';
import * as HOST from '../host-authorities.mjs';
import {build, embed} from '../abi/derive-profile-pins.mjs';
import {corpus} from '../abi/release-mutants.mjs';
import {compilerPath} from './support.mjs';
const SHARED = process.env.KHAN_SHARED_FIXTURES;

// P009-T01/T02: per-profile pin records agree with the artifacts the production compiler emits, and the consolidated release
// scan rejects one injected defect per class on every implemented profile and feature set. The same corpus is read by the
// Rust scan (khan/tests/wasm_release_scan.rs).
const abi = new URL('../abi/', import.meta.url);
const catalog = JSON.parse(readFileSync(new URL('profile-catalog.json', abi), 'utf8'));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
let built;
const artifacts = () => built ??= buildArtifacts(compilerPath(), catalog);
const byId = id => artifacts().find(item => item.entry.id === id);
const cases = () => corpus(artifacts());

test('the pin file, the generated block in wasm-binary.mjs and the compiler artifacts agree', () => {
  const committed = JSON.parse(readFileSync(new URL('wasm-profile-pins.json', abi), 'utf8'));
  const fresh = build(compilerPath(), catalog, {shared: SHARED, previous: committed});
  assert.deepEqual(Object.keys(fresh).sort(), Object.keys(committed).sort());
  assert.deepEqual(fresh, committed, 'wasm-profile-pins.json differs from a fresh derivation: rerun derive-profile-pins.mjs --write and review the diff');
  assert.deepEqual(PROFILE_PINS, committed);
  const binary = readFileSync(fileURLToPath(new URL('../wasm-binary.mjs', import.meta.url)), 'utf8');
  assert.equal(embed(binary, committed), binary);
});

test('the pins name every implemented profile, feature set, error table and lifecycle state', () => {
  assert.deepEqual(Object.keys(PROFILE_PINS.profiles).sort(), ['copy-records-wasm-0', 'khan-shared-wasm32-checked-atomic-v1', 'khan-shared-wasm32-checked-local-v1', 'lexical-octets-wasm-v1', 'owning-records-wasm-0', 'partial-records-wasm-0', 'resource-wasm-0', 'returned-loans-wasm-v2', 'scalar-wasm-0', 'text-bytes-wasm-0']);
  assert.deepEqual(Object.keys(PROFILE_PINS.profiles['scalar-wasm-0'].feature_sets), ['mvp', 'simd128', 'threads']);
  assert.deepEqual(Object.keys(PROFILE_PINS.profiles['resource-wasm-0'].feature_sets), ['mvp', 'simd128']);
  assert.equal(PROFILE_PINS.error_table_sha256, sha256(readFileSync(new URL('../bindings/error-table.json', import.meta.url))));
  const schema = JSON.parse(readFileSync(new URL('../bindings/abi-schema.json', import.meta.url), 'utf8'));
  assert.deepEqual(PROFILE_PINS.lifecycle.states, schema.states);
  for (const profile of Object.values(PROFILE_PINS.profiles)) assert.equal(profile.memory_ceiling_bytes, profile.kind === 'shared' ? profile.memory_contract.maximum_pages * 65536 : 16777216);
  const rust = readFileSync(fileURLToPath(new URL('../../src/wasm_features.rs', import.meta.url)), 'utf8');
  const list = /pub const CUSTOM_SECTIONS: \[&str; 3\] = \[([^\]]+)\]/.exec(rust)[1].match(/"([^"]+)"/g).map(item => item.slice(1, -1)).sort();
  const rules = PROFILE_PINS.release_scan.custom_sections;
  assert.deepEqual([...new Set([...rules.all, ...rules.simd128, ...rules.threads])].sort(), list, 'JavaScript and Rust custom-section allowlists agree');
});

test('every real artifact passes the release gate and exports exactly its declared functions plus its pinned fixed exports', () => {
  assert.equal(artifacts().length, catalog.entries.length);
  for (const {entry, manifest, bytes} of artifacts()) {
    const report = scanReleaseArtifact(bytes, manifest, {release: true});
    const declared = Object.values(manifest.functions).map(f => f.export);
    const pin = PROFILE_PINS.profiles[manifest.abi_version].feature_sets[manifest.feature_set];
    assert.deepEqual([...report.exports].sort(), [...declared, ...pin.exports.map(e => e.name)].sort(), `${entry.id}: export list equals declared + pinned`);
    const module = describeModule(bytes);
    assert.equal(module.hasStart, false, entry.id);
    assert.ok(module.customSections.every(s => ['khan.abi', 'name', 'target_features'].includes(s.name)), entry.id);
  }
});

test('each injected defect class is rejected with its code on every profile and feature set; clean artifacts pass', () => {
  const all = cases().filter(item => item.engines.includes('js'));
  const rejected = new Set(), accepted = [];
  for (const item of all) {
    const {manifest} = byId(item.id.split(':')[0]);
    let code = null;
    try { scanReleaseArtifact(item.bytes, manifest, {release: item.release, hostPaths: item.hostPaths}); } catch (error) { code = error.code ?? `unexpected ${error.message}`; }
    assert.equal(code, item.expect, `${item.id}`);
    if (item.expect) rejected.add(item.defect); else accepted.push(item.id);
  }
  assert.ok(rejected.size >= 30, `defect classes ${rejected.size}`);
  assert.ok(accepted.length >= 20);
  const codes = new Set(all.map(item => item.expect).filter(Boolean));
  assert.deepEqual([...codes].sort(), ['F020', 'F021', 'F022', 'F023', 'F024', 'F025', 'F026']);
  const combos = new Set(artifacts().map(({manifest}) => `${manifest.abi_version}/${manifest.feature_set}`));
  assert.equal(combos.size, 11);
  for (const defect of ['clean-release', 'memory-maximum-above-ceiling', 'extra-function-export', 'start-section', 'debug-info-section', 'host-path-in-custom-section']) {
    const covered = new Set(all.filter(item => item.defect === defect).map(item => `${item.profile}/${item.featureSet}`));
    assert.deepEqual([...covered].sort(), [...combos].sort(), defect);
  }
});

test('controls: the same bytes pass without the defect option, and the loader gate does not demand pinned presence', () => {
  const all = cases();
  const find = id => all.find(item => item.id === id);
  const {manifest} = byId('scalar-mvp');
  assert.doesNotThrow(() => scanReleaseArtifact(find('scalar-mvp:build-directory-control').bytes, manifest));
  assert.throws(() => scanReleaseArtifact(find('scalar-mvp:build-directory-in-artifact').bytes, manifest, {hostPaths: ['/srv/ci-7731/']}), {code: 'F022'});
  assert.doesNotThrow(() => scanReleaseArtifact(find('scalar-mvp:fixed-export-missing-loader').bytes, manifest));
  assert.throws(() => scanReleaseArtifact(find('scalar-mvp:fixed-export-missing-loader').bytes, manifest, {release: true}), {code: 'F020'});
  assert.throws(() => scanReleaseArtifact(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]), {...manifest, abi_version: 'scalar-wasm-99'}), {code: 'F020'});
  assert.throws(() => scanReleaseArtifact(find('scalar-mvp:clean-loader').bytes, {...manifest, feature_set: 'avx512'}), {code: 'F020'});
});

test('the loader rejects every defect before any Wasm executes; classes the legacy validator ignored now carry the scan code', async () => {
  const sample = cases().filter(item => item.engines.includes('js') && item.expect && !item.release && item.hostPaths.length === 0 && item.id.startsWith('scalar-mvp:'));
  assert.ok(sample.length >= 25, String(sample.length));
  const original = WebAssembly.instantiate;
  let instantiations = 0;
  WebAssembly.instantiate = function (...args) { instantiations += 1; return original.apply(this, args); };
  const scanCoded = [];
  try {
    for (const item of sample) {
      const {manifest} = byId('scalar-mvp');
      const mutated = {...manifest, module: {...manifest.module, sha256: sha256(item.bytes)}};
      let output = '';
      let failure;
      try { await instantiatePackage(mutated, item.bytes, {output: text => { output += text; }}); } catch (error) { failure = error; }
      assert.ok(failure, `${item.id}: the loader accepted a defective artifact`);
      assert.equal(output, '', `${item.id}: output before rejection`);
      if (failure.code) { assert.equal(failure.code, item.expect, item.id); scanCoded.push(item.defect); }
    }
  } finally { WebAssembly.instantiate = original; }
  assert.equal(instantiations, 0, 'no module was instantiated');
  for (const defect of ['debug-info-section', 'source-map-url', 'external-debug-info', 'unlisted-custom-section', 'host-path-in-custom-section', 'memory-maximum-below-ceiling', 'extra-function-export', 'extra-global-export', 'undeclared-table-export']) assert.ok(scanCoded.includes(defect), `${defect} is rejected by the scan, not by older checks`);
});

test('real artifacts of the legacy-validated profiles are still admitted by the loader', async () => {
  for (const id of ['scalar-mvp', 'scalar-simd128', 'resource-mvp']) {
    const {manifest, bytes} = byId(id);
    let output = '';
    const runtime = await instantiatePackage(manifest, bytes, manifest.feature_set === 'threads' ? undefined : {output: text => { output += text; }});
    runtime.dispose();
    assert.equal(output, '', id);
  }
});

test('legacy declaration validation is unchanged for the same artifacts', () => {
  const {manifest, bytes} = byId('scalar-mvp');
  const functions = new Map(Object.entries(manifest.functions));
  assert.doesNotThrow(() => validateDeclarations(bytes, manifest, functions));
});

// ---------- web-dist and host-authority pins ----------
test('the web-dist pin record carries the host-authority registry and the exact manifest sections', () => {
  const pins = PROFILE_PINS.web_dist;
  assert.equal(pins.manifest.kind, 'khan-web-manifest');
  assert.equal(pins.host_registry.profile, HOST.HOST_PROFILE);
  assert.deepEqual(pins.host_registry.authorities, [...HOST.AUTHORITIES]);
  assert.deepEqual(Object.keys(pins.host_registry.imports).sort(), Object.keys(HOST.IMPORT_REGISTRY).sort());
  assert.ok(Object.values(pins.host_registry.imports).every(entry => pins.host_registry.authorities.includes(entry.authority)));
  assert.ok(pins.host_registry.forbidden.every(name => !(name in pins.host_registry.imports)), 'no forbidden import is registered');
  assert.deepEqual(pins.authorities.targets, ['cpu-only', 'webgpu']);
  assert.deepEqual(pins.authorities.granted_vocabulary, ['output.print', 'resource.host-buffers']);
  assert.deepEqual(pins.gpu.shader_keys, ['bindings', 'entry', 'fallback_entry', 'reflection', 'wgsl', 'workgroup_size']);
  assert.deepEqual(pins.custom_sections.allowlist, PROFILE_PINS.release_scan.custom_sections.all.concat(['target_features']).sort());
  assert.ok(pins.manifest.top_level_keys.includes('authorities') && pins.manifest.top_level_keys.includes('gpu'));
});

// ---------- schema-8 shared profiles (artifacts of tools/test_shared_wasm_runtime.py; KHAN_SHARED_FIXTURES names their directory) ----------
const sharedAbsent = !SHARED && 'KHAN_SHARED_FIXTURES is not set: run `python3 khan/tools/test_shared_wasm_runtime.py --out <dir>` and point the variable at it';

test('shared artifacts pass the release gate with no build-host path and the pinned fixed exports', {skip: sharedAbsent}, () => {
  const checkout = realpathSync(fileURLToPath(new URL('../..', import.meta.url))).replace(/\/$/, '');
  const repo = realpathSync(fileURLToPath(new URL('../../..', import.meta.url))).replace(/\/$/, '');  // the directory holding the checkout
  const real = [...new Set([process.env.HOME, `${process.env.HOME}/.rustup`, `${process.env.HOME}/.cargo`, checkout, checkout.replace(/^\/data/, ''), repo, repo.replace(/^\/data/, '')].filter(path => path && path.length > 4))];
  const found = sharedArtifacts(SHARED);
  assert.equal(found.length, 4);
  for (const {entry, manifest, bytes} of found) {
    const report = scanReleaseArtifact(bytes, manifest, {release: true, hostPaths: real});
    const declared = Object.values(manifest.functions).map(f => f.export);
    const pin = PROFILE_PINS.profiles[manifest.abi_version].feature_sets[manifest.feature_set];
    assert.deepEqual([...report.exports].sort(), [...declared, ...pin.exports.map(e => e.name)].sort(), entry.id);
    const module = describeModule(bytes);
    assert.equal(module.hasStart, manifest.memory.shared, `${entry.id}: only the Atomic profile carries its TLS initializer start section`);
  }
});

test('every injected defect on a shared artifact is rejected with its code; the Atomic start section is part of its pin', {skip: sharedAbsent}, () => {
  const found = sharedArtifacts(SHARED);
  const all = corpus(found).filter(item => item.engines.includes('js'));
  const classes = new Set();
  for (const item of all) {
    const {manifest} = found.find(a => a.entry.id === item.id.split(':')[0]);
    let code = null;
    try { scanReleaseArtifact(item.bytes, manifest, {release: item.release, hostPaths: item.hostPaths}); } catch (error) { code = error.code ?? `unexpected ${error.message}`; }
    assert.equal(code, item.expect, item.id);
    if (item.expect) classes.add(item.defect);
  }
  assert.ok(classes.size >= 30, `defect classes ${classes.size}`);
  assert.ok(!all.some(item => item.id.startsWith('shared-atomic') && item.defect === 'start-section'), 'no start-section mutant exists where the profile allows one');
  const atomic = found.find(a => a.entry.id === 'shared-atomic');
  const wrongFeature = {...atomic.manifest, memory: {...atomic.manifest.memory, maximum_pages: 2048}};
  assert.throws(() => scanReleaseArtifact(atomic.bytes, wrongFeature, {}), {code: 'F023'});
  const local = found.find(a => a.entry.id === 'shared-local');
  const source = local.manifest.sources[0].name;
  assert.doesNotThrow(() => scanReleaseArtifact(local.bytes, local.manifest, {release: true}), 'a user-given absolute source name is bound by the contract, not a build-host leak');
  assert.throws(() => scanReleaseArtifact(local.bytes, local.manifest, {release: true, hostPaths: [source.slice(0, source.lastIndexOf('/') + 1)]}), {code: 'F022'}, 'an explicit host path still catches the same bytes');
});
