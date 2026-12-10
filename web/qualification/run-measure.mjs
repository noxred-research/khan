#!/usr/bin/env node
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import {availableParallelism} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine} from './engines.mjs';
import {createMeasureServer, distSizes} from './measure-server.mjs';
import {buildRows, checkRows, firstView, pagePassMeasurements, processGroupPss, pssGrowthDuringWork, stageSamples, unmeasuredRows, validateBudgets} from './measure-lib.mjs';

/**
 * Budget / usability / lifecycle measurement (P013-T05, K028-AC02/03/04, K025-AC04) of the real web-dists built by the
 * production CLI, in every locally installed engine. Usage:
 *   node run-measure.mjs --dists <dir with dists.json, a/, spin/> --out <receipt dir> [--only <engine id>] [--cold <launches>]
 *        [--budgets <file>] [--skip-hidden] [--skip-offline] [--index-only]
 * Budgets are declared in budgets-v1.json BEFORE a recorded run; its SHA-256 is written into every receipt and a miss is a
 * retained `over-budget` row. Results are local observations on one shared, noisy host: qualification stays `not-qualified`.
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const flag = name => process.argv.includes(name);
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const load = () => readFileSync('/proc/loadavg', 'utf8').trim().split(' ').slice(0, 3).map(Number);

const distsDirectory = resolve(argument('--dists', ''));
if (!argument('--dists') || !existsSync(join(distsDirectory, 'dists.json'))) throw new Error('--dists <directory containing dists.json> is required');
const outDirectory = resolve(argument('--out', ''));
if (!argument('--out')) throw new Error('--out <receipt directory> is required');
const coldLaunches = Number(argument('--cold', '6'));
const budgetsPath = resolve(argument('--budgets', join(here, 'budgets-v1.json')));
const budgetBytes = readFileSync(budgetsPath);
const budgets = validateBudgets(JSON.parse(budgetBytes));
const distsJson = JSON.parse(readFileSync(join(distsDirectory, 'dists.json'), 'utf8'));
const dist = name => distsJson.dists.find(entry => entry.name === name) ?? (() => { throw new Error(`dists.json lists no dist ${name}`); })();
const loaderQuery = {add: dist('a').loader, spin: dist('spin').loader};

const readFile = path => readFileSync(path, 'utf8');
const pssOf = pgid => processGroupPss(pgid, {readFile, listDir: readdirSync});

/** One browser launch on one fresh page: resolves with the page report (or the launch failure / timeout) and the server log. */
async function pageRun(engine, {isolated, query, timeoutMs}) {
  const server = await createMeasureServer({distsRoot: distsDirectory, isolated});
  const launched = launchEngine(engine, `${server.origin}/?${new URLSearchParams(query)}`);
  server.sampler = () => { try { return pssOf(launched.child.pid); } catch (error) { return {error: String(error)}; } };
  const outcome = await Promise.race([
    server.report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolveTimeout => setTimeout(() => resolveTimeout({timeout: true}), timeoutMs)),
  ]);
  const stderr = launched.stderr();
  const flags = launched.flags;
  launched.stop();
  server.close();
  return {...outcome, events: server.events, stderr, flags: engine.family === 'webkit' ? [] : scrub(flags)};
}
const scrub = flags => flags.map(flag => flag.replace(/^--user-data-dir=.*/, '--user-data-dir=<private-profile>').replace(/^\/tmp\/khan-.*/, '<private-profile>'));
const failureReason = result => result.timeout ? 'no report within the deadline' : result.body ? `page error: ${result.body.error}` : `launch failure: ${JSON.stringify(result.launchFailure)}`;

async function passFor(engine, name, isolated) {
  const full = await pageRun(engine, {isolated, query: {mode: 'full', ...loaderQuery}, timeoutMs: 300000});
  if (!full.body?.ok) return {summary: {status: 'unmeasured', flags: full.flags, reason: failureReason(full), stderr_tail: full.stderr, rows: unmeasuredRows(budgets, name, failureReason(full))}, raw: {full_failure: failureReason(full)}};
  const colds = []; const coldFailures = [];
  for (let i = 0; i < coldLaunches; i++) {
    const cold = await pageRun(engine, {isolated, query: {mode: 'cold', ...loaderQuery}, timeoutMs: 120000});
    if (cold.body?.ok) colds.push({report: cold.body.cold, events: cold.events}); else coldFailures.push({launch: i, reason: failureReason(cold), stderr_tail: cold.stderr});
  }
  let forced;
  if (!isolated) {
    const result = await pageRun(engine, {isolated, query: {mode: 'cold', force: 'mvp', ...loaderQuery}, timeoutMs: 120000});
    forced = result.body?.ok ? {report: result.body.cold, events: result.events} : {failure: failureReason(result)};
  }
  const stages = stageSamples(full.events);
  const data = {full: full.body, colds, forced, stages, allFiles: distSizes(join(distsDirectory, 'a')), coldFailures};
  const measurements = pagePassMeasurements(name, data);
  const rows = buildRows(budgets, name, measurements);
  const problems = checkRows(rows, budgets, name);
  if (problems.length) throw new Error(`internal row inconsistency (${name}): ${problems.join('; ')}`);
  const view = colds.length ? firstView(colds[0].events) : undefined;
  const byFeature = {};
  for (const entry of [...colds, ...(forced?.report ? [forced] : [])]) byFeature[entry.report.selected] ??= {launches: 0, first_view: firstView(entry.events)};
  for (const entry of [...colds, ...(forced?.report ? [forced] : [])]) byFeature[entry.report.selected].launches++;
  return {
    summary: {
      status: 'measured', flags: full.flags, cross_origin_isolated: full.body.page.crossOriginIsolated, shared_array_buffer: full.body.page.sharedArrayBuffer,
      timer_resolution: full.body.timer_resolution, selected_feature_set: full.body.start.selected, cold_launches: {requested: coldLaunches, succeeded: colds.length, failures: coldFailures},
      first_view: view && {encodings: view.encodings, main_realm: view.main_realm, worker: view.worker, total: view.total},
      first_view_by_feature_set: Object.fromEntries(Object.entries(byFeature).map(([feature, entry]) => [feature, {launches: entry.launches, ...entry.first_view}])),
      all_files: {files: data.allFiles.files, identity_bytes: data.allFiles.identity, gzip9_bytes: data.allFiles.gzip, brotli11_bytes: data.allFiles.br},
      process_tree_pss: stages, process_tree_pss_growth_during_work: pssGrowthDuringWork(stages) ?? null, rows,
    },
    raw: {full: full.body, cold_launches: colds, forced_scalar_cold: forced, server_log_full_run: full.events},
  };
}

function expandNote() { return 'results are local observations on one shared, noisy host (label shared-host-noisy); no throttling, no real-user metrics'; }

async function main() {
  mkdirSync(outDirectory, {recursive: true});
  const only = argument('--only');
  const hidden = flag('--skip-hidden') ? undefined : await import('./hidden-tab-drivers.mjs');
  const offline = flag('--skip-offline') ? undefined : await import('./measure-offline.mjs');
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const loadBefore = load();
    const receipt = {
      schema_version: 1, kind: 'khan-browser-budget-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
      scope: 'declared local budgets (execution-ticket style, authored by this lane, not product-approved release budgets) for the add-app web-dist on one local engine: compressed payload, start/compile latency, memory/workers, UI responsiveness, hidden-tab behaviour and offline start; no real-user metrics, GPU, mobile, throttling or other hosts',
      measured_at_utc: new Date().toISOString(),
      label: 'shared-host-noisy',
      host: {...hostInfo(engine), nproc: availableParallelism(), loadavg_before: loadBefore},
      engine: engineInfo(engine),
      inputs: {budgets_file: 'khan/web/qualification/budgets-v1.json', budgets_sha256: sha256(budgetBytes), compiler_sha256: distsJson.compiler.sha256,
        dists: Object.fromEntries(['a', 'spin'].map(name => [name, {manifest_sha256: dist(name).manifest_sha256, build_id: dist(name).build_id, files: dist(name).files, source_sha256: dist(name).source_sha256}]))},
      passes: {},
    };
    const samples = {schema_version: 1, kind: 'khan-browser-budget-samples', profile_id: engine.id, passes: {}};
    if (!existsSync(engine.path)) {
      receipt.status = 'unmeasured'; receipt.reason = 'executable not present on this host';
    } else {
      for (const [name, isolated] of [['plain', false], ['isolated', true]]) {
        const {summary, raw} = await passFor(engine, name, isolated);
        receipt.passes[name] = summary; samples.passes[name] = raw;
        if (summary.status === 'measured' && !receipt.engine.user_agent) receipt.engine.user_agent = raw.full.page.userAgent;
      }
      if (engine.family === 'chromium' || engine.family === 'gecko') {
        if (hidden) { const result = await hidden.runHiddenTab(engine, {distsRoot: distsDirectory, loaderQuery, budgets}); receipt.hidden_tab = result.summary; samples.hidden_tab = result.raw; }
      } else { const reason = `no page-visibility automation driver for the ${engine.family} family on this host (WebKitGTK exposes no CDP/BiDi endpoint here); WebKit hidden-tab is an unmeasured gate`; receipt.hidden_tab = {status: 'unmeasured', reason, rows: unmeasuredRows(budgets, 'hidden-tab', reason)}; }
      if (offline) { const result = await offline.runOfflineMeasure(engine, {distsRoot: distsDirectory, budgets, pssOf}); receipt.offline = result.summary; samples.offline = result.raw; }
      const states = Object.values(receipt.passes).map(pass => pass.status);
      receipt.status = states.every(state => state === 'measured') ? 'measured' : states.every(state => state === 'unmeasured') ? 'unmeasured' : 'partially-measured';
      if (receipt.status === 'unmeasured') receipt.reason = Object.values(receipt.passes)[0].reason;
    }
    receipt.host.loadavg_after = load();
    receipt.note = expandNote();
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    writeFileSync(join(outDirectory, `${engine.id}.samples.json`), `${JSON.stringify(samples, null, 1)}\n`);
    const tally = rows => rows.reduce((counts, row) => ({...counts, [row.verdict]: (counts[row.verdict] ?? 0) + 1}), {});
    console.log(engine.id, receipt.status, JSON.stringify(Object.fromEntries(Object.entries({...receipt.passes, hidden_tab: receipt.hidden_tab, offline: receipt.offline}).filter(([, section]) => section).map(([name, section]) => [name, section.rows ? tally(section.rows) : section.status]))));
  }
  writeIndex();
}

/** Environments and measurements that were not and could not be taken here. They are gates, never silent omissions. */
const UNMEASURED_GATES = [
  {id: 'developer-effort-task-study', reason: 'developer effort and task-study evidence (time to first working integration, misreadings, error-message usability) needs human participants; none took part, so no number exists (P013-T05 usability gate)'},
  {id: 'real-user-metrics-lcp-inp-cls', reason: 'LCP, INP and CLS are field metrics of real users on real pages; only synthetic main-thread ticker gaps on a fixture page were measured'},
  {id: 'gpu-and-webgpu', reason: 'out of scope: no GPU, adapter or WebGPU measurement'},
  {id: 'mobile-and-low-end-devices', reason: 'no phone, tablet or low-end CPU was driven; every number is from one desktop-class Linux host with many cores'},
  {id: 'throttled-cpu-and-network', reason: 'no CPU throttling, bandwidth limit or latency was applied; loopback http only, so transfer time is not representative of any network'},
  {id: 'safari-macos-ios-android-windows', reason: 'no Safari/macOS, iOS, Android or Windows host was driven; WebKitGTK is not Safari'},
  {id: 'webkit-hidden-tab', reason: 'no automation endpoint for Epiphany/WebKitGTK was available, so tab-visibility behaviour was not driven'},
  {id: 'page-freeze-and-discard-lifecycle', reason: 'the Page Lifecycle freeze/resume/discard states (browser freezes a tab after minutes hidden, intensive timer throttling after 5 minutes) were not driven; only a seconds-long hidden interval was measured'},
  {id: 'memory-pressure-and-oom', reason: 'no memory pressure, out-of-memory or quota-exhaustion condition was induced'},
  {id: 'long-session-leak', reason: 'sessions lasted seconds; no soak run detected or ruled out a leak'},
  {id: 'transfer-over-real-network-with-headers-and-tls', reason: 'payload counts response bodies on plain loopback http; HTTP header bytes, TLS and HTTP/2 framing are not included'},
  {id: 'other-browser-versions-and-channels', reason: 'only the single installed build of each engine was run'},
];

function writeIndex() {
  const receipts = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json' && !name.endsWith('.samples.json')).sort().map(file => {
    const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8'));
    const sections = {...receipt.passes, ...(receipt.hidden_tab ? {hidden_tab: receipt.hidden_tab} : {}), ...(receipt.offline ? {offline: receipt.offline} : {})};
    const verdicts = {'within-budget': 0, 'over-budget': 0, unmeasured: 0};
    for (const section of Object.values(sections)) for (const row of section.rows ?? []) verdicts[row.verdict]++;
    return {file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, verdicts, receipt};
  });
  const blocked = receipts.filter(entry => entry.status === 'unmeasured').map(entry => ({id: entry.profile_id, kind: 'installed-but-not-runnable', reason: entry.receipt.reason ?? 'not launched', missing_shared_libraries: entry.receipt.engine.missing_shared_libraries}));
  const first = receipts[0].receipt;
  // Sections of an otherwise measured engine that could not be driven (drive failure, API absent for the whole section) are gates too.
  const sectionGates = receipts.filter(entry => entry.status !== 'unmeasured').flatMap(entry => Object.entries({...entry.receipt.passes, hidden_tab: entry.receipt.hidden_tab, offline: entry.receipt.offline})
    .filter(([, section]) => section?.status === 'unmeasured').map(([name, section]) => ({id: `${entry.profile_id}:${name}`, kind: 'section-unmeasured', reason: section.reason})));
  const index = {
    schema_version: 1, kind: 'khan-browser-budget-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Declared local budgets measured on the real web-dists on one shared Linux host; execution-ticket style budgets authored by the measuring lane, not product-approved release budgets. A budget miss is retained as over-budget; nothing was tuned after measuring.',
    budgets_sha256: first.inputs.budgets_sha256, compiler_sha256: first.inputs.compiler_sha256,
    receipts: receipts.map(({receipt, ...entry}) => entry),
    unmeasured_gates: [...blocked, ...sectionGates, ...UNMEASURED_GATES],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

if (flag('--index-only')) writeIndex(); else await main();
process.exit(0);
