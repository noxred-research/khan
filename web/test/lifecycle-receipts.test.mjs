import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {SCENARIO_IDS, UNMEASURED_GATES} from '../qualification/run-lifecycle.mjs';

// Structure and honesty checks over the committed per-engine lifecycle receipts (run-lifecycle.mjs). They do not re-run a browser:
// they prove each receipt names every required scenario, that a passed scenario carries only passing checks, that an unmeasured one
// carries its observed reason, and that nothing claims qualification or publication.
const directory = fileURLToPath(new URL('../../evidence/web/lifecycle/', import.meta.url));
const receipts = existsSync(directory) ? readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').map(name => ({name, receipt: JSON.parse(readFileSync(join(directory, name), 'utf8'))})) : [];

test('lifecycle receipts exist for every engine of the runner and claim no qualification', () => {
  assert.ok(receipts.length >= 4, `${receipts.length} receipts`);
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.unmeasured_gates.map(gate => gate.id), UNMEASURED_GATES.map(gate => gate.id));
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), receipts.map(entry => entry.name).sort());
  for (const {name, receipt} of receipts) {
    assert.equal(receipt.kind, 'khan-browser-lifecycle-receipt', name);
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
    assert.match(receipt.measured_at_utc, /^\d{4}-\d\d-\d\dT/);
  }
});

test('a measured engine names every required scenario; passed scenarios have only passing checks; unmeasured ones carry a reason', () => {
  const measured = receipts.filter(({receipt}) => receipt.passes);
  assert.ok(measured.length >= 2, 'at least two engines were driven');
  for (const {name, receipt} of measured) {
    assert.ok(['observed-all-passed', 'observed-all-passed-some-unmeasured', 'observed-with-failures'].includes(receipt.status), name);
    for (const [pass, ids] of Object.entries(SCENARIO_IDS)) {
      const rows = receipt.passes[pass].scenarios;
      for (const id of ids) {
        const row = rows.find(entry => entry.id === id);
        assert.ok(row, `${name}: ${pass}/${id} is recorded`);
        if (row.status === 'passed') { assert.ok(row.checks.length > 0 && row.checks.every(check => check.ok), `${name}: ${id} passed with only passing checks`); }
        else if (row.status === 'unmeasured') assert.ok(typeof row.reason === 'string' && row.reason.length > 20, `${name}: ${id} unmeasured with a reason`);
        else assert.equal(row.status, 'failed', `${name}: ${id}`);
      }
    }
    const rows = Object.values(receipt.passes).flatMap(pass => pass.scenarios);
    assert.equal(receipt.counts.scenarios, rows.length, name);
    assert.equal(receipt.counts.failed, rows.filter(row => row.status === 'failed').length, name);
    assert.equal(receipt.status === 'observed-with-failures', receipt.counts.failed > 0, name);
  }
  for (const {name, receipt} of receipts.filter(({receipt}) => !receipt.passes)) {
    assert.equal(receipt.status, 'unmeasured', name);
    assert.ok(receipt.reason.length > 20, `${name} states why`);
  }
});

test('the quota denial is a real storage refusal and the prior release survives it, in every measured engine', () => {
  for (const {name, receipt} of receipts.filter(({receipt}) => receipt.passes)) {
    const row = receipt.passes.quota.scenarios.find(entry => entry.id === 'quota-denial-preserves-prior-release');
    if (row.status !== 'passed') continue;
    assert.ok(row.mechanism.length > 20, name);
    assert.ok(row.denial && row.denial.name, `${name}: the denial error is recorded`);
    assert.equal(row.status_after_denial.releases.length, 1, `${name}: one retained release`);
    assert.ok(row.checks.some(check => /refused/.test(check.name) && check.observed === false), `${name}: the update itself was refused`);
  }
});

test('the private/Access assets are never cached and concurrent publication never loses an update', () => {
  for (const {name, receipt} of receipts.filter(({receipt}) => receipt.passes && receipt.passes.tabs.scenarios.some(row => row.status !== 'unmeasured'))) {
    assert.equal(receipt.passes.tabs.final_forbidden_headers, 0, `${name}: no Access/authentication header in any cache at the end`);
    const race = receipt.passes.tabs.scenarios.find(row => row.id.startsWith('cross-instance'));
    if (race.status === 'unmeasured') continue;
    assert.equal(race.status, 'passed', name);
    assert.ok(race.rounds.length >= 6 && race.rounds.every(round => round.outcomes.every(outcome => outcome === 'published')), `${name}: both tabs published in every round`);
  }
});
