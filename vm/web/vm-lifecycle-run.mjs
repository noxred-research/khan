#!/usr/bin/env node
// CPU VM authority / fuel / resume lifecycle matrix runner (P012-T02). For every locally installed engine it serves the shipped
// loader, Worker, pinned Wasm artifact and the native-CPU corpus from a loopback origin (page CSP: no network beyond the origin;
// Worker scripts: no connect-src, no eval), lets a real page drive vm-lifecycle-scenarios.mjs through direct sessions and real
// module Workers, and records the page's rows, the origin's request log (including an empty window while the VM executes) and a
// probe Worker that shows whether the engine enforces the Worker CSP. Engines that cannot run are recorded unmeasured with the
// observed reason; a hang keeps the rows posted so far. Nothing here qualifies an engine.
// Usage: vm-lifecycle-run.mjs [--out <receipt dir>] [--only <engine-id>] [--deadline-ms N] [--list]
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { extname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { engineInfo, engines, hostInfo, launchEngine, unmeasuredReason } from '../../web/qualification/engines.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..');
const vmRoot = resolve(here, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const TYPES = { '.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wasm': 'application/wasm' };
const PAGE_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; worker-src 'self'";
const WORKER_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'none'";
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan vm lifecycle</title><pre id="status">running</pre><script type="module" src="/vm/web/vm-lifecycle-page.mjs"></script>';
const HARNESS = ['vm-lifecycle-run.mjs', 'vm-lifecycle-page.mjs', 'vm-lifecycle-scenarios.mjs', 'vm-lifecycle-probe-worker.mjs', 'loader.mjs', 'worker-host.mjs', 'worker.mjs', 'contract.mjs'];

function plan() {
  const manifestPath = join(vmRoot, 'target/common32-wasm-v1.json');
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const artifact = readFileSync(join(vmRoot, manifest.artifact));
  if (sha256(artifact) !== manifest.module_sha256) throw new Error('manifest pin disagrees with the artifact bytes');
  const corpus = readFileSync(join(vmRoot, 'target/wasm-corpus.json'));
  return {
    manifest, artifactPath: `/vm/${manifest.artifact}`, corpusSha256: sha256(corpus), corpusCases: JSON.parse(corpus).cases.length,
    harness: Object.fromEntries(HARNESS.map(f => [`khan/vm/web/${f}`, sha256(readFileSync(join(here, f)))])),
  };
}

async function serve(p) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
  let progress = null;
  const server = http.createServer((request, response) => {
    const base = { 'cache-control': 'no-store' };
    const url = request.url.split('?')[0];
    requests.push({ n: requests.length, method: request.method, url, fetchDest: request.headers['sec-fetch-dest'] ?? null });
    const body = handler => { const chunks = []; request.on('data', c => chunks.push(c)); request.on('end', () => { response.writeHead(204, base); response.end(); handler(JSON.parse(Buffer.concat(chunks))); }); };
    if (request.method === 'POST' && url === '/report') return body(resolveReport);
    if (request.method === 'POST' && url === '/progress') return body(rows => { progress = rows; });
    if (url === '/') { response.writeHead(200, { ...base, 'content-type': 'text/html', 'content-security-policy': PAGE_CSP }); response.end(PAGE); return; }
    if (url.startsWith('/__phase/')) { response.writeHead(204, base); response.end(); return; }
    if (url === '/__probe/net') { response.writeHead(200, { ...base, 'content-type': 'text/plain' }); response.end('reached'); return; }
    let file;
    const web = /^\/vm\/web\/([A-Za-z0-9_.-]+\.mjs)$/.exec(url);
    if (web) file = join(here, web[1]);
    else if (url === '/vm/target/common32-wasm-v1.json' || url === '/vm/target/wasm-corpus.json' || url === p.artifactPath) file = join(vmRoot, url.slice('/vm/'.length));
    if (!file || !existsSync(file)) { response.writeHead(404, base); response.end(); return; }
    // The Worker CSP rides on every module script: only a Worker's own script response decides its policy.
    response.writeHead(200, { ...base, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream', ...(web ? { 'content-security-policy': WORKER_CSP } : {}) });
    response.end(readFileSync(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return { server, report, requests, progress: () => progress, port: server.address().port };
}

const EXPECTED = /^(GET|POST) (\/|\/vm\/web\/[A-Za-z0-9_.-]+\.mjs|\/vm\/target\/[A-Za-z0-9_./-]+|\/__phase\/[a-z-]+|\/progress|\/report|\/favicon\.ico)$/;

async function runEngine(engine, p, deadlineMs) {
  const receipt = {
    schema_version: 1, kind: 'khan-vm-cpu-lifecycle-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
    scope: 'CPU VM (common32-wasm-v1) authority, fuel and resume lifecycle in a real engine: direct sessions and real module Workers against the pinned artifact; every observation compared with the native CPU session; page CSP without network beyond the loopback origin and Worker CSP without connect-src/eval.',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    inputs: { module_sha256: p.manifest.module_sha256, module_bytes: p.manifest.module_bytes, corpus_sha256: p.corpusSha256, corpus_cases: p.corpusCases, page_csp: PAGE_CSP, worker_csp: WORKER_CSP, harness_file_sha256: p.harness },
  };
  if (!existsSync(engine.path)) return { ...receipt, status: 'unmeasured', reason: 'executable not present on this host' };
  const { server, report, requests, progress, port } = await serve(p);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`);
  const outcome = await Promise.race([report.then(body => ({ body })), launched.exited.then(info => ({ launchFailure: info })), new Promise(resolve => setTimeout(() => resolve({ timeout: true }), deadlineMs))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag);
  const marks = name => requests.findIndex(r => r.url === `/__phase/${name}`);
  const [begin, end] = [marks('exec-begin'), marks('exec-end')];
  const windowRequests = begin >= 0 && end > begin ? requests.slice(begin + 1, end) : null;
  receipt.network_witness = {
    total_requests: requests.length,
    window_opened: begin >= 0, window_closed: end > begin,
    requests_inside_exec_window: windowRequests === null ? null : windowRequests.map(r => `${r.method} ${r.url}`),
    probe_fetch_reached_origin: requests.some(r => r.url === '/__probe/net'),
    unexpected_requests: requests.filter(r => !EXPECTED.test(`${r.method} ${r.url}`)).map(r => `${r.method} ${r.url}`),
    worker_script_requests: requests.filter(r => r.fetchDest === 'worker' || r.fetchDest === 'sharedworker').map(r => r.url),
  };
  if (!outcome.body) {
    const partial = progress();
    receipt.partial_rows = partial;
    receipt.rows_completed_before_stop = partial?.length ?? 0;
    return { ...receipt, status: outcome.timeout && partial ? 'incomplete' : 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr };
  }
  if (!outcome.body.ok) return { ...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), partial_rows: progress(), stderr_tail: stderr };
  const { report: page, page: pageInfo } = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent;
  receipt.page = pageInfo;
  receipt.counts = page.counts;
  receipt.rows = page.rows;
  receipt.failures = page.rows.filter(row => row.status !== 'passed');
  const w = receipt.network_witness;
  receipt.status = receipt.failures.length === 0 && w.window_closed && w.requests_inside_exec_window.length === 0 && w.unexpected_requests.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  receipt.csp_probe = page.rows.find(row => row.id.startsWith('vm-worker-under-restrictive-csp'))?.detail?.probe ?? null;
  return receipt;
}

export const UNMEASURED_GATES = [
  { id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK builds are not Safari' },
  { id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator; every iOS browser uses WebKit and was not run' },
  { id: 'chrome-android', reason: 'no Android device or emulator was driven' },
  { id: 'production-headers-and-deployed-origin', reason: 'a loopback origin with a fixed CSP served the page; no deployed origin, CDN or production header set was exercised' },
  { id: 'worker-process-memory-and-cpu-time', reason: 'only observable behaviour is recorded; Worker process memory and CPU time were not measured here' },
];

async function main() {
  const out = resolve(argument('--out', join(khanRoot, 'evidence/web/vm-lifecycle')));
  const only = argument('--only', null)?.split(',');
  const deadlineMs = Number(argument('--deadline-ms', '240000'));
  const all = engines();
  if (process.argv.includes('--list')) { for (const e of all) console.log(e.id, e.family, existsSync(e.path) ? 'present' : 'absent'); return; }
  mkdirSync(out, { recursive: true });
  const p = plan();
  for (const engine of all.filter(candidate => !only || only.includes(candidate.id))) {
    const receipt = await runEngine(engine, p, deadlineMs);
    writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    console.log(engine.id, receipt.status, receipt.counts ? `${receipt.counts.passed} passed ${receipt.counts.failed} failed` : receipt.reason);
  }
  const receipts = readdirSync(out).filter(f => f.endsWith('.json') && f !== 'index.json').sort().map(f => JSON.parse(readFileSync(join(out, f), 'utf8')));
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({
    schema_version: 1, kind: 'khan-vm-cpu-lifecycle-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of the CPU VM lifecycle on one Linux host, headless/xvfb. No engine here is a support-ledger qualified state; the host runs other agents concurrently, so timings carry that load.',
    module_sha256: p.manifest.module_sha256, corpus_sha256: p.corpusSha256, harness_file_sha256: p.harness,
    receipts: receipts.map(r => ({ file: `${r.profile_id}.json`, profile_id: r.profile_id, status: r.status, engine: r.engine.version_output ?? r.engine.user_agent ?? r.engine.source, counts: r.counts ?? null, ...(r.reason ? { reason: r.reason } : {}) })),
    unmeasured_gates: [...receipts.filter(r => r.status === 'unmeasured').map(r => ({ id: r.profile_id, kind: 'installed-but-not-runnable', reason: r.reason, missing_shared_libraries: r.engine.missing_shared_libraries })), ...UNMEASURED_GATES],
  }, null, 1)}\n`);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
