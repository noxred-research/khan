import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {UNMEASURED_GATES} from '../../vm/web/vm-resources-run.mjs';
import {attribute} from '../../vm/web/vm-resources-attribution.mjs';

// Honesty checks over the committed CPU VM Worker memory/CPU receipts (vm-resources-run.mjs). No browser is started: every verdict is
// recomputed from the recorded observation and the budgets file that was committed before the run; misses must be retained.
// Three sets: the v1 run (group-sum budgets, 2026-11-14, system Firefox 160 miss), the v2 run (the same four budgets plus a per-process row)
// and the controls (no-Worker, scaling, null-Worker and seeded-leak runs that explain the miss and prove the per-process row can see a leak).
const root = fileURLToPath(new URL('../../', import.meta.url));
const base = join(root, 'evidence/web/vm-resources/');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const load = directory => existsSync(directory) ? readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(name => ({name, receipt: JSON.parse(readFileSync(join(directory, name), 'utf8'))})) : [];
const sets = [
  {label: 'v1', directory: join(base, 'v1-2026-11-14/'), budgetsPath: join(root, 'vm/web/vm-resources-budgets-v1.json')},
  {label: 'v2', directory: base, budgetsPath: join(root, 'vm/web/vm-resources-budgets-v2.json')},
].map(set => { const bytes = readFileSync(set.budgetsPath); return {...set, bytes, budgets: JSON.parse(bytes), receipts: load(set.directory)}; });
const controls = load(join(base, 'controls/'));
const verdictOf = (budget, observed) => !Number.isFinite(observed) ? 'unmeasured' : (budget.direction === 'max' ? observed <= budget.threshold : observed >= budget.threshold) ? 'within-budget' : 'over-budget';
const STAGE_NAMES = ['baseline', 'warm-done', 'cycles-begin', 'cycles-end', 'idle-end'];

for (const set of sets) {
  const measured = set.receipts.filter(({receipt}) => receipt.rows);

  test(`${set.label}: receipts bind the declared budgets, claim no qualification and the index lists every receipt and gate`, () => {
    const index = JSON.parse(readFileSync(join(set.directory, 'index.json'), 'utf8'));
    assert.equal(index.qualification, 'not-qualified');
    assert.equal(index.publication_authorized, false);
    assert.equal(index.budgets_sha256, sha256(set.bytes));
    assert.deepEqual(index.unmeasured_gates.map(gate => gate.id), UNMEASURED_GATES.map(gate => gate.id));
    assert.deepEqual(index.receipts.map(entry => entry.file).sort(), set.receipts.map(entry => entry.name).sort());
    assert.ok(measured.length >= 4, `${measured.length} engines measured`);
    for (const {name, receipt} of set.receipts) {
      assert.equal(receipt.kind, 'khan-vm-resources-receipt', name);
      assert.equal(receipt.qualification, 'not-qualified', name);
      assert.equal(receipt.publication_authorized, false, name);
      if (!receipt.rows) { assert.equal(receipt.status, 'unmeasured', name); assert.ok(receipt.reason.length > 20, name); }
      else assert.equal(receipt.inputs.budgets_sha256, index.budgets_sha256, name);
    }
  });

  test(`${set.label}: every verdict follows from its observation and the declared threshold, and misses are retained as over-budget`, () => {
    let over = 0;
    for (const {name, receipt} of measured) {
      assert.deepEqual(receipt.rows.map(row => row.id), set.budgets.budgets.map(budget => budget.id), name);
      for (const row of receipt.rows) {
        const budget = set.budgets.budgets.find(entry => entry.id === row.id);
        assert.equal(row.threshold, budget.threshold, `${name} ${row.id}: threshold is the declared one`);
        assert.equal(row.direction, budget.direction, name);
        assert.equal(row.verdict, verdictOf(budget, row.observed), `${name} ${row.id}`);
        over += row.verdict === 'over-budget' ? 1 : 0;
      }
      assert.equal(receipt.counts.over, receipt.rows.filter(row => row.verdict === 'over-budget').length, name);
      assert.equal(receipt.status === 'observed-with-over-budget', receipt.counts.over > 0, name);
    }
    if (set.label === 'v1') assert.ok(over >= 1, 'the system Firefox 160 miss is retained, not tuned away');
  });

  test(`${set.label}: the recorded figures are the stage samples, every session matched the native CPU session, and no Worker survived`, () => {
    for (const {name, receipt} of measured) {
      const growth = receipt.rows.find(row => row.id === 'vm.pss_growth_after_cycles_kb');
      assert.equal(growth.observed, receipt.stages['idle-end'].pss_kb - receipt.stages['warm-done'].pss_kb, name);
      const cpu = receipt.rows.find(row => row.id === 'vm.cpu_ms_per_session');
      assert.equal(cpu.observed, (receipt.stages['cycles-end'].cpu_ms - receipt.stages['cycles-begin'].cpu_ms) / receipt.page.sessions, name);
      assert.equal(receipt.page.sessions, 60, name);
      assert.equal(receipt.page.matching_native, 60, `${name}: the VM computed what the native session recorded`);
      assert.equal(receipt.page.warm_matches_native, true, name);
      assert.equal(receipt.page.workers_alive_after_idle, 0, name);
      for (const stage of STAGE_NAMES) assert.ok(receipt.stages[stage].processes > 0 && receipt.stages[stage].unreadable === 0, `${name} ${stage}`);
    }
  });
}

test('v2 keeps the four v1 budgets unchanged, adds one row with the same threshold and names the v1 file by digest', () => {
  const [v1, v2] = sets;
  assert.equal(v2.budgets.supersedes.sha256, sha256(v1.bytes));
  assert.deepEqual(v2.budgets.budgets.slice(0, v1.budgets.budgets.length), v1.budgets.budgets);
  const added = v2.budgets.budgets.slice(v1.budgets.budgets.length);
  assert.deepEqual(added.map(budget => budget.id), ['vm.host_process_pss_growth_kb']);
  assert.equal(added[0].threshold, v1.budgets.budgets.find(budget => budget.id === 'vm.pss_growth_after_cycles_kb').threshold, 'the new row did not raise the threshold');
});

test('v2: the per-process rows add up, the attribution is recomputed from the stages, and the host row is that process\'s own PSS change', () => {
  const [, v2] = sets;
  for (const {name, receipt} of v2.receipts.filter(({receipt}) => receipt.rows)) {
    for (const stage of STAGE_NAMES) {
      const rows = receipt.stages[stage].by_pid;
      assert.equal(rows.reduce((sum, row) => sum + row.pss_kb, 0), receipt.stages[stage].pss_kb, `${name} ${stage}: by_pid sums to the group figure`);
      assert.equal(rows.length, receipt.stages[stage].processes, `${name} ${stage}`);
    }
    assert.deepEqual(receipt.attribution, attribute(receipt.stages), `${name}: attribution is the pure function of the recorded stages`);
    const hostRow = receipt.rows.find(row => row.id === 'vm.host_process_pss_growth_kb');
    if (receipt.attribution.host.unmeasured) { assert.equal(hostRow.verdict, 'unmeasured', name); assert.ok(hostRow.reason.length > 20, name); }
    else assert.equal(hostRow.observed, receipt.attribution.host.pss_kb['idle-end'] - receipt.attribution.host.pss_kb['warm-done'], name);
  }
});

test('controls: attribution is reproducible from each receipt and no control run claims qualification', () => {
  assert.ok(controls.length >= 20, `${controls.length} control receipts`);
  for (const {name, receipt} of controls) {
    assert.equal(receipt.qualification, 'not-qualified', name);
    assert.equal(receipt.publication_authorized, false, name);
    if (!receipt.stages) { assert.equal(receipt.status, 'unmeasured', name); continue; }
    assert.deepEqual(receipt.attribution, attribute(receipt.stages), name);
    assert.equal(receipt.page.workers_alive_after_idle, 0, name);
  }
});

test('controls: system Firefox 160 exceeds the group-sum threshold with no Worker at all, so the recorded miss is not the sessions', () => {
  const threshold = sets[0].budgets.budgets.find(budget => budget.id === 'vm.pss_growth_after_cycles_kb').threshold;
  const none = controls.filter(({receipt}) => receipt.profile_id === 'system-firefox' && receipt.mode === 'none');
  assert.ok(none.length >= 3, `${none.length} no-Worker runs`);
  for (const {name, receipt} of none) {
    assert.equal(receipt.page.sessions, 0, `${name}: no session ran`);
    assert.equal(receipt.page.warm_matches_native, null, `${name}: not even the warm-up session ran`);
    const split = receipt.attribution.split;
    assert.ok(split.group_growth_kb > threshold, `${name}: ${split.group_growth_kb} kB over ${threshold} kB with no Worker`);
    assert.ok(split.by_role.browser.persisting_growth_kb > threshold / 2, `${name}: the browser (parent) process owns most of it`);
  }
});

test('controls: Workers that run no Khan code do not grow the content process, and Khan sessions return their memory after a collection', () => {
  const nullWorkers = controls.filter(({receipt}) => receipt.mode === 'null-worker');
  assert.ok(nullWorkers.length >= 2);
  for (const {name, receipt} of nullWorkers) assert.ok(receipt.attribution.host.growth_kb < 16 * 1024, `${name}: host growth ${receipt.attribution.host.growth_kb} kB`);
  const scaling = controls.filter(({receipt}) => receipt.mode === 'scaling' && receipt.sessions_requested === 600 && receipt.idle_ms === 30000);
  assert.ok(scaling.length >= 3, `${scaling.length} 600-session runs with a 30 s idle`);
  for (const {name, receipt} of scaling) {
    const host = receipt.attribution.host;
    assert.ok(!host.unmeasured, name);
    const peak = host.pss_kb['cycles-end'], residual = host.pss_kb['idle-end'], warm = host.pss_kb['warm-done'];
    assert.ok(residual < peak, `${name}: PSS ${residual} kB at the end of the idle is below the ${peak} kB peak`);
    assert.ok(residual - warm < 20 * 1024, `${name}: residual growth ${residual - warm} kB after 600 sessions`);
  }
});

test('controls: a seeded leak is caught by the per-process row in every measured engine', () => {
  const [, v2] = sets;
  const threshold = v2.budgets.budgets.find(budget => budget.id === 'vm.host_process_pss_growth_kb').threshold;
  const seeded = controls.filter(({receipt}) => receipt.mode === 'leak-positive' && receipt.rows);
  assert.ok(seeded.length >= 5, `${seeded.length} engines ran the seeded leak`);
  for (const {name, receipt} of seeded) {
    const row = receipt.rows.find(entry => entry.id === 'vm.host_process_pss_growth_kb');
    assert.equal(row.verdict, 'over-budget', name);
    assert.ok(row.observed > threshold, name);
    assert.ok(row.observed >= 60 * 4 * 1024 * 0.9, `${name}: the observed ${row.observed} kB covers the 60 x 4 MiB seeded`);
  }
});
