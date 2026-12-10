import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import test from 'node:test';
import {
  buildRows, checkRows, evaluateBudget, firstView, gapStats, hiddenMeasurements, offlineMeasurements, pagePassMeasurements, parseProcStat, parseSmapsRollupPss, percentileNearestRank,
  processGroupPss, processRole, pssGrowthDuringWork, stageSamples, summarize, timerResolution, unmeasuredRows, validateBudgets, wasmMemoryLimits,
} from '../qualification/measure-lib.mjs';
import {encodings, negotiate} from '../qualification/measure-server.mjs';
import {stagedBytes} from '../qualification/measure-offline.mjs';

const budgetsUrl = new URL('../qualification/budgets-v1.json', import.meta.url);
const budgetBytes = readFileSync(budgetsUrl);
const budgets = validateBudgets(JSON.parse(budgetBytes));

test('nearest-rank percentile follows ceil(p/100*n) and never interpolates', () => {
  const ten = [10, 9, 8, 7, 6, 5, 4, 3, 2, 1];
  assert.equal(percentileNearestRank(ten, 50), 5);
  assert.equal(percentileNearestRank(ten, 95), 10);
  assert.equal(percentileNearestRank(ten, 100), 10);
  assert.equal(percentileNearestRank(ten, 10), 1);
  assert.equal(percentileNearestRank([7], 95), 7);
  const thirty = Array.from({length: 30}, (_, index) => index + 1);
  assert.equal(percentileNearestRank(thirty, 95), 29);
  assert.deepEqual(summarize([3, 1, 2]), {n: 3, min: 1, p50: 2, p95: 3, max: 3, estimator: 'nearest-rank'});
  // The input is not reordered.
  const input = [3, 1, 2]; summarize(input); assert.deepEqual(input, [3, 1, 2]);
});

test('empty, non-finite and out-of-range inputs are rejected, never summarized', () => {
  for (const bad of [[], [1, NaN], [Infinity], [1, '2'], [undefined], null]) {
    assert.throws(() => summarize(bad), RangeError);
    assert.throws(() => percentileNearestRank(bad, 50), RangeError);
  }
  for (const percentile of [0, -1, 101, NaN, '50']) assert.throws(() => percentileNearestRank([1, 2], percentile), RangeError);
  assert.throws(() => gapStats([1]), RangeError);
  assert.throws(() => gapStats([2, 1]), RangeError);
  assert.throws(() => gapStats([]), RangeError);
});

test('timer resolution is the smallest non-zero observed delta; a frozen clock is an error', () => {
  let tick = 0;
  const steps = [0, 0, 0.5, 0.5, 0.75, 1.25, 1.25, 1.35];
  const clock = () => steps[Math.min(tick++, steps.length - 1)];
  const resolution = timerResolution(clock, {observations: 4, maxReads: 50});
  assert.ok(Math.abs(resolution.min_nonzero_delta_ms - 0.1) < 1e-9);
  assert.equal(resolution.observations, 4);
  assert.throws(() => timerResolution(() => 5, {maxReads: 1000}), /did not advance/);
  assert.throws(() => timerResolution(() => NaN, {maxReads: 10}), /non-finite/);
});

test('main-thread gap statistics count gaps over the threshold', () => {
  const stats = gapStats([0, 4, 8, 1200, 1204, 1208]);
  assert.equal(stats.max_gap_ms, 1192);
  assert.equal(stats.over_threshold, 1);
  assert.equal(stats.gaps, 5);
  const steady = gapStats([0, 4, 8, 12, 16]);
  assert.equal(steady.over_threshold, 0);
  assert.equal(steady.max_gap_ms, 4);
});

const sample = overrides => ({id: 'x', metric: 'x', domain: 'wall-clock', unit: 'ms', statistic: 'p95', direction: 'max', threshold: 10, rationale: 'r', adr: 'K028-AC03', sections: ['plain'], ...overrides});

test('budget verdicts: within, over (control mutant) and unmeasured', () => {
  const within = evaluateBudget(sample(), {summary: summarize([1, 2, 3, 9])});
  assert.equal(within.verdict, 'within-budget');
  assert.equal(within.observed, 9);
  // Control: the same budget must be able to fail.
  const over = evaluateBudget(sample(), {summary: summarize([1, 2, 3, 11])});
  assert.equal(over.verdict, 'over-budget');
  assert.equal(over.n, 4);
  // Threshold is inclusive for max and for min.
  assert.equal(evaluateBudget(sample(), {value: 10, n: 1}).verdict, 'within-budget');
  assert.equal(evaluateBudget(sample({direction: 'min', statistic: 'min', threshold: 500}), {summary: summarize([500, 900])}).verdict, 'within-budget');
  assert.equal(evaluateBudget(sample({direction: 'min', statistic: 'min', threshold: 500}), {summary: summarize([499, 900])}).verdict, 'over-budget');
  // Never within-budget without samples.
  for (const measurement of [undefined, {}, {unmeasured: 'no API'}, {value: NaN, n: 1}, {value: 1, n: 0}, {value: 1, n: 1.5}, {value: Infinity, n: 3}]) {
    const row = evaluateBudget(sample(), measurement);
    assert.equal(row.verdict, 'unmeasured', JSON.stringify(measurement));
    assert.equal(row.observed, null);
    assert.equal(row.n, 0);
    assert.ok(row.reason);
  }
  assert.equal(evaluateBudget(sample(), {unmeasured: 'API missing'}).reason, 'API missing');
  assert.throws(() => evaluateBudget(sample({statistic: 'mean'}), {summary: summarize([1])}), RangeError);
  assert.throws(() => evaluateBudget(sample({direction: 'sideways'}), {value: 1, n: 1}), RangeError);
});

test('declared budgets are well formed, unique and name a domain', () => {
  assert.ok(budgets.budgets.length >= 25);
  assert.match(budgets.note, /NOT product-approved release budgets/);
  const mutants = [
    {...budgets, budgets: [...budgets.budgets, budgets.budgets[0]]},
    {...budgets, budgets: budgets.budgets.map((budget, index) => index === 0 ? {...budget, domain: 'heap'} : budget)},
    {...budgets, budgets: budgets.budgets.map((budget, index) => index === 0 ? {...budget, threshold: NaN} : budget)},
    {...budgets, budgets: budgets.budgets.map((budget, index) => index === 0 ? {...budget, rationale: ''} : budget)},
    {...budgets, budgets: budgets.budgets.map((budget, index) => index === 0 ? {...budget, sections: ['lab']} : budget)},
    {...budgets, kind: 'other'},
  ];
  for (const mutant of mutants) assert.throws(() => validateBudgets(JSON.parse(JSON.stringify(mutant))), RangeError);
  // The control mutant that keeps everything valid passes.
  validateBudgets(JSON.parse(JSON.stringify(budgets)));
  // Memory domains stay separate: no budget mixes JS heap, Wasm memory and process memory.
  const byDomain = Object.groupBy(budgets.budgets.filter(budget => budget.id.startsWith('memory.')), budget => budget.domain);
  assert.deepEqual(Object.keys(byDomain).sort(), ['js-heap', 'process-tree-pss', 'ua-specific-memory', 'wasm-linear-memory']);
  // The control for the UI metrics is declared as a minimum and the Worker route as a maximum.
  assert.equal(budgets.budgets.find(budget => budget.id === 'ui.main_spin_control_blocking_ms').direction, 'min');
  assert.equal(budgets.budgets.find(budget => budget.id === 'ui.worker_spin_max_gap_ms').direction, 'max');
  assert.equal(budgets.budgets.find(budget => budget.id === 'memory.wasm_declared_max_bytes').threshold, 16777216);
});

test('buildRows/checkRows detect missing, contradictory and sample-less verdicts', () => {
  const rows = buildRows(budgets, 'plain', {});
  assert.ok(rows.length > 10);
  assert.ok(rows.every(row => row.verdict === 'unmeasured' && row.reason));
  assert.deepEqual(checkRows(rows, budgets, 'plain'), []);
  assert.deepEqual(checkRows(unmeasuredRows(budgets, 'offline', 'engine could not run'), budgets, 'offline'), []);
  // Mutants, each with the clean control above.
  const missing = rows.slice(1);
  assert.match(checkRows(missing, budgets, 'plain').join(), /missing row/);
  const withinWithoutSamples = rows.map((row, index) => index === 0 ? {...row, verdict: 'within-budget'} : row);
  assert.match(checkRows(withinWithoutSamples, budgets, 'plain').join(), /without samples/);
  const noReason = rows.map((row, index) => index === 0 ? {...row, reason: undefined} : row);
  assert.match(checkRows(noReason, budgets, 'plain').join(), /unmeasured row needs a reason/);
  const lying = rows.map((row, index) => index === 0 ? {...row, verdict: 'within-budget', observed: row.threshold + 1, n: 3, reason: undefined} : row);
  assert.match(checkRows(lying, budgets, 'plain').join(), /contradicts observation/);
  const retuned = rows.map((row, index) => index === 0 ? {...row, threshold: row.threshold * 10} : row);
  assert.match(checkRows(retuned, budgets, 'plain').join(), /differs from the declared budget/);
  const alien = [...rows, {...rows[0], id: 'nope'}];
  assert.match(checkRows(alien, budgets, 'plain').join(), /no declared budget/);
  assert.match(checkRows([...rows, rows[0]], budgets, 'plain').join(), /duplicate/);
  // A hidden-tab row does not belong in a page pass.
  assert.match(checkRows(unmeasuredRows(budgets, 'hidden-tab', 'x'), budgets, 'plain').join(), /no declared budget for section plain/);
});

const fakeRun = {
  full: {
    start: {warm_samples_ms: [1, 2, 3], selected: 'simd128'},
    fresh_document: {total_samples_ms: [10, 12, 14]},
    modules: Object.fromEntries(['mvp', 'simd128', 'threads'].map(feature => [feature, {
      compile: {warm: summarize([0.1, 0.2])}, instantiate: {warm: summarize([0.1, 0.1])}, declared_memory: {defined: [{min_pages: 32, max_pages: 256, shared: false}], imported: []}, observed_memory_bytes: 2097152}])),
    heap: {after_work: {used_bytes: 4000000}},
    ua_memory: {unmeasured: 'not implemented'},
    workers: {created_total: 33, max_live_total: 1, first_message: summarize([9, 10, 13]), end_to_end: summarize([9, 10, 14])},
    ui: {loading: {interval: {max_gap_ms: 5, ticks: 50}}, worker_spin_runs: [{interval: {max_gap_ms: 6}}, {interval: {max_gap_ms: 5}}], main_spin_runs: [{interval: {max_gap_ms: 1100}}, {interval: {max_gap_ms: 1120}}]},
  },
  colds: [{report: {import_loader_graph_ms: 3, load_package_ms: 11}, events: [
    {type: 'stage', name: 'before-page-load'}, {type: 'request', status: 200, path: 'a/x', encoding: 'br', identity: 1000, sent: 300},
    {type: 'stage', name: 'load-start'}, {type: 'request', status: 200, path: 'a/khan.web.json', encoding: 'br', identity: 5000, sent: 900}, {type: 'request', status: 200, path: 'a/m.wasm', encoding: 'br', identity: 800, sent: 600},
    {type: 'stage', name: 'load-end'}, {type: 'request', status: 200, path: 'a/w.mjs', encoding: 'br', identity: 1500, sent: 400}, {type: 'request', status: 404, path: 'favicon.ico', sent: 0},
    {type: 'stage', name: 'worker-end'}, {type: 'request', status: 200, path: 'a/late', encoding: 'br', identity: 10, sent: 10}]}],
  stages: {'before-page-load': {pss_kb: 1000, processes: 2}, 'after-work': {pss_kb: 51000, processes: 5}},
  allFiles: {files: 28, br: 76897},
};

test('page pass measurements map raw results to budget rows with honest unmeasured entries', () => {
  const measurements = pagePassMeasurements('plain', fakeRun);
  const rows = buildRows(budgets, 'plain', measurements);
  assert.deepEqual(checkRows(rows, budgets, 'plain'), []);
  const row = id => rows.find(entry => entry.id === id);
  // first view counts only load-start..worker-end 200 responses: 900+600+400 bytes in 3 requests
  assert.equal(row('payload.first_view_br_bytes').observed, 1900);
  assert.equal(row('payload.first_view_requests').observed, 3);
  assert.equal(row('memory.process_tree_pss_delta_kb').observed, 50000);
  assert.equal(row('memory.ua_specific_bytes').verdict, 'unmeasured');
  assert.equal(row('memory.ua_specific_bytes').reason, 'not implemented');
  assert.equal(row('ui.main_spin_control_blocking_ms').observed, 1100);
  assert.equal(row('ui.worker_spin_max_gap_ms').verdict, 'within-budget');
  assert.equal(row('memory.wasm_declared_max_bytes').observed, 16777216);
  // Mutants: the same data with a worse observation yields over-budget (controls the verdict path end to end).
  const blocked = structuredClone(fakeRun); blocked.full.ui.worker_spin_runs[0].interval.max_gap_ms = 900;
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', blocked)).find(entry => entry.id === 'ui.worker_spin_max_gap_ms').verdict, 'over-budget');
  const unblockedControl = structuredClone(fakeRun); unblockedControl.full.ui.main_spin_runs[0].interval.max_gap_ms = 6;
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', unblockedControl)).find(entry => entry.id === 'ui.main_spin_control_blocking_ms').verdict, 'over-budget');
  // A fall in summed PSS is not growth: unmeasured with the observation, never a free pass.
  const fell = structuredClone(fakeRun); fell.stages = {'before-page-load': {pss_kb: 90000, processes: 2}, 'after-work': {pss_kb: 51000, processes: 5}};
  const fellRow = buildRows(budgets, 'plain', pagePassMeasurements('plain', fell)).find(entry => entry.id === 'memory.process_tree_pss_delta_kb');
  assert.equal(fellRow.verdict, 'unmeasured');
  assert.match(fellRow.reason, /fell from 90000 kB/);
  assert.equal(pssGrowthDuringWork({'page-ready': {pss_kb: 100, processes: 3}, 'after-work': {pss_kb: 140, processes: 3}}).delta_kb, 40);
  assert.equal(pssGrowthDuringWork({'after-work': {pss_kb: 140}}), undefined);
  const huge = structuredClone(fakeRun); huge.stages['after-work'].pss_kb = 1000 + 300000;
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', huge)).find(entry => entry.id === 'memory.process_tree_pss_delta_kb').verdict, 'over-budget');
  const noPss = structuredClone(fakeRun); noPss.stages = {};
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', noPss)).find(entry => entry.id === 'memory.process_tree_pss_delta_kb').verdict, 'unmeasured');
  const gzip = structuredClone(fakeRun); gzip.colds[0].events[3].encoding = 'gzip';
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', gzip)).find(entry => entry.id === 'payload.first_view_br_bytes').verdict, 'unmeasured');
  const unlaunched = {...fakeRun, colds: []};
  assert.equal(buildRows(budgets, 'plain', pagePassMeasurements('plain', unlaunched)).find(entry => entry.id === 'start.fresh_browser_ms').verdict, 'unmeasured');
});

test('first-view accounting separates main realm and worker and ignores traffic outside the window', () => {
  const view = firstView(fakeRun.colds[0].events);
  assert.deepEqual(view.main_realm, {requests: 2, identity_bytes: 5800, sent_bytes: 1500});
  assert.deepEqual(view.worker, {requests: 1, identity_bytes: 1500, sent_bytes: 400});
  assert.deepEqual(view.total, {requests: 3, identity_bytes: 7300, sent_bytes: 1900});
  assert.deepEqual(view.encodings, ['br']);
  assert.deepEqual(stageSamples([{type: 'stage', name: 'a', sample: {pss_kb: 1}}, {type: 'stage', name: 'b'}]), {a: {pss_kb: 1}});
});

test('hidden-tab rows are unmeasured unless the tab reported hidden for the whole phase', () => {
  const phase = (state, ms) => ({state_start: {visibilityState: state}, ticks: {state_before: state, state_after: state}, spins: [{status: 'success', value: '1', ms, state_before: state, state_after: state}], loads: [{ms: 3, state_before: state, state_after: state}]});
  const ok = hiddenMeasurements({visible: phase('visible', 1000), hidden: phase('hidden', 1100)});
  assert.equal(ok.confirmed, true);
  const rows = buildRows(budgets, 'hidden-tab', ok.measurements);
  assert.deepEqual(rows.map(row => [row.id, row.verdict]), [['hidden.worker_job_completed', 'within-budget'], ['hidden.worker_spin_slowdown_ratio', 'within-budget'], ['hidden.load_ms', 'within-budget']]);
  assert.equal(rows[1].observed, 1.1);
  // Control: a slow hidden Worker is over-budget, a failed job completes nothing.
  const slow = hiddenMeasurements({visible: phase('visible', 1000), hidden: phase('hidden', 2500)});
  assert.equal(buildRows(budgets, 'hidden-tab', slow.measurements)[1].verdict, 'over-budget');
  const failed = phase('hidden', 1000); failed.spins[0].status = 'failed';
  assert.equal(buildRows(budgets, 'hidden-tab', hiddenMeasurements({visible: phase('visible', 1000), hidden: failed}).measurements)[0].verdict, 'over-budget');
  // A tab that never became hidden claims nothing.
  const stillVisible = hiddenMeasurements({visible: phase('visible', 1000), hidden: phase('visible', 1000)});
  assert.equal(stillVisible.confirmed, false);
  assert.ok(buildRows(budgets, 'hidden-tab', stillVisible.measurements).every(row => row.verdict === 'unmeasured' && /did not report hidden/.test(row.reason)));
  const flipped = phase('hidden', 1000); flipped.spins[0].state_after = 'visible';
  assert.equal(hiddenMeasurements({visible: phase('visible', 1000), hidden: flipped}).confirmed, false);
  assert.equal(hiddenMeasurements({visible: phase('hidden', 1000), hidden: phase('hidden', 1000)}).confirmed, false);
});

test('offline measurements: staged bytes per stage window, unavailable service workers stay unmeasured', () => {
  const events = [{type: 'request', path: 'x', sent: 99}, {type: 'stage', name: 'stage-start-0'}, {type: 'request', path: 'a', sent: 10}, {type: 'request', path: 'b', sent: 20}, {type: 'stage', name: 'stage-end-0'}, {type: 'request', path: 'c', sent: 99},
    {type: 'stage', name: 'stage-start-1'}, {type: 'request', path: 'a', sent: 10}, {type: 'stage', name: 'stage-end-1'}];
  assert.deepEqual(stagedBytes(events), [{requests: 2, bytes: 30}, {requests: 1, bytes: 10}]);
  const body = {staging: {stage: summarize([30, 40])}, offline: {samples_ms: [60, 70], values: ['42', '42'], summary: summarize([60, 70]), network_requests_to_release_urls: 0}};
  const rows = buildRows(budgets, 'offline', offlineMeasurements(body, stagedBytes(events)));
  assert.deepEqual(checkRows(rows, budgets, 'offline'), []);
  assert.ok(rows.every(row => row.verdict === 'within-budget'), JSON.stringify(rows.map(row => [row.id, row.verdict])));
  const touched = buildRows(budgets, 'offline', offlineMeasurements({...body, offline: {...body.offline, network_requests_to_release_urls: 2}}, stagedBytes(events)));
  assert.equal(touched.find(row => row.id === 'offline.network_requests').verdict, 'over-budget');
  const refused = buildRows(budgets, 'offline', offlineMeasurements({...body, offline: {...body.offline, values: ['42', 'refused']}}, stagedBytes(events)));
  assert.equal(refused.find(row => row.id === 'offline.executed').observed, 0);
  assert.equal(refused.find(row => row.id === 'offline.executed').verdict, 'over-budget');
  const unavailable = buildRows(budgets, 'offline', offlineMeasurements({offline: {unavailable: 'navigator.serviceWorker is undefined'}}, []));
  assert.ok(unavailable.every(row => row.verdict === 'unmeasured' && /serviceWorker/.test(row.reason)));
});

test('process-tree PSS sums only the browser process group from a fake /proc', () => {
  const root = mkdtempSync(join(tmpdir(), 'khan-fake-proc-'));
  try {
    const process = (pid, comm, pgrp, pss) => {
      mkdirSync(join(root, String(pid)));
      writeFileSync(join(root, String(pid), 'stat'), `${pid} (${comm}) S 1 ${pgrp} ${pgrp} 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 100 1000 100 18446744073709551615`);
      if (pss !== undefined) writeFileSync(join(root, String(pid), 'smaps_rollup'), `00200000-7ffd16bc0000 ---p 00000000 00:00 0                              [rollup]\nRss:             2446568 kB\nPss:             ${pss} kB\nPss_Dirty:       2324579 kB\n`);
    };
    process(100, 'chrome', 100, 1000);
    process(101, 'chrome', 100, 2000);
    process(102, 'Web Content', 100, 500);
    process(103, 'weird (name) x', 100, 40);
    process(104, 'Xvfb', 100, 90000);
    process(105, 'chrome', 100, undefined); // unreadable smaps_rollup
    process(200, 'chrome', 200, 70000); // another group
    mkdirSync(join(root, 'self')); writeFileSync(join(root, 'self', 'stat'), 'not a pid dir');
    const options = {readFile: path => readFileSync(path, 'utf8'), listDir: readdirSync, procRoot: root};
    const result = processGroupPss(100, options);
    assert.equal(result.pss_kb, 3540);
    assert.equal(result.processes, 4);
    assert.equal(result.unreadable, 1);
    assert.equal(result.excluded_helpers, 1);
    assert.deepEqual(result.by_comm, {'Web Content': 1, chrome: 2, 'weird (name) x': 1});
    // Control: the other group sums separately, and an empty group sums to zero processes (a caller treats that as unmeasured).
    assert.equal(processGroupPss(200, options).pss_kb, 70000);
    assert.equal(processGroupPss(999, options).processes, 0);
  } finally { rmSync(root, {recursive: true, force: true}); }
  assert.equal(parseSmapsRollupPss('Rss: 1 kB\nPss:   42 kB\n'), 42);
  assert.equal(parseSmapsRollupPss('Pss_Dirty: 1 kB\n'), undefined);
  assert.equal(parseSmapsRollupPss(''), undefined);
  assert.deepEqual(parseProcStat('7 (a b)) S 3 9 9 0'), {pid: 7, comm: 'a b)', state: 'S', ppid: 3, pgrp: 9});
  assert.equal(parseProcStat('garbage'), undefined);
});

test('per-process detail lists each counted process with its role and sums to the group figure', () => {
  const root = mkdtempSync(join(tmpdir(), 'khan-fake-proc-'));
  try {
    const process = (pid, comm, pgrp, pss, cmdline) => {
      mkdirSync(join(root, String(pid)));
      writeFileSync(join(root, String(pid), 'stat'), `${pid} (${comm}) S 1 ${pgrp} ${pgrp} 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 100 1000 100 18446744073709551615`);
      writeFileSync(join(root, String(pid), 'smaps_rollup'), `Rss: 1 kB\nPss:             ${pss} kB\n`);
      if (cmdline !== undefined) writeFileSync(join(root, String(pid), 'cmdline'), cmdline);
    };
    process(100, 'firefox', 100, 300, '/usr/bin/firefox\x00--headless\x00');
    process(101, 'Web Content', 100, 200, '/usr/lib/firefox/firefox\x00-contentproc\x00-childID\x002\x00-isForBrowser\x00-prefsLen\x00123\x00tab\x00');
    process(102, 'Utility Process', 100, 50, '/usr/lib/firefox/firefox\x00-contentproc\x00-childID\x003\x00utility\x00');
    process(103, 'chrome', 100, 70, '/opt/chrome\x00--type=renderer\x00--lang=en\x00');
    process(104, 'chrome', 100, 9); // no readable cmdline
    const options = {readFile: path => readFileSync(path, 'utf8'), listDir: readdirSync, procRoot: root};
    const plain = processGroupPss(100, options);
    assert.equal(plain.by_pid, undefined, 'detail is opt-in so existing receipts keep their shape');
    const detailed = processGroupPss(100, {...options, detail: true});
    assert.equal(detailed.pss_kb, plain.pss_kb);
    assert.deepEqual(detailed.by_pid.map(({pid, role, pss_kb}) => [pid, role, pss_kb]), [[100, 'browser', 300], [101, 'tab', 200], [102, 'utility', 50], [103, 'renderer', 70], [104, 'unknown', 9]]);
    assert.equal(detailed.by_pid.reduce((sum, row) => sum + row.pss_kb, 0), detailed.pss_kb);
    assert.equal(processRole('/usr/bin/firefox\x00--headless\x00'), 'browser');
    assert.equal(processRole('/usr/lib/firefox/firefox\x00-contentproc\x00-ipcHandle\x000\x00-appDir\x00/x\x001\x00forkserver\x00'), 'forkserver');
    assert.equal(processRole('/usr/lib/firefox/firefox\x00-contentproc\x00-appDir\x00/x\x00'), 'unknown');
    assert.equal(processRole('/usr/lib/firefox/firefox -contentproc -appDir /usr/lib/firefox/browser 5 tab\x00'), 'tab', 'Gecko rewrites some children into one space-separated string');
    assert.equal(processRole(''), 'unknown');
  } finally { rmSync(root, {recursive: true, force: true}); }
});

test('byte-level Wasm memory limits: defined, imported and shared memories', () => {
  const header = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
  const defined = Uint8Array.from([...header, 5, 4, 1, 1, 2, 10]); // memory section: one memory min 2 max 10
  assert.deepEqual(wasmMemoryLimits(defined), {imported: [], defined: [{min_pages: 2, max_pages: 10, shared: false}]});
  const unbounded = Uint8Array.from([...header, 5, 3, 1, 0, 1]);
  assert.deepEqual(wasmMemoryLimits(unbounded).defined, [{min_pages: 1, max_pages: null, shared: false}]);
  const name = [...Buffer.from('env')]; const memory = [...Buffer.from('memory')];
  const body = [1, 3, ...name, 6, ...memory, 2, 3, 2, 16];
  const imported = Uint8Array.from([...header, 2, body.length, ...body]); // import env.memory shared min 2 max 16
  assert.deepEqual(wasmMemoryLimits(imported).imported, [{module: 'env', name: 'memory', min_pages: 2, max_pages: 16, shared: true}]);
  assert.throws(() => wasmMemoryLimits(Uint8Array.from([1, 2, 3, 4, 5, 6, 7, 8])), RangeError);
  assert.throws(() => wasmMemoryLimits(Uint8Array.from([...header, 5, 9, 1, 1])), RangeError);
});

test('Accept-Encoding negotiation prefers br, then gzip, honours q=0 and the precompressed bytes round-trip', async () => {
  assert.equal(negotiate('gzip, deflate, br, zstd'), 'br');
  assert.equal(negotiate('gzip, deflate'), 'gzip');
  assert.equal(negotiate('br;q=0, gzip'), 'gzip');
  assert.equal(negotiate('identity'), 'identity');
  assert.equal(negotiate(undefined), 'identity');
  assert.equal(negotiate('BR'), 'br');
  const {brotliDecompressSync, gunzipSync} = await import('node:zlib');
  const file = new URL(import.meta.url).pathname;
  const entry = encodings(file);
  assert.deepEqual(brotliDecompressSync(entry.br), entry.identity);
  assert.deepEqual(gunzipSync(entry.gzip), entry.identity);
  assert.ok(entry.br.length < entry.identity.length);
});

const evidence = new URL('../../evidence/web/budgets/', import.meta.url);
test('retained budget receipts are consistent, claim nothing and never pass without samples', () => {
  const index = JSON.parse(readFileSync(new URL('index.json', evidence), 'utf8'));
  assert.equal(index.kind, 'khan-browser-budget-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const budgetsSha = createHash('sha256').update(budgetBytes).digest('hex');
  assert.equal(index.budgets_sha256, budgetsSha, 'index records the sha256 of the committed budgets-v1.json');
  const files = readdirSync(evidence).filter(name => name.endsWith('.json') && name !== 'index.json' && !name.endsWith('.samples.json')).sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  assert.ok(files.length >= 5);
  for (const gate of ['developer-effort-task-study', 'real-user-metrics-lcp-inp-cls', 'gpu-and-webgpu', 'mobile-and-low-end-devices', 'throttled-cpu-and-network', 'safari-macos-ios-android-windows', 'webkit-hidden-tab',
    'page-freeze-and-discard-lifecycle', 'memory-pressure-and-oom', 'long-session-leak']) assert.ok(index.unmeasured_gates.some(entry => entry.id === gate && entry.reason), `gate ${gate}`);
  const effort = index.unmeasured_gates.find(entry => entry.id === 'developer-effort-task-study');
  assert.match(effort.reason, /human participants/);
  let measured = 0; let verdictRows = 0;
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, evidence), 'utf8'));
    const samples = JSON.parse(readFileSync(new URL(entry.file.replace(/\.json$/, '.samples.json'), evidence), 'utf8'));
    assert.equal(samples.kind, 'khan-browser-budget-samples');
    assert.equal(receipt.kind, 'khan-browser-budget-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.label, 'shared-host-noisy');
    assert.equal(receipt.status, entry.status);
    assert.equal(receipt.inputs.budgets_sha256, budgetsSha);
    assert.match(receipt.inputs.compiler_sha256, /^[a-f0-9]{64}$/);
    for (const name of ['a', 'spin']) { assert.match(receipt.inputs.dists[name].manifest_sha256, /^[a-f0-9]{64}$/); assert.match(receipt.inputs.dists[name].build_id, /^[a-f0-9]{64}$/); }
    assert.ok(Array.isArray(receipt.host.loadavg_before) && receipt.host.loadavg_before.length === 3 && Array.isArray(receipt.host.loadavg_after) && receipt.host.nproc >= 1);
    assert.equal(entry.verdicts['within-budget'] + entry.verdicts['over-budget'] + entry.verdicts.unmeasured, Object.values({...receipt.passes, ...(receipt.hidden_tab ? {hidden_tab: receipt.hidden_tab} : {}), ...(receipt.offline ? {offline: receipt.offline} : {})}).reduce((sum, section) => sum + (section.rows?.length ?? 0), 0));
    if (receipt.status === 'unmeasured') {
      assert.ok(receipt.reason, `${entry.file} unmeasured without a reason`);
      assert.equal(entry.verdicts['within-budget'] + entry.verdicts['over-budget'], 0, 'no pass or miss is counted for an unmeasured engine');
      assert.ok(index.unmeasured_gates.some(gate => gate.id === receipt.profile_id && gate.kind === 'installed-but-not-runnable'), `${entry.file} is listed as a gate`);
      continue;
    }
    measured++;
    for (const [name, pass] of Object.entries(receipt.passes)) {
      assert.deepEqual(checkRows(pass.rows, budgets, name), [], `${entry.file}/${name}`);
      verdictRows += pass.rows.length;
      if (pass.status === 'unmeasured') { assert.ok(pass.reason); assert.ok(pass.rows.every(row => row.verdict === 'unmeasured')); continue; }
      assert.ok(pass.timer_resolution.min_nonzero_delta_ms > 0 && pass.timer_resolution.observations > 0);
      assert.equal(pass.cross_origin_isolated, name === 'isolated');
      const raw = samples.passes[name].full;
      assert.equal(raw.start.warm_samples_ms.length, 30);
      assert.equal(raw.fresh_document.total_samples_ms.length, 30);
      assert.equal(raw.workers.first_message_samples_ms.length, 30);
      for (const row of pass.rows) if (row.verdict !== 'unmeasured') assert.ok(row.n >= 1 && Number.isFinite(row.observed));
      // The control row is in the receipt and the Worker route is judged beside it.
      const control = pass.rows.find(row => row.id === 'ui.main_spin_control_blocking_ms');
      assert.ok(control && control.verdict !== 'unmeasured', `${entry.file}/${name}: the main-thread blocking control was not observed`);
    }
    for (const [name, section] of Object.entries({hidden_tab: receipt.hidden_tab, offline: receipt.offline})) {
      if (!section) continue;
      assert.deepEqual(checkRows(section.rows, budgets, name === 'hidden_tab' ? 'hidden-tab' : 'offline'), [], `${entry.file}/${name}`);
      verdictRows += section.rows.length;
      if (section.status === 'unmeasured') assert.ok(section.reason && section.rows.every(row => row.verdict === 'unmeasured'));
    }
    if (receipt.engine.family === 'webkit') assert.equal(receipt.hidden_tab.status, 'unmeasured');
    for (const [name, section] of Object.entries({...receipt.passes, hidden_tab: receipt.hidden_tab, offline: receipt.offline})) {
      if (section?.status === 'unmeasured') assert.ok(index.unmeasured_gates.some(gate => gate.id === `${receipt.profile_id}:${name}` && gate.reason), `${receipt.profile_id}:${name} unmeasured section is not listed as a gate`);
    }
  }
  assert.ok(measured >= 3);
  assert.ok(verdictRows > 0);
});
