import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawnSync} from 'node:child_process';
import {SCENARIO_IDS, UNMEASURED_GATES} from '../qualification/run-discard.mjs';

// Structure and honesty checks over the committed real tab-discard receipts (run-discard.mjs). They do not re-run a browser.
const directory = fileURLToPath(new URL('../../evidence/web/lifecycle/discard/', import.meta.url));
const receipts = existsSync(directory) ? readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').map(name => ({name, receipt: JSON.parse(readFileSync(join(directory, name), 'utf8'))})) : [];
const family = name => (/firefox/.test(name) ? 'gecko' : 'chromium');
const LIFE = SCENARIO_IDS.chromium[0], OFFLINE = SCENARIO_IDS.chromium[1];

test('discard receipts exist, claim no qualification and name every chromium and gecko engine of the runner', () => {
  assert.ok(receipts.length >= 1, `${receipts.length} receipts`);
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.unmeasured_gates.map(gate => gate.id), UNMEASURED_GATES.map(gate => gate.id));
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), receipts.map(entry => entry.name).sort());
  for (const {name, receipt} of receipts) {
    assert.equal(receipt.kind, 'khan-browser-discard-receipt', name);
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
    assert.match(receipt.measured_at_utc, /^\d{4}-\d\d-\d\dT/);
  }
});

test('at least one engine really discarded the tab; passed scenarios hold only passing checks; unmeasured ones say why', () => {
  const measured = receipts.filter(({receipt}) => receipt.scenarios && receipt.status !== 'unmeasured');
  assert.ok(measured.length >= 1, 'an engine that loads the probe extension was driven');
  assert.ok(measured.some(({name}) => family(name) === 'gecko'), 'a Firefox engine was driven through its chrome scope');
  for (const {name, receipt} of receipts) {
    if (!receipt.scenarios) { assert.equal(receipt.status, 'unmeasured', name); assert.ok(receipt.reason.length > 20, name); continue; }
    for (const id of SCENARIO_IDS[family(name)]) {
      const row = receipt.scenarios.find(entry => entry.id === id);
      assert.ok(row, `${name}: ${id} is recorded`);
      if (row.status === 'passed') assert.ok(row.checks.length > 0 && row.checks.every(check => check.ok), `${name}: ${id}`);
      else if (row.status === 'unmeasured') assert.ok(typeof row.reason === 'string' && row.reason.length > 20, `${name}: ${id} states why`);
      else assert.equal(row.status, 'failed', `${name}: ${id}`);
    }
    assert.equal(receipt.counts.scenarios, receipt.scenarios.length, name);
    assert.equal(receipt.counts.failed, receipt.scenarios.filter(row => row.status === 'failed').length, name);
    assert.equal(receipt.status === 'observed-with-failures', receipt.counts.failed > 0, name);
  }
});

test('a passed discard names the browser-reported discard, a late-success check and an offline restore with no network release bytes', () => {
  for (const {name, receipt} of receipts.filter(({receipt}) => receipt.scenarios)) {
    const life = receipt.scenarios.find(row => row.id === LIFE);
    if (life.status === 'passed') {
      const names = life.checks.map(check => check.name);
      assert.ok(names.some(text => /browser reports it discarded|unloads the tab/.test(text)), name);
      assert.ok(names.some(text => /never saw a completion from the discarded document/.test(text)), name);
      assert.ok(names.some(text => /new document, not the old one resumed/.test(text)), name);
      assert.equal(life.pings.some(ping => ping.name === 'child-settled'), false, `${name}: a completion arrived from a discarded document`);
    }
    const offline = receipt.scenarios.find(row => row.id === OFFLINE);
    if (offline.status === 'passed') {
      assert.equal(offline.requests_after_discard.served, 0, `${name}: release bytes came from the network`);
      assert.ok(offline.checks.some(check => /no release byte was served by the network/.test(check.name) && check.ok), name);
    }
  }
});

test('the runner refuses missing arguments and unknown dist directories without launching a browser', () => {
  const run = (...args) => spawnSync(process.execPath, [fileURLToPath(new URL('../qualification/run-discard.mjs', import.meta.url)), ...args], {encoding: 'utf8'});
  assert.notEqual(run().status, 0);
  const empty = mkdtempSync(join(tmpdir(), 'khan-discard-empty-'));
  try {
    const result = run('--dists', empty, '--out', join(empty, 'out'));
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /dists\.json/);
    writeFileSync(join(empty, 'dists.json'), '{}');
  } finally { rmSync(empty, {recursive: true, force: true}); }
});

test('Firefox delivers a real memory-pressure notification to its observers while jobs run, and its receipt names what stays unmeasured', () => {
  const gecko = receipts.filter(({name, receipt}) => family(name) === 'gecko' && receipt.scenarios);
  assert.ok(gecko.length >= 1);
  for (const {name, receipt} of gecko) {
    const row = receipt.scenarios.find(entry => entry.id === SCENARIO_IDS.gecko[2]);
    assert.ok(row, name);
    if (row.status === 'passed') { assert.deepEqual(row.notifications, ['low-memory', 'heap-minimize'], name); assert.ok(row.checks.some(check => /delivered both memory-pressure notifications/.test(check.name) && check.ok), name); }
  }
  const index = JSON.parse(readFileSync(join(directory, 'index.json'), 'utf8'));
  assert.ok(index.unmeasured_gates.some(gate => gate.id === 'firefox-page-freeze'));
});
