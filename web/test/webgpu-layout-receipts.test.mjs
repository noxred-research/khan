import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync, readdirSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {scenarioSpecs} from '../qualification/run-webgpu-layout.mjs';
import {DEFAULT_LIMITS, exceedsDefaults, limitProfile, zeroComputeLimits} from '../device-limits.mjs';
import {compilerPath} from './support.mjs';

// Retained real-browser receipts of the layout and emitted-bytes runs (`khan/evidence/web/webgpu-layout`, `webgpu-emitted`).
// This test checks their consistency and that nothing is claimed; the browsers are launched by the qualification runners.
const directories = {
  layout: {url: new URL('../../evidence/web/webgpu-layout/', import.meta.url), kind: 'khan-browser-webgpu-layout-receipt', index: 'khan-browser-webgpu-layout-index'},
  emitted: {url: new URL('../../evidence/web/webgpu-emitted/', import.meta.url), kind: 'khan-browser-webgpu-emitted-receipt', index: 'khan-browser-webgpu-emitted-index'},
};
const read = (directory, name) => JSON.parse(readFileSync(new URL(name, directory.url), 'utf8'));

test('layout scenario specs are fixed and cover both address spaces with runtime arrays', () => {
  const a = scenarioSpecs(), b = scenarioSpecs();
  assert.deepEqual(a, b);
  assert.equal(a.cases.length, 240);
  assert.equal(new Set(a.cases.map(c => `${c.space}/${c.seed}`)).size, 240);
  assert.ok(a.cases.some(c => c.runtime) && a.cases.every(c => !c.runtime || c.space === 'storage'));
});

for (const [family, directory] of Object.entries(directories)) {
  test(`${family} receipts are consistent, experimental, claim nothing and executed on a real adapter`, () => {
    const index = read(directory, 'index.json');
    assert.equal(index.kind, directory.index);
    assert.equal(index.qualification, 'not-qualified'); assert.equal(index.publication_authorized, false);
    const files = readdirSync(directory.url).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
    assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
    let executed = 0;
    for (const entry of index.receipts) {
      const receipt = read(directory, entry.file);
      assert.equal(receipt.kind, directory.kind);
      assert.equal(receipt.qualification, 'not-qualified'); assert.equal(receipt.publication_authorized, false);
      assert.equal(receipt.status, entry.status);
      assert.equal(receipt.experimental, true, 'command-line WebGPU flags make every run experimental');
      assert.ok(receipt.flags.includes('--enable-unsafe-webgpu'));
      assert.equal(receipt.inputs.scenarios_sha256, index.scenarios_sha256);
      assert.deepEqual(receipt.unexpected_loopback_requests, []);
      assert.equal(receipt.status, 'observed-all-passed', `${entry.file}: ${JSON.stringify(receipt.failures?.slice(0, 2))}`);
      assert.deepEqual(receipt.failures, []);
      assert.ok(receipt.rows.length > 0 && receipt.rows.every(row => row.status === 'passed'));
      for (const [name, count] of Object.entries(receipt.counts)) assert.equal(count.failed, 0, name);
      if (receipt.adapter_kind === 'sw-adapter') assert.ok(receipt.engine.source.includes('swiftshader') || receipt.adapter.isFallbackAdapter);
      executed++;
    }
    assert.ok(executed >= 4);
    assert.ok(index.unmeasured_gates.some(gate => gate.id === 'safari-ios-android-windows-macos-hosts'));
  });
}

test('layout receipts: every generated roundtrip, zero-length fixture and compiler negative control passed on each engine', () => {
  const index = read(directories.layout, 'index.json');
  for (const entry of index.receipts) {
    const receipt = read(directories.layout, entry.file);
    assert.equal(receipt.counts.roundtrip.passed + receipt.counts['schema-refusal'].passed, 240, entry.file);
    assert.ok(receipt.counts.roundtrip.passed >= 220 && receipt.counts['schema-refusal'].passed <= 20);
    assert.equal(receipt.counts['zero-length'].passed, 4);
    const names = new Set(receipt.rows.filter(row => row.family === 'negative-control').map(row => row.id));
    for (const id of ['f64-scalar', 'i64-scalar', 'u64-scalar', 'bool-in-storage', 'f16-without-enable', 'syntax-error']) {
      assert.ok(names.has(id), id);
      assert.equal(receipt.rows.find(row => row.id === id).rejected, true, `${id} must be refused by the browser compiler`);
    }
    assert.ok(Array.isArray(receipt.wgsl_language_features), 'the relaxed-layout language feature set is recorded, never assumed');
    assert.match(receipt.layout_digests_sha256, /^[0-9a-f]{64}$/);
    assert.equal(receipt.rows.find(row => row.id === 'binding-smaller-than-minimum-refused').observed, 'validation-error');
  }
});

test('emitted-bytes receipts: every default-profile shader compiled on a device with exactly the default limits', () => {
  const index = read(directories.emitted, 'index.json');
  assert.equal(index.shader_count, 45);
  for (const entry of index.receipts) {
    const receipt = read(directories.emitted, entry.file);
    assert.equal(receipt.counts['default-limits-pipelines'].passed + (receipt.counts['raised-profile-observation']?.passed ?? 0), 45);
    assert.equal(receipt.counts.naga.passed, 45);
    assert.equal(receipt.counts['mutant-control'].passed, 1);
    assert.equal(receipt.granted_default_limits.maxComputeInvocationsPerWorkgroup, DEFAULT_LIMITS.maxComputeInvocationsPerWorkgroup);
    assert.deepEqual(receipt.inputs, {...receipt.inputs, shader_count: 45});
  }
});

test('default-limit profile classification and the zero-compute-limit predicate', () => {
  assert.equal(limitProfile({maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxStorageBuffersPerShaderStage: 8}), 'default');
  assert.deepEqual(exceedsDefaults({maxComputeInvocationsPerWorkgroup: 512, maxStorageBuffersPerShaderStage: 9, maxUniformBufferBindingSize: 16}), ['maxComputeInvocationsPerWorkgroup', 'maxStorageBuffersPerShaderStage']);
  assert.equal(limitProfile({maxComputeWorkgroupStorageSize: 16385}), 'raised');
  assert.deepEqual(exceedsDefaults({maxNoSuchLimit: 1}), ['maxNoSuchLimit'], 'unknown limit names are reported, not ignored');
  assert.deepEqual(exceedsDefaults({maxBindGroups: Number.NaN}), ['maxBindGroups']);
  assert.deepEqual(exceedsDefaults({minStorageBufferOffsetAlignment: 128}), ['minStorageBufferOffsetAlignment'], 'alignment limits are minimums the other way');
  assert.deepEqual(zeroComputeLimits({...DEFAULT_LIMITS}), []);
  assert.deepEqual(zeroComputeLimits({...DEFAULT_LIMITS, maxComputeInvocationsPerWorkgroup: 0, maxComputeWorkgroupSizeX: 0}), ['maxComputeWorkgroupSizeX', 'maxComputeInvocationsPerWorkgroup']);
  assert.deepEqual(zeroComputeLimits({}), ['maxComputeWorkgroupSizeX', 'maxComputeWorkgroupSizeY', 'maxComputeWorkgroupSizeZ', 'maxComputeInvocationsPerWorkgroup', 'maxComputeWorkgroupsPerDimension', 'maxComputeWorkgroupStorageSize']);
});

test('the WGSL emitter refuses every 8-byte scalar buffer before emitting a shader', () => {
  const work = mkdtempSync(join(tmpdir(), 'khan-wide-'));
  try {
    for (const type of ['i64', 'u64', 'f64']) {
      const file = join(work, `${type}.kh`);
      writeFileSync(file, `kernel wide(in a Buffer<${type}>, inout c Buffer<${type}>) { c gpu.index a gpu.index gpu.load gpu.store }\n`);
      const result = spawnSync(compilerPath(), ['build', file, '--target', 'webgpu-wgsl', '-o', join(work, `${type}.wgsl`)], {encoding: 'utf8'});
      assert.notEqual(result.status, 0, `${type} was accepted`);
      assert.match(result.stderr, /E0503: GPU storage supports only Buffer<f32\/i32\/u32>/);
    }
    assert.deepEqual(readdirSync(work).filter(name => name.endsWith('.wgsl')), [], 'no shader bytes exist for a refused scalar');
  } finally { rmSync(work, {recursive: true, force: true}); }
});
