#!/usr/bin/env node
// CPU VM Worker process-memory and CPU-time observation (P012-T02, P013-T05). For every locally installed engine it serves the shipped
// loader, Worker, pinned artifact and corpus from a loopback origin, lets a real page run sixty module-Worker sessions and samples the
// browser's whole process group (summed PSS from /proc/<pid>/smaps_rollup, CPU time from /proc/<pid>/stat) at stage markers the page
// fetches. Verdicts come only from vm-resources-budgets-v1.json, declared before the first run. Engines that cannot run are recorded
// unmeasured with the observed reason. Nothing here qualifies an engine.
// Usage: vm-resources-run.mjs [--out <receipt dir>] [--only <engine-id>] [--deadline-ms N] [--mode sessions|leak-positive|scaling|null-worker|warm-only|none] [--sessions N (scaling, null-worker)] [--idle-ms N (scaling, null-worker)] [--repeat K (control and scaling only)]
// `--mode warm-only|none` runs the control pages (no cycle sessions / no Worker at all) and `--mode scaling --sessions N` runs N sessions: same markers and
// sampling, no budget verdicts (the budgets are defined for the 60-session run).
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { extname, join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { engineInfo, engines, hostInfo, launchEngine, unmeasuredReason } from '../../web/qualification/engines.mjs';
import { parseProcStat, processGroupPss } from '../../web/qualification/measure-lib.mjs';
import { attribute } from './vm-resources-attribution.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..');
const vmRoot = resolve(here, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const TYPES = { '.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wasm': 'application/wasm' };
const PAGE_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; worker-src 'self'";
const WORKER_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'none'";
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan vm resources</title><pre id="status">running</pre><script type="module" src="/vm/web/vm-resources-page.mjs"></script>';
const BUDGET_FILE = join(here, 'vm-resources-budgets-v2.json');
const CLK_TCK = Number(spawnSync('getconf', ['CLK_TCK'], { encoding: 'utf8' }).stdout) || 100;
export const UNMEASURED_GATES = [
  { id: 'per-worker-process-attribution', reason: 'Chromium and Firefox do not pin a module Worker to its own process, so no per-Worker figure exists. v2 attributes memory per process and names the content process that hosted the Workers (the busiest content process), which is the process, not the Worker, and an inference from CPU time.' },
  { id: 'cpu-of-exited-processes', reason: 'CPU time is read from processes alive at each marker; CPU consumed by a process that exited between markers is not counted (the process count at each marker is recorded).' },
  { id: 'webkit-engines', reason: 'No process-group sampling was wired for WebKitGTK launches here.' },
  { id: 'devices-and-os', reason: 'One Linux x86_64 host that other agents use concurrently; no mobile device, other OS or throttled CPU.' },
];

function sample(pgid) {
  const readFile = path => readFileSync(path, 'utf8');
  const pss = processGroupPss(pgid, { readFile, listDir: path => readdirSync(path), detail: true });
  const cpuByPid = new Map();
  let ticks = 0;
  for (const entry of readdirSync('/proc')) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      const text = readFile(`/proc/${entry}/stat`);
      const stat = parseProcStat(text);
      if (!stat || stat.pgrp !== pgid || ['Xvfb', 'xvfb-run', 'xauth', 'Xorg'].includes(stat.comm)) continue;
      const fields = text.slice(text.lastIndexOf(')') + 2).split(' ');
      const processTicks = Number(fields[11]) + Number(fields[12]);
      ticks += processTicks; cpuByPid.set(stat.pid, Math.round(processTicks * 1000 / CLK_TCK));
    } catch { /* process gone */ }
  }
  // by_pid rows carry the CPU time read in the same pass; a process that vanished between the two reads has none and keeps cpu_ms null.
  return { ...pss, by_pid: pss.by_pid.map(row => ({ ...row, cpu_ms: cpuByPid.get(row.pid) ?? null })), cpu_ms: Math.round(ticks * 1000 / CLK_TCK), cpu_processes: cpuByPid.size };
}

function plan() {
  const manifest = JSON.parse(readFileSync(join(vmRoot, 'target/common32-wasm-v1.json'), 'utf8'));
  const artifact = readFileSync(join(vmRoot, manifest.artifact));
  if (sha256(artifact) !== manifest.module_sha256) throw new Error('manifest pin disagrees with the artifact bytes');
  const budgets = JSON.parse(readFileSync(BUDGET_FILE, 'utf8'));
  if (budgets.kind !== 'khan-vm-resource-budgets' || !Array.isArray(budgets.budgets) || new Set(budgets.budgets.map(b => b.id)).size !== budgets.budgets.length) throw new Error('budgets file is not a khan-vm-resource-budgets v1 document');
  return { manifest, artifactPath: `/vm/${manifest.artifact}`, budgets, budgetsSha256: sha256(readFileSync(BUDGET_FILE)), corpusSha256: sha256(readFileSync(join(vmRoot, 'target/wasm-corpus.json'))),
    harness: Object.fromEntries(['vm-resources-run.mjs', 'vm-resources-page.mjs', 'vm-resources-attribution.mjs', 'loader.mjs', 'worker-host.mjs', 'worker.mjs', 'contract.mjs'].map(f => [`khan/vm/web/${f}`, sha256(readFileSync(join(here, f)))])) };
}

async function serve(p, onStage) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const server = http.createServer((request, response) => {
    const base = { 'cache-control': 'no-store' };
    const url = request.url.split('?')[0];
    if (request.method === 'POST' && url === '/report') { const chunks = []; request.on('data', c => chunks.push(c)); request.on('end', () => { response.writeHead(204, base); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); }); return; }
    if (url === '/') { response.writeHead(200, { ...base, 'content-type': 'text/html', 'content-security-policy': PAGE_CSP }); response.end(PAGE); return; }
    const stage = /^\/__stage\/([a-z-]+)$/.exec(url);
    if (stage) { onStage(stage[1]); response.writeHead(204, base); response.end(); return; }
    let file;
    const web = /^\/vm\/web\/([A-Za-z0-9_.-]+\.mjs)$/.exec(url);
    if (web) file = join(here, web[1]);
    else if (url === '/vm/target/common32-wasm-v1.json' || url === '/vm/target/wasm-corpus.json' || url === p.artifactPath) file = join(vmRoot, url.slice('/vm/'.length));
    if (!file || !existsSync(file)) { response.writeHead(404, base); response.end(); return; }
    response.writeHead(200, { ...base, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream', ...(web ? { 'content-security-policy': WORKER_CSP } : {}) });
    response.end(readFileSync(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return { server, report, port: server.address().port };
}

function verdicts(p, stages, page, attribution) {
  const row = (id, observed, note) => {
    const budget = p.budgets.budgets.find(b => b.id === id);
    const finite = Number.isFinite(observed);
    const verdict = !finite ? 'unmeasured' : (budget.direction === 'max' ? observed <= budget.threshold : observed >= budget.threshold) ? 'within-budget' : 'over-budget';
    return { id, metric: budget.metric, unit: budget.unit, direction: budget.direction, threshold: budget.threshold, observed: finite ? observed : null, verdict, ...(note ? { note } : {}), ...(finite ? {} : { reason: 'the stage samples needed for this figure were not taken' }) };
  };
  const warm = stages['warm-done'], end = stages['idle-end'], begin = stages['cycles-begin'], cyclesEnd = stages['cycles-end'];
  const sampled = warm && end && warm.processes > 0 && end.processes > 0;
  const growth = sampled ? end.pss_kb - warm.pss_kb : NaN;
  const cpu = begin && cyclesEnd ? (cyclesEnd.cpu_ms - begin.cpu_ms) / Math.max(1, page.sessions) : NaN;
  return [
    row('vm.pss_growth_after_cycles_kb', growth, sampled && growth < 0 ? 'summed PSS fell (processes are created and reaped between samples); a negative growth is within the maximum by construction' : undefined),
    row('vm.cpu_ms_per_session', cpu, begin && cyclesEnd && cyclesEnd.cpu_ms < begin.cpu_ms ? 'summed CPU fell: a counted process exited between markers' : undefined),
    row('vm.workers_alive_after_cycles', page.workers_alive_after_cycles), row('vm.sessions_matching_native', page.matching_native),
    { ...row('vm.host_process_pss_growth_kb', attribution.host.growth_kb), ...(attribution.host.unmeasured ? { reason: attribution.host.unmeasured } : { note: `host process ${attribution.host.pid} (${attribution.host.role})` }) },
  ];
}

async function runEngine(engine, p, deadlineMs, mode, sessions, idleMs) {
  const sized = mode === 'scaling' || mode === 'null-worker';
  const receipt = { schema_version: 1, kind: 'khan-vm-resources-receipt', mode, ...(sized ? { sessions_requested: sessions, idle_ms: idleMs } : {}), profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
    scope: 'CPU VM (common32-wasm-v1) in module Workers: process-group PSS and CPU time at stage markers around sixty create/run/dispose sessions, one real engine, loopback http, shared noisy host',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    inputs: { module_sha256: p.manifest.module_sha256, corpus_sha256: p.corpusSha256, budgets_sha256: p.budgetsSha256, harness_file_sha256: p.harness, clk_tck: CLK_TCK } };
  if (!existsSync(engine.path)) return { ...receipt, status: 'unmeasured', reason: 'executable not present on this host' };
  if (engine.family === 'webkit') return { ...receipt, status: 'unmeasured', reason: 'no process-group sampling is wired for WebKitGTK launches' };
  const stages = {}; let pgid;
  const { server, report, port } = await serve(p, name => { if (pgid) stages[name] = sample(pgid); });
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/?mode=${mode}${sized ? `&sessions=${sessions}&idle=${idleMs}` : ''}`);
  pgid = launched.child.pid;
  const outcome = await Promise.race([report.then(body => ({ body })), launched.exited.then(info => ({ launchFailure: info })), new Promise(resolve => setTimeout(() => resolve({ timeout: true }), deadlineMs))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag);
  if (!outcome.body?.ok) return { ...receipt, status: 'unmeasured', reason: outcome.body ? `page error: ${outcome.body.error}` : unmeasuredReason(outcome), stages, stderr_tail: stderr };
  receipt.engine.user_agent = outcome.body.page.userAgent;
  receipt.page = { sessions: outcome.body.sessions, matching_native: outcome.body.matching_native, warm_matches_native: outcome.body.warm_matches_native, cycles_wall_ms: outcome.body.cycles_wall_ms, workers_alive_after_cycles: outcome.body.workers_alive_after_cycles, workers_alive_after_idle: outcome.body.workers_alive_after_idle };
  receipt.stages = stages;
  receipt.attribution = stages['warm-done'] && stages['idle-end'] && stages['cycles-begin'] && stages['cycles-end'] ? attribute(stages) : null;
  if (mode !== 'sessions' && mode !== 'leak-positive') return { ...receipt, status: `${mode === 'scaling' || mode === 'null-worker' ? mode : 'control'}-observed`, reason: 'control or scaling page: stage samples only, no budget verdict' };
  if (!receipt.attribution) return { ...receipt, status: 'unmeasured', reason: 'a stage sample is missing, so no per-process attribution exists' };
  receipt.rows = verdicts(p, stages, outcome.body, receipt.attribution);
  const over = receipt.rows.filter(r => r.verdict === 'over-budget').length, unmeasured = receipt.rows.filter(r => r.verdict === 'unmeasured').length;
  receipt.counts = { budgets: receipt.rows.length, within: receipt.rows.filter(r => r.verdict === 'within-budget').length, over, unmeasured };
  receipt.status = over ? 'observed-with-over-budget' : unmeasured ? 'observed-some-unmeasured' : 'observed-all-within-budget';
  return receipt;
}

async function main() {
  const out = resolve(argument('--out', join(khanRoot, 'evidence/web/vm-resources')));
  const only = argument('--only', null)?.split(',');
  const deadlineMs = Number(argument('--deadline-ms', '240000'));
  const MODES = ['sessions', 'leak-positive', 'scaling', 'null-worker', 'warm-only', 'none'];
  const mode = argument('--mode', 'sessions');
  if (!MODES.includes(mode)) throw new Error(`unknown --mode ${mode}`);
  const repeats = Number(argument('--repeat', '1'));
  const sessions = Number(argument('--sessions', '60'));
  const sized = mode === 'scaling' || mode === 'null-worker', idleMs = Number(argument('--idle-ms', '3000'));
  if (sized && !(Number.isInteger(sessions) && sessions > 0)) throw new Error(`--mode ${mode} needs --sessions N`);
  mkdirSync(out, { recursive: true });
  const p = plan();
  for (const engine of engines().filter(candidate => !only || only.includes(candidate.id))) {
    for (let repeat = 1; repeat <= (mode === 'sessions' ? 1 : repeats); repeat += 1) {
      const receipt = await runEngine(engine, p, deadlineMs, mode, sessions, idleMs);
      const name = mode === 'sessions' ? engine.id : `${engine.id}.${mode}${mode === 'scaling' || mode === 'null-worker' ? `-${sessions}` : ''}.r${repeat}`;
      writeFileSync(join(out, `${name}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      console.log(name, receipt.status, receipt.counts ? JSON.stringify(receipt.counts) : receipt.reason);
    }
  }
  if (mode !== 'sessions') return;   // control and scaling receipts are stand-alone; only the budgeted run has an index
  const receipts = readdirSync(out).filter(f => f.endsWith('.json') && f !== 'index.json').sort().map(f => JSON.parse(readFileSync(join(out, f), 'utf8')));
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({ schema_version: 1, kind: 'khan-vm-resources-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of CPU VM Worker memory and CPU on one shared Linux host. Budgets v2 (vm-resources-budgets-v2.json) extend the v1 budgets declared before the first recorded run with a per-process row; the v1 receipts and the system Firefox 160 miss are retained under v1-2026-11-14/. Misses are retained.',
    budgets_sha256: p.budgetsSha256, budgets: p.budgets.budgets.map(b => ({ id: b.id, threshold: b.threshold, direction: b.direction })),
    receipts: receipts.map(r => ({ file: `${r.profile_id}.json`, profile_id: r.profile_id, status: r.status, counts: r.counts ?? null, ...(r.reason ? { reason: r.reason } : {}) })), unmeasured_gates: UNMEASURED_GATES }, null, 1)}\n`);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) { await main(); process.exit(0); }
