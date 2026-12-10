import {test} from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import * as scalar from '../bindings/generated/scalar/scalar.mjs';
import * as unsafe from '../bindings/generated/scalar/scalar.unsafe.mjs';
import * as scan from '../wasm-binary.mjs';
import {runBindingScenarios} from '../qualification/bindings-runner.mjs';
import {compilerPath} from './support.mjs';

// The binding browser suite (qualification/run-bindings.mjs): a Node control runs the same scenario function the page runs, and the
// retained per-engine receipts are checked for internal consistency. A receipt is an observation, never a qualification.
const web = new URL('../', import.meta.url);
const receipts = new URL('../../evidence/web/bindings/', import.meta.url);

test('Node control: every binding scenario and the release-scan corpus pass under V8', async () => {
  const out = mkdtempSync(join(tmpdir(), 'khan-bindings-corpus-'));
  try {
    execFileSync(process.execPath, [fileURLToPath(new URL('abi/release-mutants.mjs', web)), '--khan', compilerPath(), '--out', out], {stdio: 'pipe'});
    const index = JSON.parse(readFileSync(join(out, 'index.json'), 'utf8'));
    const corpus = {cases: index.cases, bytes: async file => new Uint8Array(readFileSync(join(out, file))), manifest: async file => JSON.parse(readFileSync(join(out, file), 'utf8'))};
    const bytes = new Uint8Array(readFileSync(new URL('bindings/fixtures/scalar.wasm', web)));
    const report = await runBindingScenarios({scalar, unsafe, bytes, scan, corpus});
    assert.deepEqual(report.rows.filter(row => row.status !== 'passed'), []);
    assert.equal(report.counts.passed, 10);
    const corpusRow = report.rows.find(row => row.id === 'release-scan-injected-defect-corpus');
    assert.ok(corpusRow.detail.defect_classes >= 30 && corpusRow.detail.accepted >= 20, JSON.stringify(corpusRow));
  } finally { rmSync(out, {recursive: true, force: true}); }
});

test('a scenario that must fail does fail (the runner can report a failure)', async () => {
  const bytes = new Uint8Array(readFileSync(new URL('bindings/fixtures/scalar.wasm', web)));
  const tampered = new Uint8Array(bytes); tampered[0] ^= 1;
  const report = await runBindingScenarios({scalar, unsafe, bytes: tampered});
  assert.ok(report.counts.failed >= 5, JSON.stringify(report.counts));
  assert.equal(scalar.liveHandleCount(), 0);
});

test('retained binding receipts are internally consistent and never claim qualification', () => {
  const index = JSON.parse(readFileSync(new URL('index.json', receipts), 'utf8'));
  assert.equal(index.kind, 'khan-browser-bindings-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const files = readdirSync(fileURLToPath(receipts)).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(item => item.file).sort(), files);
  const observed = [];
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, receipts), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-bindings-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.status, entry.status);
    assert.deepEqual(receipt.inputs, index.inputs, `${entry.file}: every engine ran the same inputs`);
    if (receipt.status === 'unmeasured') { assert.ok(receipt.reason, entry.file); continue; }
    observed.push(receipt.profile_id);
    assert.equal(receipt.counts.passed + receipt.counts.failed, receipt.rows.length);
    assert.equal(receipt.counts.passed, receipt.rows.filter(row => row.status === 'passed').length);
    assert.equal(receipt.failures.length, receipt.counts.failed);
    assert.equal(receipt.status, receipt.counts.failed === 0 && receipt.unexpected_loopback_requests.length === 0 ? 'observed-all-passed' : 'observed-with-failures');
    assert.deepEqual(receipt.rows.map(row => row.id), ['public-surface-exact', 'single-flight-init-one-instance', 'configuration-mismatch-rejects', 'bigint-and-codec-checks', 'output-authority-and-main', 'trap-translated-and-poisons', 'reentrancy-rejected', 'disposal-idempotent-and-symbol-dispose', 'unsafe-subpath-raw-access', 'release-scan-injected-defect-corpus']);
  }
  assert.ok(observed.length >= 4, `observed engines ${observed.join(', ')}`);
  assert.ok(existsSync(fileURLToPath(new URL('index.json', receipts))));
  assert.ok(index.unmeasured_gates.some(gate => gate.id === 'safari-ios-android-windows-macos-hosts'));
});
