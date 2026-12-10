import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync, readdirSync} from 'node:fs';
import {scenarioSpecs, UNMEASURED_GATES, WEBGPU_FLAGS} from '../qualification/run-webgpu.mjs';

// The WebGPU execution receipts (`khan/evidence/web/webgpu-wgsl/`) are retained observations. This test checks the case
// lists the runner generates and that every receipt is internally consistent, claims nothing and never turns an
// unavailable adapter into a pass. Browser launches belong to `qualification/run-webgpu.mjs`, not to this test.
const directory = new URL('../../evidence/web/webgpu-wgsl/', import.meta.url);
const read = name => JSON.parse(readFileSync(new URL(name, directory), 'utf8'));

test('scenario specs are deterministic and cover every collision distribution, extent class and fault shape', () => {
  const a = scenarioSpecs(), b = scenarioSpecs();
  assert.deepEqual(a, b);
  const distributions = new Set(a.histogram.map(spec => spec.distribution));
  assert.deepEqual([...distributions].sort(), ['all-on-one', 'round-robin', 'skewed', 'two-hot', 'uniform']);
  assert.ok(a.histogram.some(spec => spec.length === 0 && spec.bins > 0) && a.histogram.some(spec => spec.length > 0 && spec.bins === 0) && a.histogram.some(spec => spec.length === 1048573));
  assert.ok(a.histogram.some(spec => spec.plant?.length >= 3), 'a multi-fault case checks the minimum failing index');
  assert.deepEqual(a.atomic.map(family => family.kernel), ['atomic_histogram', 'atomic_scatter_add_u32', 'atomic_scatter_add_i32']);
  for (const family of a.atomic) {
    assert.ok(family.faults.some(fault => fault.plant.length === 3 && fault.expectLane === 524287));
    for (const fault of family.faults) for (const [position, value] of fault.plant) assert.ok(position < fault.length && value >= fault.bins);
  }
  assert.ok(a.atomic[0].faults.some(fault => fault.bins === 0 && fault.hostResolved));
  assert.equal(new Set(a.histogram.map(spec => spec.id)).size, a.histogram.length, 'ids are unique (they name package files)');
  assert.ok(WEBGPU_FLAGS.includes('--enable-unsafe-webgpu'), 'the flag set that makes a run experimental is named');
  assert.ok(UNMEASURED_GATES.some(gate => gate.id === 'performance-and-timing'));
});

test('retained WebGPU receipts are consistent, flagged experimental, claim nothing and never pass without an adapter', () => {
  const index = read('index.json');
  assert.equal(index.kind, 'khan-browser-webgpu-wgsl-index');
  assert.equal(index.qualification, 'not-qualified'); assert.equal(index.publication_authorized, false);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  let executed = 0;
  for (const entry of index.receipts) {
    const receipt = read(entry.file);
    assert.equal(receipt.kind, 'khan-browser-webgpu-wgsl-receipt');
    assert.equal(receipt.qualification, 'not-qualified'); assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.status, entry.status);
    if (receipt.status === 'unmeasured') { assert.ok(receipt.reason); assert.equal(receipt.rows, undefined); continue; }
    assert.equal(receipt.inputs.scenarios_sha256, index.scenarios_sha256);
    assert.deepEqual(receipt.unexpected_loopback_requests, []);
    if (receipt.status === 'adapter-unavailable') {
      assert.equal(receipt.adapter.available, false); assert.ok(receipt.adapter.reason); assert.equal(receipt.rows.length, 0);
      assert.ok(receipt.typed_refusals.length > 0 && receipt.typed_refusals.every(row => row.status === 'passed' && ['GPU_UNAVAILABLE', 'ADAPTER_UNAVAILABLE'].includes(row.observed)));
      continue;
    }
    executed++;
    assert.equal(receipt.experimental, true, 'WebGPU ran behind command-line flags');
    assert.ok(receipt.flags.includes('--enable-unsafe-webgpu'));
    assert.equal(receipt.adapter.available, true); assert.ok(receipt.adapter.vendor !== undefined && !('description' in receipt.adapter) && !('device' in receipt.adapter), 'only coarse fields are recorded');
    assert.ok(['sw-adapter', 'hardware-or-driver-reported'].includes(receipt.adapter_kind));
    for (const family of ['dist', 'atomic', 'atomic-fault', 'canary', 'histogram', 'histogram-fault']) assert.ok(receipt.counts[family]?.passed + receipt.counts[family]?.failed > 0, `${entry.file} lacks ${family}`);
    const total = Object.values(receipt.counts).reduce((sum, count) => sum + count.passed + count.failed, 0);
    assert.equal(total, receipt.rows.length);
    assert.equal(receipt.failures.length, Object.values(receipt.counts).reduce((sum, count) => sum + count.failed, 0));
    assert.equal(receipt.status, receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures');
    assert.ok(receipt.rows.filter(row => row.family === 'canary').length >= 2 && receipt.rows.filter(row => row.family === 'canary').every(row => row.status === 'passed'), 'comparison canaries detected their planted defects');
    // Fault rows carry the exact minimum lane and the invalidation observation.
    for (const row of receipt.rows.filter(row => row.family.endsWith('fault') && row.gotCode)) assert.ok(row.outputsInvalidAfterFault === true || row.hostResolved === true || row.outputsInvalidAfterFault === undefined);
    assert.ok(receipt.rows.some(row => row.length >= 1000000 && row.status === 'passed'), 'a million-lane collision case ran');
    assert.ok(receipt.typed_refusals.some(row => row.id === 'feature-khan-absent-feature-refused' && row.status === 'passed' && row.observed === 'FEATURE_UNAVAILABLE'));
    if (entry.profile_id.endsWith('sw-adapter')) assert.equal(receipt.adapter_kind, 'sw-adapter');
  }
  assert.ok(executed >= 2, 'at least two engines executed on a WebGPU adapter');
  for (const id of ['safari-ios-android-windows-macos-hosts', 'non-nvidia-adapters', 'performance-and-timing', 'device-loss-and-memory-pressure']) assert.ok(index.unmeasured_gates.some(gate => gate.id === id), id);
});
