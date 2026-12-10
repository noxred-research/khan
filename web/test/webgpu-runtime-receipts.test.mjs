import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync, readdirSync} from 'node:fs';

// Retained real-browser receipts of the production GpuRuntime (`khan/evidence/web/webgpu-runtime`, P010-T03/T04/T06). The
// test checks consistency, that nothing is claimed and that every row the plan names was executed and passed on each engine.
const directory = new URL('../../evidence/web/webgpu-runtime/', import.meta.url);
const read = name => JSON.parse(readFileSync(new URL(name, directory), 'utf8'));
const PATHS = ['saxpy', 'copy', 'scatter', 'histogram', 'transpose', 'matmul', 'softmax'];
const PATH_ROWS = ['normal-and-lease-blocks-host-access', 'ignored-job-keeps-its-lease-until-completion', 'cancel-before-submit-leaves-no-valid-partial-output', 'cancel-after-submit-never-reports-partial-success', 'device-loss-fails-closed-and-recovery-continues-the-generation', 'foreign-disposed-and-destroyed-handles-reject'];

test('runtime receipts: consistent, experimental, claim nothing, every named row executed and passed on each engine', () => {
  const index = read('index.json');
  assert.equal(index.kind, 'khan-browser-webgpu-runtime-index');
  assert.equal(index.qualification, 'not-qualified'); assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.families, ['t03', 't04', 't06']);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  assert.ok(files.length >= 4);
  for (const entry of index.receipts) {
    const receipt = read(entry.file);
    assert.equal(receipt.kind, 'khan-browser-webgpu-runtime-receipt');
    assert.equal(receipt.qualification, 'not-qualified'); assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.experimental, true); assert.ok(receipt.flags.includes('--enable-unsafe-webgpu'));
    assert.equal(receipt.inputs.scenarios_sha256, index.scenarios_sha256);
    assert.deepEqual(receipt.unexpected_loopback_requests, []);
    assert.equal(receipt.status, 'observed-all-passed', `${entry.file}: ${JSON.stringify(receipt.failures?.slice(0, 2))}`);
    assert.deepEqual(receipt.failures, []);
    const ids = new Set(receipt.rows.map(row => `${row.family}/${row.id}`));
    for (const row of receipt.rows) assert.equal(row.status, 'passed', `${row.family}/${row.id}`);
    const need = id => assert.ok(ids.has(id), `${entry.file} lacks ${id}`);
    for (const path of PATHS) for (const row of PATH_ROWS) need(`t04-${path}/${row}`);
    for (const path of ['scatter', 'histogram']) need(`t04-${path}/fault-invalidates-the-output-and-a-clean-run-recovers`);
    for (const id of ['t03-saxpy/end-to-end-exact-buffers-scopes-and-limit-log', 't03-limits/dispatch-bound-follows-granted-limit', 't03-adapter-kind/fallback-true', 't03-adapter-kind/fallback-false', 't03-adapter-kind/withheld',
      't03-lost/device-already-lost-at-creation', 't03-lost/lost-observer-registered-before-first-resource', 't03-lost/loss-after-resources-fails-closed', 't03-hooked-allocator/copy-src-on-uniform', 't03-exfiltration/user-kernel-copies-a-storage-buffer-out',
      't04-wipe/storage-wipe-clears-device-memory-and-pool-reuse-never-leaks', 't04-adapter/consumed-adapter-second-request-and-runtime-refusal', 't06-demos/forced-no-adapter', 't06-demos/shader-failure-reports-diagnostics-and-never-replays',
      't06-demos/broken-compiler-package-diagnostics', 't06-demos/device-loss-is-returned-never-replayed', 't06-forged/forged-environment-inputs-leave-selection-unchanged', 't06-timings/transfer-aware-cost-rows']) need(id);
    for (const limit of ['maxComputeWorkgroupSizeX', 'maxComputeWorkgroupSizeY', 'maxComputeWorkgroupSizeZ', 'maxComputeInvocationsPerWorkgroup', 'maxComputeWorkgroupsPerDimension', 'maxComputeWorkgroupStorageSize']) need(`t03-zero-limit/${limit}`);
    const row = id => receipt.rows.find(r => `${r.family}/${r.id}` === id);
    // Detail checks: the hostile cases ended the way the contract says, not merely "passed".
    assert.deepEqual(row('t06-demos/shader-failure-reports-diagnostics-and-never-replays').cpuRuns, 0);
    assert.equal(row('t06-forged/forged-environment-inputs-leave-selection-unchanged').tampered.backend, 'webgpu');
    assert.equal(row('t04-saxpy/device-loss-fails-closed-and-recovery-continues-the-generation').oldHandleInRecovered, 'FOREIGN_HANDLE');
    assert.equal(row('t03-limits/dispatch-bound-follows-granted-limit').refusal, 'LIMIT_UNAVAILABLE');
    assert.equal(row('t04-wipe/storage-wipe-clears-device-memory-and-pool-reuse-never-leaks').leakedChunks, 0);
    assert.equal(row('t03-saxpy/end-to-end-exact-buffers-scopes-and-limit-log').scopesBalanced, true);
    assert.equal(row('t03-exfiltration/user-kernel-copies-a-storage-buffer-out').words, 300);
  }
  assert.ok(index.unmeasured_gates.some(gate => gate.id === 'safari-ios-android-windows-macos-hosts'));
});
