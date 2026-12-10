import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {UNMEASURED_GATES, VARIANTS} from '../qualification/run-launch.mjs';

// Structure and honesty checks over the committed per-engine launch receipts (run-launch.mjs); no browser is started.
const directory = fileURLToPath(new URL('../../evidence/web/scheduler/launch/', import.meta.url));
const receipts = existsSync(directory) ? readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').map(name => ({name, receipt: JSON.parse(readFileSync(join(directory, name), 'utf8'))})) : [];

test('launch receipts claim no qualification and the index lists every receipt and the unmeasured gates', () => {
  assert.ok(receipts.length >= 4);
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.variants.map(variant => variant.id), VARIANTS.map(variant => variant.id));
  assert.deepEqual(index.unmeasured_gates.map(gate => gate.id), UNMEASURED_GATES.map(gate => gate.id));
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), receipts.map(entry => entry.name).sort());
  for (const {name, receipt} of receipts) {
    assert.equal(receipt.kind, 'khan-browser-launch-receipt', name);
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
  }
});

test('every measured variant carries one record per task: prediction and observation agree, landing modes match the per-variant expectation, no divergence is hidden', () => {
  const measured = receipts.filter(({receipt}) => receipt.variants.some(variant => variant.records));
  assert.ok(measured.length >= 4, 'chrome, edge, playwright chromium and a Firefox were driven');
  assert.ok(measured.some(({receipt}) => receipt.engine.family === 'gecko' || /firefox/.test(receipt.profile_id)), 'a Gecko engine is included');
  for (const {name, receipt} of receipts) {
    if (!receipt.variants.some(variant => variant.records)) { assert.equal(receipt.status, 'unmeasured', name); assert.ok(receipt.reason.length > 20, name); continue; }
    assert.equal(receipt.variants.length, VARIANTS.length, name);
    for (const variant of receipt.variants) {
      assert.equal(variant.status === 'pass', variant.invariant_failures.length === 0 && variant.divergences.length === 0, `${name} ${variant.id}`);
      if (!variant.records) continue;
      assert.equal(variant.execution.backend, 'cpu', name);
      assert.equal(variant.execution.feature_set, variant.loader_feature_set, `${name} ${variant.id}: the plan and the browser loader chose the same feature set`);
      assert.equal(variant.records.length, 7, `${name} ${variant.id}`);
      for (const row of variant.records) {
        const {predicted, observed, agreement} = row.record.scheduler;
        assert.equal(agreement.matches, JSON.stringify(predicted.attempts) === JSON.stringify(observed.attempts) && predicted.selected === observed.selected, `${name} ${variant.id} ${row.name}`);
        if (variant.status === 'pass') assert.equal(agreement.matches, true, `${name} ${variant.id} ${row.name} @ ${row.requested}`);
      }
    }
  }
});

test('the CSP variants are real: a denied Worker is classified worker-csp-denied and an allowed one runs in the requested mode', () => {
  for (const {name, receipt} of receipts.filter(({receipt}) => receipt.variants.some(variant => variant.records))) {
    for (const variant of receipt.variants) {
      const shared = variant.records.find(row => row.name === 'map.square' && row.requested === 'shared-memory-workers').record.scheduler.observed;
      if (variant.worker_policy_evaluated === 'denied') {
        assert.ok(variant.id === 'isolated-worker-constructor-fails' || shared.attempts.some(attempt => attempt.reason === 'worker-csp-denied') || variant.facts.isolated === false, `${name} ${variant.id}`);
        assert.equal(shared.selected, 'main-realm', `${name} ${variant.id}`);
      }
      if (variant.worker_policy_evaluated === 'allowed' && variant.facts.isolated && !variant.facts.workerConstructorThrows) assert.equal(shared.selected, 'shared-memory-workers', `${name} ${variant.id}`);
    }
  }
});
