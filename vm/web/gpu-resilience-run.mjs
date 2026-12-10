#!/usr/bin/env node
// P012-T04 runner: GPU VM device loss and memory pressure through the production GPU VM host (createGpuVmSession on a GpuRuntime) and the
// P010 runtime recovery (GpuRuntime.recover), in every locally installed engine that exposes WebGPU. The page runs both dispatch forms; this
// process serves it, samples the browser's whole process group (summed PSS, GPU process included) around the loss/recovery cycle loop and
// writes one receipt per engine. Nothing here qualifies an engine.
// Usage: gpu-resilience-run.mjs [--out <receipt dir>] [--corpus-qual <dir>] [--only <profile-id>]
// Without --corpus-qual the corpus is generated with `cargo run --example gpu_qualification_corpus` (needs cargo).
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from '../../web/qualification/engines.mjs';
import {processGroupPss} from '../../web/qualification/measure-lib.mjs';
import {WEBGPU_FLAGS} from '../../web/qualification/run-webgpu.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..'), vmRoot = resolve(here, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/plain', '.wasm': 'application/wasm'};
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan gpu vm resilience</title><pre id="status">running</pre><script type="module" src="/vm/web/gpu-resilience-page.mjs"></script>';
/**
 * Declared in this file before the first recorded run. Summed PSS of the whole browser process group (GPU process included) may grow by at most
 * 256 MiB between the start and the end of the 25-cycle device loss and recovery loop (25 devices, each created, used, destroyed and recovered).
 * A round number, not derived from a measurement; a miss is retained and the number is not changed after a run.
 */
export const LOSS_CYCLES_PSS_BUDGET_KB = 262144;
export const HARNESS_FILES = ['vm/web/gpu-resilience-run.mjs', 'vm/web/gpu-resilience-page.mjs', 'vm/web/gpu-resilience-lib.mjs', 'vm/web/gpu-qualification-lib.mjs', 'vm/web/gpu-host.mjs', 'vm/web/gpu-package.mjs', 'vm/web/contract.mjs',
  'vm/examples/gpu_qualification_corpus.rs', 'vm/src/wgsl.rs', 'vm/generated/vm-switch.wgsl', 'vm/generated/vm-select.wgsl', 'vm/generated/gpu-contract.mjs', 'web/runtime.mjs', 'web/qualification/engines.mjs', 'web/qualification/measure-lib.mjs', 'web/qualification/run-webgpu.mjs'];
const hashFiles = () => Object.fromEntries(HARNESS_FILES.map(file => [`khan/${file}`, sha256(readFileSync(join(khanRoot, file)))]));
export const UNMEASURED_GATES = [
  {id: 'real-device-out-of-memory', reason: 'No real GPU or system allocation failure was provoked: the local RTX 5090 and the host memory are shared with other running jobs, and driving them to exhaustion could terminate those jobs. Allocation pressure is observed through the runtime budget, the resource-handle bound, the pending-allocation bound and an out-of-memory report injected at the WebGPU error scope (labelled as injected in every row).'},
  {id: 'tab-or-os-memory-pressure-signals', reason: 'Browser memory-pressure notifications and tab discard are covered by the separate P011-T06/P013-T05 discard runs for the Worker scheduler, not for GPU VM sessions.'},
  {id: 'device-loss-by-driver-reset', reason: 'Loss is induced with GPUDevice.destroy() (reason `destroyed`); a driver reset, GPU process crash or adapter removal was not induced and may report a different loss reason or timing.'},
  {id: 'non-nvidia-adapters-and-other-os', reason: 'Only the adapters of this one Linux host were run (the NVIDIA/Blackwell adapter reported by Chromium-family engines and a SwiftShader software adapter); no AMD, Intel, Apple or mobile adapter.'},
  {id: 'firefox-and-webkit-gpu', reason: 'Firefox 160/159 and GNOME Web expose no navigator.gpu here and Playwright WebKit cannot launch; no GPU VM session exists to lose.'},
];

/** Whole-run bound per engine. SwiftShader compiles one select-chain pipeline in 15 to 30 s and the scenarios create about 70 devices, so its run needs far longer than a hardware one (seconds). */
const RUN_DEADLINE_MS = 15 * 60 * 1000, SOFTWARE_RUN_DEADLINE_MS = 60 * 60 * 1000;
function buildCorpus(work) {
  const out = join(work, 'qual');
  const result = spawnSync('cargo', ['run', '-q', '--manifest-path', join(vmRoot, 'Cargo.toml'), '--example', 'gpu_qualification_corpus', '--', out], {encoding: 'utf8', timeout: 1_800_000});
  if (result.status !== 0) throw new Error(`cargo gpu_qualification_corpus: ${result.stderr.slice(-600)}`);
  return out;
}
async function serve(qualDir, onStage) {
  let resolveReport;
  const report = new Promise(resolvePromise => { resolveReport = resolvePromise; }), requests = [];
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    requests.push(`${request.method} ${request.url}`);
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = []; request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); }); return;
    }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': 'text/html'}); response.end(PAGE); return; }
    const stage = /^\/__stage\/([a-z-]+)$/.exec(request.url);
    if (stage) { onStage(stage[1]); response.writeHead(204, headers); response.end(); return; }
    const hit = /^\/(web|vm|corpus-qual)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'corpus-qual' ? qualDir : join(khanRoot, hit[1]));
    const file = hit && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file) || !TYPES[extname(file)]) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)]}); response.end(readFileSync(file));
  });
  await new Promise(resolvePromise => server.listen(0, '127.0.0.1', resolvePromise));
  return {server, report, requests, port: server.address().port};
}
const samplePss = pgid => processGroupPss(pgid, {readFile: path => readFileSync(path, 'utf8'), listDir: path => readdirSync(path), detail: true});
const SCOPE = 'Device loss (GPUDevice.destroy at creation, between quanta, mid-dispatch and during creation, then GpuRuntime.recover and a from-scratch rerun compared with the native CPU oracle, 25 loss/recovery cycles) and memory pressure (runtime budget, resource-handle bound, pending-allocation bound, an injected out-of-memory scope report) for both common32 GPU VM dispatch forms through the production host in one real engine on one shared host; every GPUBuffer the runtime creates is recorded and must be destroyed.';

export function summarise(rows) {
  const table = {};
  for (const row of rows) { const key = `${row.family}/${row.id}/${row.form}`; table[key] ??= {passed: 0, failed: 0}; table[key][row.status === 'passed' ? 'passed' : 'failed'] += 1; }
  return table;
}
/**
 * Chromium logs a GPU process crash as `GPU process exited unexpectedly: exit_code=N` (ERROR) and `The GPU process has crashed N time(s)`
 * (WARNING) in its own log. `--enable-logging --log-file` makes it write them to a file; this reads the events back with the instant they were logged.
 */
export function gpuProcessCrashes(logText, year) {
  const events = [];
  for (const line of logText.split('\n')) {
    const hit = /^\[\d+:\d+:(\d{2})(\d{2})\/(\d{2})(\d{2})(\d{2})\.(\d{6}):(?:ERROR|WARNING):[^\]]*\] (GPU process exited unexpectedly: exit_code=(-?\d+)|The GPU process has crashed \d+ time\(s\)|Reinitialized the GPU process after a crash\..*)$/.exec(line);
    if (!hit) continue;
    const at = new Date(year, Number(hit[1]) - 1, Number(hit[2]), Number(hit[3]), Number(hit[4]), Number(hit[5]), Number(hit[6]) / 1000);
    events.push({at: at.toISOString(), message: hit[7], line: line.trim(), exit_code: hit[8] === undefined ? null : Number(hit[8])});
  }
  return events;
}
/** Verdict of the declared PSS budget over the loss-cycle loop; unmeasured without both samples. */
export function pssRow(stages) {
  const begin = stages['loops-begin'], end = stages['loops-end'];
  const observed = begin && end && begin.processes > 0 && end.processes > 0 ? end.pss_kb - begin.pss_kb : NaN;
  const finite = Number.isFinite(observed);
  return {id: 'gpu-vm.loss_cycles_pss_growth_kb', metric: 'Summed process-group PSS (kB) at the end of the 25-cycle loss/recovery loop minus at its start', unit: 'kB', direction: 'max', threshold: LOSS_CYCLES_PSS_BUDGET_KB, observed: finite ? observed : null,
    verdict: !finite ? 'unmeasured' : observed <= LOSS_CYCLES_PSS_BUDGET_KB ? 'within-budget' : 'over-budget', ...(finite ? {} : {reason: 'the loop markers were not sampled'}), processes_begin: begin?.processes ?? null, processes_end: end?.processes ?? null};
}

async function runEngine(engine, base) {
  const receipt = {schema_version: 1, kind: 'khan-gpu-vm-resilience-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false, scope: SCOPE, measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine), inputs: base.inputs};
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium', flags = engine.webgpuFlags ?? WEBGPU_FLAGS;
  const attempts = [];
  let server, requests, launched, stderr, outcome, stages, progress, logFile;
  // An engine killed by an outside signal (shared host: other jobs reap browsers) is relaunched; every attempt stays in the receipt.
  for (let attempt = 1; attempt <= 3; attempt++) {
    let report, port, pgid;
    stages = {};
    progress = [];
    logFile = join(base.logDir, `${engine.id}-${attempt}.log`);
    ({server, report, requests, port} = await serve(base.qualDir, name => { if (name.startsWith('p-')) progress = [...progress, name].slice(-4); else if (pgid) stages[name] = samplePss(pgid); }));
    launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? [...flags, '--enable-logging', `--log-file=${logFile}`] : []});
    pgid = launched.child.pid;
    const started = Date.now();
    outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolvePromise => setTimeout(() => resolvePromise({timeout: true}), engine.deadlineMs ?? RUN_DEADLINE_MS))]);
    stderr = launched.stderr(); launched.stop(); server.closeAllConnections(); server.close();
    attempts.push({attempt, outcome: outcome.body ? (outcome.body.ok ? 'report' : 'page-error') : outcome.timeout ? 'timeout' : 'launch-failure', launch_failure: outcome.launchFailure ?? null, seconds: Math.round((Date.now() - started) / 1000)});
    if (!outcome.launchFailure?.signal) break;
  }
  receipt.launch_attempts = attempts;
  receipt.flags = launched.flags.map(flag => flag.startsWith('--log-file=') ? '--log-file=<private log file>' : flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag.startsWith('/tmp/khan-qual-') ? '<fresh private profile>' : flag);
  receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, last_progress_markers: progress};
  const page = outcome.body;
  receipt.engine.user_agent = page.page.userAgent; receipt.adapter = page.adapter;
  receipt.adapter_kind = !page.adapter.available ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
  if (!page.ran) return {...receipt, status: 'adapter-unavailable', reason: page.adapter.reason, rows: [], counts: {}};
  receipt.cases = page.cases; receipt.rows = page.rows; receipt.counts = summarise(page.rows);
  receipt.stages = stages; receipt.pss_row = pssRow(stages);
  receipt.failures = page.rows.filter(row => row.status === 'failed');
  receipt.totals = {rows: page.rows.length, passed: page.rows.length - receipt.failures.length, failed: receipt.failures.length};
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|corpus-qual\/|__stage\/[a-z-]+$|report$|favicon\.ico$)/.test(entry));
  receipt.gpu_process_crashes = gpuProcessCrashes(gpuFlags && existsSync(logFile) ? readFileSync(logFile, 'utf8') : '', new Date().getFullYear());
  receipt.status = receipt.failures.length === 0 ? (receipt.pss_row.verdict === 'over-budget' ? 'observed-with-over-budget' : 'observed-all-passed') : 'observed-with-failures';
  return receipt;
}

async function main() {
  const out = resolve(argument('--out') ?? 'khan/evidence/web/vm-gpu-resilience'), only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-gpu-vm-resilience-'));
  try {
    const qualDir = argument('--corpus-qual') ? resolve(argument('--corpus-qual')) : buildCorpus(work);
    const manifestBytes = readFileSync(join(qualDir, 'gpu-qualification-corpus.json')), manifest = JSON.parse(manifestBytes);
    const base = {qualDir, logDir: work, inputs: {harness_sha256: hashFiles(), qualification_corpus: {manifest_sha256: sha256(manifestBytes), cases: manifest.cases.length, claim_class: manifest.claimClass}, pss_budget_kb: LOSS_CYCLES_PSS_BUDGET_KB}};
    const chrome = engines().find(candidate => candidate.id === 'system-chrome');
    // --disable-gpu-watchdog: SwiftShader compiles a select-chain pipeline in 15 to 30 s on the GPU process main thread, and Chromium's GPU watchdog kills a
    // process whose main thread is that unresponsive (`GPU process exited unexpectedly: exit_code=512`, after which requestAdapter returns null). Without the flag
    // 4 runs on Chrome 158 crashed and failed 8 of 24 rows; with it none crashed. The flag is recorded in the receipt's flags.
    const software = {...chrome, softwareRequested: true, deadlineMs: SOFTWARE_RUN_DEADLINE_MS, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
      webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--disable-gpu-watchdog', '--no-sandbox']};
    for (const engine of [...engines(), software].filter(candidate => !only || candidate.id === only)) {
      const receipt = await runEngine(engine, base);
      writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      console.log(engine.id, receipt.status, receipt.adapter?.available ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} fallback=${receipt.adapter.isFallbackAdapter}` : receipt.reason ?? '', receipt.totals ? JSON.stringify(receipt.totals) : '', receipt.pss_row ? `${receipt.pss_row.observed} kB ${receipt.pss_row.verdict}` : '');
    }
    const receipts = readdirSync(out).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-gpu-vm-resilience-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations of GPU VM device loss and memory pressure. Chromium-family runs use command-line WebGPU flags and are experimental; software-adapter results are labelled and are not hardware evidence; no environment here is a support-ledger qualification.',
      inputs: base.inputs, pss_budget: {id: 'gpu-vm.loss_cycles_pss_growth_kb', threshold: LOSS_CYCLES_PSS_BUDGET_KB, direction: 'max'},
      receipts: receipts.map(receipt => ({file: `${receipt.profile_id}.json`, profile_id: receipt.profile_id, status: receipt.status, adapter_kind: receipt.adapter_kind ?? null,
        adapter: receipt.adapter?.available ? {vendor: receipt.adapter.vendor, architecture: receipt.adapter.architecture, isFallbackAdapter: receipt.adapter.isFallbackAdapter} : null, totals: receipt.totals ?? null, pss_row: receipt.pss_row ? {observed: receipt.pss_row.observed, verdict: receipt.pss_row.verdict} : null, reason: receipt.reason ?? null})),
      unmeasured_gates: UNMEASURED_GATES}, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
