import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {BUDGETS, UNMEASURED_GATES, VARIANTS} from '../qualification/run-scheduler.mjs';

// Structure and honesty checks over the committed per-engine scheduler receipts (run-scheduler.mjs). They do not launch a
// browser: they prove every measured engine names every deployment variant, that wrong values, silent downgrades and
// unbound policy hashes cannot hide behind a `pass`, that divergences are retained rather than dropped, and that nothing
// claims qualification or publication.
const directory = fileURLToPath(new URL('../../evidence/web/scheduler/', import.meta.url));
const receipts = existsSync(directory) ? readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').map(name => ({name, receipt: JSON.parse(readFileSync(join(directory, name), 'utf8'))})) : [];
const measured = receipts.filter(({receipt}) => receipt.status !== 'unmeasured');
const MODES = ['shared-memory-workers', 'dedicated-worker', 'main-realm'];

test('scheduler receipts cover the engines of the runner, bind policy hashes and claim no qualification', () => {
  assert.ok(receipts.length >= 6, `${receipts.length} receipts`);
  assert.ok(measured.length >= 4, `${measured.length} engines were actually driven (the counts below would otherwise be vacuous)`);
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.budgets, BUDGETS);
  assert.deepEqual(index.variants.map(variant => [variant.id, variant.policy_hash]), VARIANTS.map(variant => [variant.id, variant.served_hash]));
  for (const gate of UNMEASURED_GATES) assert.ok(index.unmeasured_gates.some(entry => entry.id === gate.id), gate.id);
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), receipts.map(entry => entry.name).sort());
  for (const {name, receipt} of receipts) {
    assert.equal(receipt.kind, 'khan-browser-scheduler-receipt', name);
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
    assert.match(receipt.measured_at_utc, /^\d{4}-\d\d-\d\dT/);
    assert.equal(receipt.inputs.scheduler_declaration.shared_memory_scheduler, true, name);
    assert.deepEqual(receipt.inputs.variants.map(variant => variant.policy_hash), VARIANTS.map(variant => variant.served_hash), name);
  }
  for (const {name, receipt} of receipts.filter(({receipt}) => receipt.status === 'unmeasured')) assert.ok(receipt.reason.length > 20, `${name} states why`);
});

test('every measured engine reports every deployment, with counts that add up and divergences retained', () => {
  for (const {name, receipt} of measured) {
    assert.deepEqual(receipt.variants.map(variant => variant.id), VARIANTS.map(variant => variant.id), name);
    const counts = {variants: receipt.variants.length, pass: 0, 'observed-divergence': 0, fail: 0, 'no-report': 0};
    for (const variant of receipt.variants) {
      counts[variant.status] += 1;
      assert.equal(variant.policy_hash, VARIANTS.find(item => item.id === variant.id).served_hash, `${name}/${variant.id}`);
      if (variant.status === 'no-report') { assert.ok(variant.reason.length > 10, `${name}/${variant.id}`); continue; }
      assert.equal(variant.status === 'observed-divergence', variant.divergences.length > 0 && variant.invariant_failures.length === 0, `${name}/${variant.id}`);
      assert.equal(variant.status === 'fail', variant.invariant_failures.length > 0, `${name}/${variant.id}`);
      for (const divergence of variant.divergences) assert.ok('expected' in divergence && divergence.key, `${name}/${variant.id}: divergence names its expectation (an absent observation is omitted by JSON)`);
    }
    assert.deepEqual(receipt.counts, counts, name);
  }
});

test('in every measured deployment each task kind agrees across the modes that ran, equals the JavaScript reference, and never downgrades silently', () => {
  let cells = 0; let landed = 0;
  for (const {name, receipt} of measured) {
    // A `fail` variant is retained evidence of a real engine failure (its invariant failures are listed and asserted non-empty above); it is not allowed to hide inside the agreement checks of the others.
    for (const variant of receipt.variants.filter(item => item.status !== 'no-report' && item.status !== 'fail')) {
      const label = `${name}/${variant.id}`;
      assert.equal(variant.invariant_failures.length, 0, `${label}: ${JSON.stringify(variant.invariant_failures).slice(0, 300)}`);
      assert.equal(variant.served_headers_match_policy, true, `${label}: the server's real response heads equal the declared policy set`);
      assert.equal(variant.matrix.length, 8 * MODES.length, label);
      const byCase = new Map();
      for (const row of variant.matrix) {
        cells += 1;
        assert.ok(!row.submit_error, `${label}: ${row.name} @ ${row.requested}`);
        if (row.name === 'failure.guard') { assert.equal(row.status, 'failed', label); assert.equal(row.failed_index, 50, label); assert.equal(row.error.code, 'R001', label); assert.equal(row.matches_failure, true, label); }
        else {
          assert.equal(row.status, 'success', `${label}: ${row.name} @ ${row.requested}`);
          assert.equal(row.matches_reference, true, `${label}: ${row.name} @ ${row.requested} equals the reference`);
          if (!byCase.has(row.name)) byCase.set(row.name, new Set());
          byCase.get(row.name).add(row.value_digest);
        }
        const last = row.attempts.at(-1);
        assert.deepEqual([last.outcome, last.mode], ['selected', row.declared_mode], `${label}: the result names the mode that ran`);
        if (row.declared_mode !== row.requested) { assert.ok(row.attempts.length >= 2 && row.attempts[0].outcome === 'unavailable' && row.attempts[0].reason, `${label}: a fallback names its reason`); landed += 1; }
        if (row.name === 'print.noisy') assert.equal(row.output_equals_reference, true, label);
      }
      for (const [kind, digests] of byCase) assert.equal(digests.size, 1, `${label}: ${kind} is identical in every mode`);
      const sharedMap = variant.shared_map;
      assert.ok(sharedMap.status === 'success' || sharedMap.error?.code === 'W010', `${label}: shared-map either ran in shared memory or failed with the typed thread-required error`);
      if (sharedMap.status === 'success') assert.equal(sharedMap.declared_mode, 'shared-memory-workers', label);
      assert.equal(variant.lifecycle.dispose.live_workers_after_dispose, 0, label);
      assert.equal(variant.worker_spy.live_after_run, 0, label);
    }
  }
  assert.ok(cells >= 100 && landed >= 10, `${cells} matrix cells and ${landed} fallbacks were examined`);
});

test('the induced Worker failure and the CSP denial are real in every measured engine that ran them', () => {
  for (const {name, receipt} of measured) {
    const induced = receipt.variants.find(variant => variant.id === 'isolated-worker-constructor-fails');
    if (induced.status !== 'no-report') {
      assert.ok(induced.worker_spy.induced_failures >= 1 && induced.worker_spy.created === 0, `${name}: the Worker constructor was made to throw and no Worker was created`);
      for (const row of induced.matrix.filter(item => item.requested !== 'main-realm')) assert.ok(row.attempts[0].reason, `${name}: ${row.name}`);
    }
    const denied = receipt.variants.find(variant => variant.id === 'isolated-worker-src-none');
    if (denied.status !== 'no-report') {
      assert.equal(denied.worker_spy.live_after_run, 0, `${name}: no Worker survived worker-src 'none'`);
    }
  }
});
