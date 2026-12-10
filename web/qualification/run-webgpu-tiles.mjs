#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';
import {scenarioList} from './webgpu-tiles-scenarios.mjs';

/**
 * Real-browser WebGPU execution of the WGSL tile matmul (+ReLU) and row softmax packages (P010-T05): every result is compared
 * bit for bit with the JavaScript CPU definition (pinned to the Rust definitions by web/test/fixtures/tile-golden.json) over
 * ragged, zero, K=0, multi-dispatch and fault cases, with compiler-uniformity and guard controls. Chromium-family engines run
 * headed under xvfb with command-line WebGPU flags (an `experimental` run), including an explicitly requested SwiftShader
 * software adapter. Usage: run-webgpu-tiles.mjs --packages <gpu_web_packages example binary> --out <receipt directory> [--only <profile-id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
export const WEBGPU_FLAGS = ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--enable-features=Vulkan', '--use-angle=vulkan', '--disable-vulkan-surface', '--no-sandbox'];
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/wgsl'};

function build(binary, work) {
  const scenarios = scenarioList();
  writeFileSync(join(work, 'scenarios.json'), JSON.stringify(scenarios));
  const result = spawnSync(binary, [join(work, 'scenarios.json'), join(work, 'pkg')], {encoding: 'utf8', timeout: 300000, maxBuffer: 1 << 26});
  if (result.status !== 0) throw new Error(`package emitter failed: ${result.stderr}`);
  const packages = JSON.parse(result.stdout);
  const manifest = {packages};
  writeFileSync(join(work, 'manifest.json'), JSON.stringify(manifest));
  return {manifest, scenariosSha256: sha256(readFileSync(join(work, 'scenarios.json'))), packageDigests: packages.map(({id, sha256: digest, refused}) => ({id, sha256: digest ?? null, refused: refused ?? null}))};
}
async function serve(work) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
  const PAGE = '<!doctype html><meta charset="utf-8"><title>khan webgpu tiles</title><pre id="status">running</pre><script type="module" src="/web/qualification/webgpu-tiles-page.mjs"></script>';
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    requests.push(`${request.method} ${request.url}`);
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': 'text/html'}); response.end(PAGE); return; }
    if (request.url === '/manifest.json') { response.writeHead(200, {...headers, 'content-type': 'application/json'}); response.end(readFileSync(join(work, 'manifest.json'))); return; }
    const hit = /^\/(pkg|web|vm)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'pkg' ? join(work, 'pkg') : join(khanRoot, hit[1]));
    const file = hit && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {server, report, requests, port: server.address().port};
}

async function runEngine(engine, work, built) {
  const receipt = {
    schema_version: 1, kind: 'khan-browser-webgpu-tiles-receipt', profile_id: engine.id, task: 'P010-T05',
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'WGSL tile matmul (+ReLU) and row softmax packages executed through GpuRuntime on the engine\'s WebGPU adapter and compared bit for bit with the JavaScript CPU definitions; ragged, zero, K=0, multi-dispatch and fault cases; a run that needs a command-line flag is experimental; bit-exactness is observed on this adapter only, no cross-adapter, performance or qualification claim',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    inputs: {scenarios_sha256: built.scenariosSha256, package_count: built.packageDigests.length, package_digests_sha256: sha256(JSON.stringify(built.packageDigests))},
  };
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium';
  const {server, report, requests, port} = await serve(work);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? engine.webgpuFlags ?? WEBGPU_FLAGS : []});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolve => setTimeout(() => resolve({timeout: true}), 25 * 60 * 1000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag); receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, partial: outcome.body?.partial};
  const {report: page, page: pageInfo} = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent;
  receipt.adapter = page.adapter;
  receipt.adapter_kind = !page.adapter.available ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
  if (engine.softwareRequested) receipt.adapter_label_note = `software adapter requested with --use-webgpu-adapter=swiftshader; the engine reported isFallbackAdapter=${page.adapter.isFallbackAdapter} and architecture ${JSON.stringify(page.adapter.architecture)}`;
  receipt.counts = page.counts;
  receipt.rows = page.rows;
  receipt.failures = page.rows.filter(row => row.status !== 'passed');
  receipt.subnormal_observations = {
    softmax_subnormal_expected: page.rows.filter(row => row.family === 'softmax').reduce((sum, row) => sum + (row.subnormalExpected ?? 0), 0),
    softmax_flushed_to_zero: page.rows.filter(row => row.family === 'softmax').reduce((sum, row) => sum + (row.flushedToZero ?? 0), 0),
  };
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|pkg\/|manifest\.json$|report$|favicon\.ico$)/.test(entry));
  receipt.status = !page.ran ? 'adapter-unavailable' : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
  {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed; AMD, Intel, Apple and mobile adapters were not run'},
  {id: 'webgpu-in-firefox-and-webkitgtk', reason: 'the installed Firefox and WebKitGTK builds expose no navigator.gpu here'},
  {id: 'bit-exactness-across-adapters', reason: 'WGSL permits fused, regrouped and flushed floating-point behaviour; the shaders defeat fusion with an integer guard and compute the quotient with integers, but bit-identity was observed only on the adapters listed in the receipts'},
  {id: 'subnormal-operands-in-matmul', reason: 'the contract excludes subnormal operands and products (a device may flush them); no matmul case with subnormal data was compared'},
  {id: 'performance-and-timing', reason: 'no GPU timing, throughput or speedup claim; ms fields are wall-clock of one submission on a shared host'},
  {id: 'device-loss-and-memory-pressure', reason: 'no device loss, out-of-memory or quota condition was induced on a real device'},
  {id: 'right-operand-transposed-layout', reason: 'the WGSL matmul covers the stored [K][N] right operand only; the transposed view exists in the NVPTX IR path alone'},
];

async function main() {
  const binary = resolve(argument('--packages'));
  const out = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-webgpu-tiles-'));
  try {
    const built = build(binary, work);
    const results = [];
    const chrome = engines().find(candidate => candidate.id === 'system-chrome');
    const software = {...chrome, softwareRequested: true, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
      webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox']};
    const chromiumFamily = engines().filter(candidate => candidate.family === 'chromium');
    for (const engine of [...chromiumFamily, software].filter(candidate => !only || candidate.id === only)) {
      const receipt = await runEngine(engine, work, built);
      writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      results.push(receipt);
      console.log(engine.id, receipt.status, receipt.adapter ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} fallback=${receipt.adapter.isFallbackAdapter}` : '', Object.entries(receipt.counts ?? {}).map(([family, count]) => `${family}:${count.passed}/${count.passed + count.failed}`).join(' '));
    }
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({
      schema_version: 1, kind: 'khan-browser-webgpu-tiles-index', task: 'P010-T05', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations. Chromium-family runs used command-line WebGPU flags and are experimental; no environment here is a qualified state.',
      scenarios_sha256: built.scenariosSha256,
      receipts: results.map(receipt => ({file: `${receipt.profile_id}.json`, profile_id: receipt.profile_id, status: receipt.status, adapter_kind: receipt.adapter_kind ?? null, experimental: receipt.experimental ?? false, counts: receipt.counts ?? null, reason: receipt.reason ?? null})),
      unmeasured_gates: UNMEASURED_GATES,
    }, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
