/**
 * Pure helpers of the budget/lifecycle measurement lane (run-measure.mjs, measure-page.mjs, hidden-tab-*.mjs).
 * Browser pages import this module too, so it has no Node-only import; the /proc reader takes injected file functions.
 *
 * Honesty rules encoded here: samples must be a non-empty list of finite numbers (nothing is invented for an empty
 * measurement); percentiles are nearest-rank; a verdict is never `within-budget` without samples; every row names the
 * memory/timing domain it measures and a measurement without instrumentation is `unmeasured` with a reason.
 */

export const DOMAINS = Object.freeze(['request-count', 'wire-bytes', 'wall-clock', 'wasm-linear-memory', 'js-heap', 'ua-specific-memory', 'process-tree-pss', 'worker-count', 'main-thread-gap', 'visibility']);
export const VERDICTS = Object.freeze(['within-budget', 'over-budget', 'unmeasured']);
// A budget applies to one or more receipt sections: the two page passes, the hidden-tab drive and the offline drive.
export const SECTIONS = Object.freeze(['plain', 'isolated', 'hidden-tab', 'offline']);

function requireSamples(samples, what = 'samples') {
  if (!Array.isArray(samples) || samples.length === 0) throw new RangeError(`${what} must be a non-empty array`);
  for (const value of samples) if (typeof value !== 'number' || !Number.isFinite(value)) throw new RangeError(`${what} must contain only finite numbers, got ${String(value)}`);
}

/** Nearest-rank percentile (1-based rank ceil(p/100 * n)) of an unsorted sample list. */
export function percentileNearestRank(samples, percentile) {
  requireSamples(samples);
  if (typeof percentile !== 'number' || !(percentile > 0 && percentile <= 100)) throw new RangeError('percentile must be in (0, 100]');
  const sorted = [...samples].sort((a, b) => a - b);
  return sorted[Math.max(1, Math.ceil(percentile / 100 * sorted.length)) - 1];
}

export function summarize(samples) {
  requireSamples(samples);
  const sorted = [...samples].sort((a, b) => a - b);
  const rank = percentile => sorted[Math.max(1, Math.ceil(percentile / 100 * sorted.length)) - 1];
  return {n: sorted.length, min: sorted[0], p50: rank(50), p95: rank(95), max: sorted.at(-1), estimator: 'nearest-rank'};
}

/**
 * Observed minimum non-zero delta of a clock. `now` is injected (performance.now in a page). The loop runs until
 * `observations` distinct advances were seen or `maxReads` reads elapsed; a clock that never advances is an error,
 * never a resolution of zero.
 */
export function timerResolution(now, {observations = 200, maxReads = 5_000_000} = {}) {
  const deltas = [];
  let last = now();
  for (let reads = 0; reads < maxReads && deltas.length < observations; reads++) {
    const current = now();
    if (!Number.isFinite(current)) throw new RangeError('clock returned a non-finite value');
    if (current !== last) { deltas.push(Math.abs(current - last)); last = current; }
  }
  if (deltas.length === 0) throw new RangeError('clock did not advance; resolution is unmeasured');
  return {min_nonzero_delta_ms: Math.min(...deltas), observations: deltas.length};
}

/** Main-thread ticker statistics from monotonically increasing tick timestamps (ms). */
export function gapStats(timestamps, {thresholdMs = 50} = {}) {
  requireSamples(timestamps, 'tick timestamps');
  if (timestamps.length < 2) throw new RangeError('at least two ticks are required to observe a gap');
  const gaps = [];
  for (let i = 1; i < timestamps.length; i++) {
    const gap = timestamps[i] - timestamps[i - 1];
    if (gap < 0) throw new RangeError('tick timestamps must not decrease');
    gaps.push(gap);
  }
  const summary = summarize(gaps);
  return {ticks: timestamps.length, gaps: gaps.length, max_gap_ms: summary.max, p95_gap_ms: summary.p95, median_gap_ms: summary.p50, over_threshold: gaps.filter(gap => gap > thresholdMs).length, threshold_ms: thresholdMs};
}

/** Parse the `Pss:` line (kB) of /proc/<pid>/smaps_rollup. Returns undefined when the file has no Pss line. */
export function parseSmapsRollupPss(text) {
  const match = /^Pss:\s+(\d+) kB$/m.exec(text);
  return match ? Number(match[1]) : undefined;
}

/** `pid (comm) S ppid pgrp ...`; comm may contain spaces and parentheses, so split at the last `)`. */
export function parseProcStat(text) {
  const close = text.lastIndexOf(')');
  const open = text.indexOf('(');
  if (open < 0 || close < open) return undefined;
  const rest = text.slice(close + 2).split(' ');
  const pgrp = Number(rest[2]);
  return Number.isInteger(pgrp) ? {pid: Number(text.slice(0, open)), comm: text.slice(open + 1, close), state: rest[0], ppid: Number(rest[1]), pgrp} : undefined;
}

/**
 * Process role from /proc/<pid>/cmdline (NUL-separated; Gecko rewrites the argument block of some children into one space-separated string): Chromium names it in `--type=<role>`, Gecko child processes
 * (`-contentproc`) end their command line with it (`tab`, `utility`, `rdd`, `socket`, `gpu`, `forkserver`, ...). A command
 * line with neither is the `browser` (parent) process; an unreadable or empty one is `unknown`. A role is a label for
 * attribution, never a security statement.
 */
export function processRole(cmdline) {
  const args = cmdline.split(/[\0 ]+/).filter(arg => arg !== '');
  if (args.length === 0) return 'unknown';
  const typed = args.find(arg => arg.startsWith('--type='));
  if (typed) return typed.slice('--type='.length);
  if (args.includes('-contentproc')) return /^[a-z]+$/.test(args.at(-1)) ? args.at(-1) : 'unknown';
  return 'browser';
}

/**
 * Sum the proportional set size (domain process-tree-pss) over every process of one process group. `exclude` drops
 * helper processes of the harness (Xvfb, xvfb-run) that share the group but are not the browser. Processes that
 * vanish or cannot be read are counted in `unreadable`, never silently treated as zero-size browser processes.
 * With `detail`, every counted process is also listed (`by_pid`: pid, ppid, comm, role, pss_kb) so a caller can attribute a
 * change to the processes that own it instead of to the group sum.
 */
export function processGroupPss(pgid, {readFile, listDir, procRoot = '/proc', exclude = ['Xvfb', 'xvfb-run', 'xauth', 'Xorg'], detail = false}) {
  let pssKb = 0; let counted = 0; let unreadable = 0; let excluded = 0;
  const byComm = {}; const byPid = [];
  for (const entry of listDir(procRoot)) {
    if (!/^\d+$/.test(entry)) continue;
    let stat;
    try { stat = parseProcStat(readFile(`${procRoot}/${entry}/stat`)); } catch { continue; }
    if (!stat || stat.pgrp !== pgid) continue;
    if (exclude.includes(stat.comm)) { excluded++; continue; }
    let pss;
    try { pss = parseSmapsRollupPss(readFile(`${procRoot}/${entry}/smaps_rollup`)); } catch { pss = undefined; }
    if (pss === undefined) { unreadable++; continue; }
    pssKb += pss; counted++;
    byComm[stat.comm] = (byComm[stat.comm] ?? 0) + 1;
    if (detail) {
      let role = 'unknown';
      try { role = processRole(readFile(`${procRoot}/${entry}/cmdline`)); } catch { /* the process may have exited */ }
      byPid.push({pid: stat.pid, ppid: stat.ppid, comm: stat.comm, role, pss_kb: pss});
    }
  }
  const result = {pss_kb: pssKb, processes: counted, unreadable, excluded_helpers: excluded, by_comm: Object.fromEntries(Object.entries(byComm).sort())};
  if (detail) result.by_pid = byPid.sort((a, b) => a.pid - b.pid);
  return result;
}

/** Read an unsigned LEB128 at `at`; returns [value, next]. */
function leb(bytes, at) {
  let value = 0; let scale = 1;
  for (let i = 0; i < 5; i++) {
    if (at >= bytes.length) throw new RangeError('truncated LEB128');
    const byte = bytes[at++];
    value += (byte & 0x7f) * scale; scale *= 128;
    if ((byte & 0x80) === 0) return [value, at];
  }
  throw new RangeError('LEB128 too long');
}

/**
 * Declared linear-memory limits (in 64 KiB pages) of a Wasm binary: memories imported from `env` and memories defined by
 * the memory section. Only sections 2 and 5 are read; this is a measurement helper, not the engine admission path.
 */
export function wasmMemoryLimits(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length < 8 || bytes[0] !== 0 || bytes[1] !== 0x61 || bytes[2] !== 0x73 || bytes[3] !== 0x6d) throw new RangeError('not a Wasm binary');
  const limits = {imported: [], defined: []};
  let at = 8;
  const readLimits = () => {
    const flags = bytes[at++];
    if (flags & 4) throw new RangeError('memory64 limits are not supported by this helper');
    let min; let max;
    [min, at] = leb(bytes, at);
    if (flags & 1) [max, at] = leb(bytes, at);
    return {min_pages: min, max_pages: max ?? null, shared: Boolean(flags & 2)};
  };
  while (at < bytes.length) {
    const id = bytes[at++];
    let size; [size, at] = leb(bytes, at);
    const end = at + size;
    if (end > bytes.length) throw new RangeError('truncated section');
    if (id === 2) {
      let count; [count, at] = leb(bytes, at);
      for (let i = 0; i < count; i++) {
        let length; [length, at] = leb(bytes, at); const module = new TextDecoder().decode(bytes.subarray(at, at + length)); at += length;
        [length, at] = leb(bytes, at); const name = new TextDecoder().decode(bytes.subarray(at, at + length)); at += length;
        const kind = bytes[at++];
        if (kind === 0) [, at] = leb(bytes, at);
        else if (kind === 1) { at++; const flags = bytes[at++]; [, at] = leb(bytes, at); if (flags & 1) [, at] = leb(bytes, at); }
        else if (kind === 2) limits.imported.push({module, name, ...readLimits()});
        else if (kind === 3) at += 2;
        else if (kind === 4) { at++; [, at] = leb(bytes, at); }
        else throw new RangeError(`unknown import kind ${kind}`);
      }
    } else if (id === 5) {
      let count; [count, at] = leb(bytes, at);
      for (let i = 0; i < count; i++) limits.defined.push(readLimits());
    }
    at = end;
  }
  return limits;
}

/**
 * Evaluate one declared budget against one measurement.
 * measurement: `{unmeasured: reason}` | `{summary}` (from summarize) | `{value, n}`.
 * `budget.statistic` selects min|p50|p95|max from a summary. direction `max`: observed must be <= threshold;
 * `min`: observed must be >= threshold. A missing, empty or non-finite observation is `unmeasured` with a reason; it is
 * never `within-budget`.
 */
export function evaluateBudget(budget, measurement) {
  const row = {id: budget.id, metric: budget.metric, domain: budget.domain, unit: budget.unit, statistic: budget.statistic, direction: budget.direction, threshold: budget.threshold};
  if (measurement?.unmeasured) return {...row, observed: null, n: 0, verdict: 'unmeasured', reason: String(measurement.unmeasured)};
  let value; let n;
  if (measurement?.summary) {
    if (!['min', 'p50', 'p95', 'max'].includes(budget.statistic)) throw new RangeError(`budget ${budget.id} statistic ${budget.statistic} is not a summary statistic`);
    ({n} = measurement.summary); value = measurement.summary[budget.statistic];
  } else if (measurement && 'value' in measurement) { value = measurement.value; n = measurement.n ?? 1; }
  if (!Number.isFinite(value) || !Number.isInteger(n) || n < 1) return {...row, observed: null, n: 0, verdict: 'unmeasured', reason: 'no finite observation or sample count'};
  const within = budget.direction === 'max' ? value <= budget.threshold : budget.direction === 'min' ? value >= budget.threshold : undefined;
  if (within === undefined) throw new RangeError(`budget ${budget.id} has unknown direction ${budget.direction}`);
  return {...row, observed: value, n, verdict: within ? 'within-budget' : 'over-budget'};
}

/** Structural check of declared budgets before use (ids unique, domains known, thresholds finite). Throws on a defect. */
export function validateBudgets(document) {
  if (!document || document.schema_version !== 1 || document.kind !== 'khan-web-budgets' || !Array.isArray(document.budgets) || document.budgets.length === 0) throw new RangeError('not a khan-web-budgets v1 document');
  const ids = new Set();
  for (const budget of document.budgets) {
    for (const field of ['id', 'metric', 'domain', 'unit', 'statistic', 'direction', 'threshold', 'rationale', 'adr', 'sections']) if (budget[field] === undefined || budget[field] === '') throw new RangeError(`budget ${budget.id ?? '?'} lacks ${field}`);
    if (ids.has(budget.id)) throw new RangeError(`duplicate budget id ${budget.id}`);
    ids.add(budget.id);
    if (!DOMAINS.includes(budget.domain)) throw new RangeError(`budget ${budget.id} has unknown domain ${budget.domain}`);
    if (!Array.isArray(budget.sections) || budget.sections.length === 0 || budget.sections.some(section => !SECTIONS.includes(section))) throw new RangeError(`budget ${budget.id} has bad sections`);
    if (!['max', 'min'].includes(budget.direction) || !Number.isFinite(budget.threshold)) throw new RangeError(`budget ${budget.id} has a bad direction or threshold`);
  }
  return document;
}

/**
 * Consistency of one receipt section's rows against the budgets file: one row per budget applicable to the section, every verdict known, a
 * verdict of `within-budget`/`over-budget` always has samples (n >= 1) and a finite observation, and `unmeasured`
 * rows carry a reason. Returns a list of problems (empty when consistent).
 */
export function checkRows(rows, budgets, section) {
  const problems = [];
  const applicable = budgets.budgets.filter(budget => budget.sections.includes(section));
  const byId = new Map(rows.map(row => [row.id, row]));
  if (byId.size !== rows.length) problems.push('duplicate row ids');
  for (const budget of applicable) {
    const row = byId.get(budget.id);
    if (!row) { problems.push(`missing row ${budget.id}`); continue; }
    if (!VERDICTS.includes(row.verdict)) problems.push(`${budget.id}: unknown verdict ${row.verdict}`);
    if (row.threshold !== budget.threshold || row.direction !== budget.direction || row.unit !== budget.unit || row.domain !== budget.domain) problems.push(`${budget.id}: row differs from the declared budget`);
    if (row.verdict === 'unmeasured') { if (!row.reason || row.observed !== null || row.n !== 0) problems.push(`${budget.id}: unmeasured row needs a reason, null observation and n 0`); }
    else {
      if (!(Number.isInteger(row.n) && row.n >= 1) || !Number.isFinite(row.observed)) problems.push(`${budget.id}: ${row.verdict} without samples`);
      const within = budget.direction === 'max' ? row.observed <= budget.threshold : row.observed >= budget.threshold;
      if ((row.verdict === 'within-budget') !== within) problems.push(`${budget.id}: verdict ${row.verdict} contradicts observation ${row.observed} vs ${budget.direction} ${budget.threshold}`);
    }
  }
  for (const row of rows) if (!applicable.some(budget => budget.id === row.id)) problems.push(`row ${row.id} has no declared budget for section ${section}`);
  return problems;
}

/** Evaluate every budget applicable to `section`; a budget without a produced measurement is unmeasured with a reason. */
export function buildRows(budgets, section, measurements) {
  return budgets.budgets.filter(budget => budget.sections.includes(section)).map(budget => evaluateBudget(budget, measurements[budget.id] ?? {unmeasured: 'no measurement was produced for this metric'}));
}

const totals = requests => ({requests: requests.length, identity_bytes: requests.reduce((sum, item) => sum + item.identity, 0), sent_bytes: requests.reduce((sum, item) => sum + item.sent, 0)});

/**
 * First-view payload from one cold launch's server event log. Requests between `load-start` and `load-end` belong to the
 * main realm (manifest, selected module, loader ES-module graph); requests between `load-end` and `worker-end` are the
 * Worker's own fetches (worker file and the runtime modules it imports; a Worker realm has its own module map, so shared
 * modules are fetched again and counted again). Bytes are response bodies the server sent.
 */
export function firstView(events) {
  const phases = {before: [], main: [], worker: [], after: []};
  let phase = 'before';
  for (const event of events) {
    if (event.type === 'stage') { if (event.name === 'load-start') phase = 'main'; else if (event.name === 'load-end') phase = 'worker'; else if (event.name === 'worker-end') phase = 'after'; continue; }
    if (event.type === 'request' && event.status === 200) phases[phase].push(event);
  }
  const all = [...phases.main, ...phases.worker];
  return {main_realm: totals(phases.main), worker: totals(phases.worker), total: totals(all), encodings: [...new Set(all.map(item => item.encoding))].sort(),
    per_request: all.map(item => ({path: item.path, encoding: item.encoding, identity: item.identity, sent: item.sent}))};
}

/** PSS samples (kB, domain process-tree-pss) recorded at the server's stage markers. */
export function stageSamples(events) {
  const samples = {};
  for (const event of events) if (event.type === 'stage' && event.sample) samples[event.name] = event.sample;
  return samples;
}

const FEATURE_SETS = ['mvp', 'simd128', 'threads'];
const PAGE_BYTES = 65536;
// A Wasm memory without a declared maximum can grow to the wasm32 address-space ceiling; that is what an absent maximum means.
const WASM32_CEILING_BYTES = 4294967296;
const summaryOf = (samples, reason) => samples?.length ? {summary: summarize(samples)} : {unmeasured: reason};

/**
 * Budget measurements of one page pass from the raw results of run-measure.mjs. `data`: `{full, colds, stages, allFiles}`
 * where `full` is the mode=full page report, `colds` the successful mode=cold launches (`{report, events}`), `stages`
 * the PSS samples keyed by stage and `allFiles` the static dist sizes. Missing instrumentation yields `{unmeasured: reason}`.
 */
export function pagePassMeasurements(section, {full, colds, stages, allFiles}) {
  const measurements = {};
  const views = colds.map(cold => firstView(cold.events));
  if (views.length === 0) {
    for (const id of ['payload.first_view_br_bytes', 'payload.first_view_requests', 'start.fresh_browser_ms']) measurements[id] = {unmeasured: 'no cold launch produced a report'};
  } else {
    const nonBrotli = views.find(view => view.encodings.some(encoding => encoding !== 'br'));
    measurements['payload.first_view_br_bytes'] = nonBrotli ? {unmeasured: `engine negotiated ${nonBrotli.encodings.join('+')} instead of br`} : {value: Math.max(...views.map(view => view.total.sent_bytes)), n: views.length};
    measurements['payload.first_view_requests'] = {value: Math.max(...views.map(view => view.total.requests)), n: views.length};
    measurements['start.fresh_browser_ms'] = {summary: summarize(colds.map(cold => cold.report.import_loader_graph_ms + cold.report.load_package_ms))};
  }
  measurements['payload.all_files_br_bytes'] = {value: allFiles.br, n: allFiles.files};
  measurements['start.fresh_document_ms'] = summaryOf(full.fresh_document?.total_samples_ms, 'no fresh-document samples');
  measurements['start.warm_load_ms'] = summaryOf(full.start.warm_samples_ms, 'no warm load samples');
  for (const feature of FEATURE_SETS) {
    const row = full.modules[feature];
    const reason = row?.unmeasured ? `${feature} module could not be compiled/instantiated here: ${row.unmeasured}` : `no ${feature} module row`;
    measurements[`compile.${feature}.warm_ms`] = row?.compile ? {summary: row.compile.warm} : {unmeasured: reason};
    measurements[`instantiate.${feature}.warm_ms`] = row?.instantiate ? {summary: row.instantiate.warm} : {unmeasured: reason};
  }
  const modules = Object.values(full.modules);
  const declared = modules.map(row => { const limit = row.declared_memory.defined[0] ?? row.declared_memory.imported[0]; return limit ? (limit.max_pages === null ? WASM32_CEILING_BYTES : limit.max_pages * PAGE_BYTES) : undefined; }).filter(value => value !== undefined);
  measurements['memory.wasm_declared_max_bytes'] = declared.length ? {value: Math.max(...declared), n: declared.length} : {unmeasured: 'no module declares a memory'};
  const observed = modules.map(row => row.observed_memory_bytes).filter(value => Number.isFinite(value));
  measurements['memory.wasm_observed_bytes'] = observed.length ? {value: Math.max(...observed), n: observed.length} : {unmeasured: 'no module could be instantiated to observe its memory'};
  measurements['memory.js_heap_used_after_work_bytes'] = full.heap.after_work ? {value: full.heap.after_work.used_bytes, n: 1} : {unmeasured: 'performance.memory is not implemented by this engine (js-heap domain is Chromium-only)'};
  measurements['memory.ua_specific_bytes'] = full.ua_memory?.bytes !== undefined ? {value: full.ua_memory.bytes, n: 1} : {unmeasured: full.ua_memory?.unmeasured ?? 'no ua-specific-memory result'};
  const before = stages['before-page-load']; const after = stages['after-work'];
  const sampled = before?.pss_kb !== undefined && after?.pss_kb !== undefined && before.processes > 0 && after.processes > 0;
  // A fall in summed PSS between the two samples is not negative growth: startup transients, exited helper processes and
  // shared-page re-attribution make the two sums incomparable, so such a pair claims nothing.
  measurements['memory.process_tree_pss_delta_kb'] = !sampled ? {unmeasured: 'process-tree PSS could not be sampled at both stage markers'}
    : after.pss_kb < before.pss_kb ? {unmeasured: `summed process-tree PSS fell from ${before.pss_kb} kB (${before.processes} processes, sampled at the document request) to ${after.pss_kb} kB (${after.processes} processes, after the work): process start-up transients and exits dominate, so no growth is observable with this sampling`}
    : {value: after.pss_kb - before.pss_kb, n: 1};
  measurements['workers.max_live'] = {value: full.workers.max_live_total, n: full.workers.created_total};
  measurements['workers.first_message_p95_ms'] = {summary: full.workers.first_message};
  measurements['workers.end_to_end_p95_ms'] = {summary: full.workers.end_to_end};
  measurements['ui.loading_max_gap_ms'] = {value: full.ui.loading.interval.max_gap_ms, n: full.ui.loading.interval.ticks};
  measurements['ui.worker_spin_max_gap_ms'] = {summary: summarize(full.ui.worker_spin_runs.map(run => run.interval.max_gap_ms))};
  measurements['ui.main_spin_control_blocking_ms'] = {summary: summarize(full.ui.main_spin_runs.map(run => run.interval.max_gap_ms))};
  return measurements;
}

const median = values => percentileNearestRank(values, 50);

/**
 * Hidden-tab measurements from the raw drive of one engine. `raw`: `{visible, hidden, transitions}` where each phase is
 * `{state_start, ticks, spins[], loads[]}`. If the page never reported `hidden` while the hidden phase ran, every hidden
 * row is unmeasured: a throttling number from a visible tab would be a different experiment.
 */
export function hiddenMeasurements(raw) {
  const measurements = {};
  const states = [raw.hidden?.state_start?.visibilityState, raw.hidden?.ticks?.state_before, raw.hidden?.ticks?.state_after, ...(raw.hidden?.spins ?? []).flatMap(spin => [spin.state_before, spin.state_after]), ...(raw.hidden?.loads ?? []).flatMap(load => [load.state_before, load.state_after])];
  const confirmed = states.length > 0 && states.every(state => state === 'hidden') && raw.visible?.state_start?.visibilityState === 'visible';
  if (!confirmed) {
    const reason = `tab did not report hidden for the whole hidden phase (observed ${JSON.stringify([...new Set(states)])}; visible phase started ${raw.visible?.state_start?.visibilityState}); no hidden-tab behaviour is claimed`;
    for (const id of ['hidden.worker_job_completed', 'hidden.worker_spin_slowdown_ratio', 'hidden.load_ms']) measurements[id] = {unmeasured: reason};
    return {measurements, confirmed};
  }
  const hiddenSpins = raw.hidden.spins; const visibleSpins = raw.visible.spins;
  const completed = hiddenSpins.every(spin => spin.status === 'success') && hiddenSpins.every(spin => spin.value === visibleSpins[0].value) ? 1 : 0;
  measurements['hidden.worker_job_completed'] = {value: completed, n: hiddenSpins.length};
  if (completed && visibleSpins.every(spin => spin.status === 'success')) measurements['hidden.worker_spin_slowdown_ratio'] = {value: median(hiddenSpins.map(spin => spin.ms)) / median(visibleSpins.map(spin => spin.ms)), n: hiddenSpins.length};
  else measurements['hidden.worker_spin_slowdown_ratio'] = {unmeasured: 'a Worker spin job did not complete, so no completion-time ratio exists'};
  measurements['hidden.load_ms'] = {summary: summarize(raw.hidden.loads.map(load => load.ms))};
  return {measurements, confirmed};
}

/** Every budget applicable to `section` as an unmeasured row with one shared reason (an engine or drive that could not run). */
export function unmeasuredRows(budgets, section, reason) {
  return budgets.budgets.filter(budget => budget.sections.includes(section)).map(budget => evaluateBudget(budget, {unmeasured: reason}));
}

/**
 * Offline-start measurements from the page report of measure-offline-page.mjs. Offline start is only measured when the page
 * got service workers; a run whose offline starts did not all execute `add` to 42 is not summarized.
 */
export function offlineMeasurements(body, staged) {
  const measurements = {};
  const unavailable = body.offline?.unavailable;
  const executed = (list, values) => list?.length > 0 && values.every(value => value === '42');
  if (unavailable) { for (const id of ['offline.staged_bytes', 'offline.stage_ms', 'offline.start_p95_ms', 'offline.network_requests', 'offline.executed']) measurements[id] = {unmeasured: unavailable}; return measurements; }
  measurements['offline.staged_bytes'] = staged.length ? {value: Math.max(...staged.map(stage => stage.bytes)), n: staged.length} : {unmeasured: 'no stage-start/stage-end window captured any release request'};
  measurements['offline.stage_ms'] = {summary: body.staging.stage};
  measurements['offline.start_p95_ms'] = body.offline.summary ? {summary: body.offline.summary} : {unmeasured: `an offline start did not complete: ${JSON.stringify([...new Set(body.offline.values)])}`};
  measurements['offline.network_requests'] = Number.isInteger(body.offline.network_requests_to_release_urls) ? {value: body.offline.network_requests_to_release_urls, n: body.offline.samples_ms.length} : {unmeasured: 'server did not report the refused-request count'};
  measurements['offline.executed'] = {value: executed(body.offline.samples_ms, body.offline.values) ? 1 : 0, n: body.offline.samples_ms.length};
  return measurements;
}

/** Informational PSS change inside the already running page (page-ready -> after-work); not a budget. Undefined when a sample is missing. */
export function pssGrowthDuringWork(stages) {
  const from = stages['page-ready']; const to = stages['after-work'];
  if (from?.pss_kb === undefined || to?.pss_kb === undefined) return undefined;
  return {domain: 'process-tree-pss', from_stage: 'page-ready', to_stage: 'after-work', from_kb: from.pss_kb, to_kb: to.pss_kb, delta_kb: to.pss_kb - from.pss_kb, processes_from: from.processes, processes_to: to.processes};
}
