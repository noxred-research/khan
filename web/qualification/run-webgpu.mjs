#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, unmeasuredReason} from './engines.mjs';
import {launchEngine} from './engines.mjs';

/**
 * Real-browser WebGPU execution of the WGSL targets (P010, K008-AC01, K022): user-written `gpu.atomic.add` kernels loaded
 * through a web-dist `gpu` section, and the whole-tensor `tensor.histogram` package, each compared with an independent CPU
 * reference over collision distributions, extents and faults. Chromium-family engines run headed under xvfb with the
 * flags below (a run that needs a flag is `experimental`); engines without WebGPU record the typed refusal instead.
 * Usage: run-webgpu.mjs --khan <khan binary> --out <receipt directory> [--only <profile-id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
export const WEBGPU_FLAGS = ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--enable-features=Vulkan', '--use-angle=vulkan', '--disable-vulkan-surface', '--no-sandbox'];
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/wgsl', '.wasm': 'application/wasm'};
const DISTRIBUTIONS = ['all-on-one', 'two-hot', 'skewed', 'uniform', 'round-robin'];
const BINS = [1, 2, 7, 64, 251, 1024];
const LENGTHS = [0, 1, 63, 64, 65, 1000, 4099, 65537, 1000003];
const PRIME = 1048573;

/** The deterministic case lists; seeds are fixed so a rerun regenerates identical inputs. */
export function scenarioSpecs() {
  const grid = [];
  DISTRIBUTIONS.forEach((distribution, d) => BINS.forEach((bins, b) => grid.push({id: `${distribution}-b${bins}-n${LENGTHS[(d * BINS.length + b) % LENGTHS.length]}`, distribution, bins, length: LENGTHS[(d * BINS.length + b) % LENGTHS.length], seed: 1000 + d * 17 + b})));
  const primes = DISTRIBUTIONS.map((distribution, d) => ({id: `${distribution}-b7-n${PRIME}`, distribution, bins: 7, length: PRIME, seed: 5000 + d}));
  const atomicFaults = [
    {id: 'first-lane', length: 1000, bins: 64, plant: [[0, 64]], expectLane: 0, seed: 1},
    {id: 'last-lane-u32max', length: 1000, bins: 64, plant: [[999, 4294967295]], expectLane: 999, seed: 2},
    {id: 'three-failing-minimum', length: PRIME, bins: 251, plant: [[900000, 251], [524287, 4294967295], [PRIME - 1, 999999]], expectLane: 524287, seed: 3},
    {id: 'empty-destination', length: 3, bins: 0, plant: [], expectLane: 0, hostResolved: true, seed: 4},
  ];
  const scatter = DISTRIBUTIONS.flatMap((distribution, d) => [{id: `${distribution}-b64-n65537`, distribution, bins: 64, length: 65537, seed: 7000 + d}, {id: `${distribution}-b7-n${PRIME}`, distribution, bins: 7, length: PRIME, seed: 7100 + d}]);
  const histogramFaults = [
    {id: 'fault-first', distribution: 'uniform', bins: 64, length: 1000, plant: [[0, 64]], seed: 11},
    {id: 'fault-last-u32max', distribution: 'uniform', bins: 64, length: 1000, plant: [[999, 4294967295]], seed: 12},
    {id: 'fault-three-failing', distribution: 'uniform', bins: 251, length: PRIME, plant: [[900000, 251], [524287, 4294967295], [PRIME - 1, 999999]], seed: 13},
    {id: 'fault-zero-bins', distribution: 'uniform', bins: 0, length: 5, plant: [], seed: 14},
  ];
  const edges = [{id: 'empty-empty', distribution: 'uniform', bins: 0, length: 0, seed: 21}, {id: 'no-indices', distribution: 'uniform', bins: 5, length: 0, seed: 22}];
  return {
    atomic: [
      {kernel: 'atomic_histogram', cases: [...grid, ...primes], faults: atomicFaults},
      {kernel: 'atomic_scatter_add_u32', cases: scatter, faults: atomicFaults.slice(0, 3)},
      {kernel: 'atomic_scatter_add_i32', cases: scatter, faults: atomicFaults.slice(0, 3)},
    ],
    histogram: [...grid, ...primes, ...histogramFaults, ...edges],
  };
}

function build(khan, work) {
  const run = args => { const result = spawnSync(khan, args, {encoding: 'utf8', timeout: 120000}); if (result.status !== 0) throw new Error(`khan ${args.join(' ')}: ${result.stderr}`); };
  const gp = name => join(khanRoot, 'examples/gpu-ports', name);
  writeFileSync(join(work, 'add.kh'), 'fn add(a i64, b i64) -> i64 { a b + } fn main() { 40 2 add println }');
  run(['build', join(work, 'add.kh'), '--target', 'wasm32-web', '--wasm-feature-sets',
    '--gpu-kernel', gp('atomic-histogram-u32.kh'), '--gpu-kernel', gp('atomic-scatter-add-u32.kh'), '--gpu-kernel', gp('atomic-scatter-add-i32.kh'), '--gpu-kernel', `${gp('vector-add-u32.kh')}:add`,
    '-o', join(work, 'dist')]);
  const specs = scenarioSpecs();
  mkdirSync(join(work, 'pkg'));
  const histogram = specs.histogram.map(spec => {
    const file = `${spec.id}.json`;
    run(['build', gp('histogram.kh'), '--target', 'webgpu-histogram', '--logical-length', String(spec.length), '--bins', String(spec.bins), '--gpu-reference-work', '1000000000', '-o', join(work, 'pkg', file)]);
    return {...spec, package: `/pkg/${file}`, sha256: sha256(readFileSync(join(work, 'pkg', file)))};
  });
  const scenarios = {expectedKernels: ['atomic_histogram', 'atomic_scatter_add_u32', 'atomic_scatter_add_i32', 'vector_add_u32'], atomic: specs.atomic, histogram};
  const text = `${JSON.stringify(scenarios)}\n`;
  writeFileSync(join(work, 'scenarios.json'), text);
  return {scenarios, scenariosSha256: sha256(text), distManifestSha256: sha256(readFileSync(join(work, 'dist/khan.web.json'))), packages: histogram.map(({id, length, bins, sha256: digest}) => ({id, length, bins, sha256: digest}))};
}

async function serve(work) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
  const PAGE = '<!doctype html><meta charset="utf-8"><title>khan webgpu</title><pre id="status">running</pre><script type="module" src="/web/qualification/webgpu-page.mjs"></script>';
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
    if (request.url === '/scenarios.json') { response.writeHead(200, {...headers, 'content-type': 'application/json'}); response.end(readFileSync(join(work, 'scenarios.json'))); return; }
    const hit = /^\/(dist|pkg|web|vm)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'dist' || hit[1] === 'pkg' ? join(work, hit[1]) : join(khanRoot, hit[1]));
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
    schema_version: 1, kind: 'khan-browser-webgpu-wgsl-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'WGSL targets executed on the engine\'s WebGPU adapter: elementwise gpu.atomic.add kernels (Proposed elementwise-atomic-add-0) loaded through a web-dist gpu section, and the whole-tensor u32 histogram package, each compared with an independent CPU reference over collision distributions, extents and faults; a run that needs a command-line flag is experimental; no performance or cross-adapter claim',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    inputs: {compiler_sha256: built.compilerSha256, dist_manifest_sha256: built.distManifestSha256, scenarios_sha256: built.scenariosSha256, histogram_packages: built.packages},
  };
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium';
  const flagsFor = engine.webgpuFlags ?? WEBGPU_FLAGS;
  const {server, report, requests, port} = await serve(work);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? flagsFor : []});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolve => setTimeout(() => resolve({timeout: true}), 20 * 60 * 1000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag); receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  if (!outcome.body?.ok) {
    return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, partial: outcome.body?.partial};
  }
  const {report: page, page: pageInfo} = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent;
  receipt.adapter = page.adapter;
  // Adapter kind comes only from isFallbackAdapter and the coarse user-agent fields; a run that explicitly requested the software adapter is labelled so even when the engine reports isFallbackAdapter=false.
  receipt.adapter_kind = !page.adapter.available ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
  if (engine.softwareRequested) receipt.adapter_label_note = `software adapter requested with --use-webgpu-adapter=swiftshader; the engine reported isFallbackAdapter=${page.adapter.isFallbackAdapter} and architecture ${JSON.stringify(page.adapter.architecture)}`;
  receipt.typed_refusals = page.refusals;
  receipt.counts = page.counts;
  receipt.rows = page.rows;
  receipt.failures = [...page.rows.filter(row => row.status !== 'passed'), ...page.refusals.filter(row => row.status === 'failed')];
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|dist\/|pkg\/|scenarios\.json$|report$|favicon\.ico$)/.test(entry));
  receipt.status = !page.ran ? (page.refusals.every(row => row.status === 'passed') ? 'adapter-unavailable' : 'observed-with-failures')
    : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
  {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed; AMD, Intel, Apple and mobile adapters were not run'},
  {id: 'webgpu-in-firefox-and-webkitgtk', reason: 'the installed Firefox and WebKitGTK builds expose no navigator.gpu here; they record the typed refusal only'},
  {id: 'software-adapters-other-than-swiftshader', reason: 'only a SwiftShader software adapter (system Chrome, explicitly requested) was run; Mesa lavapipe/llvmpipe and WARP were not'},
  {id: 'performance-and-timing', reason: 'no GPU timing, throughput or contention-cost measurement; timings in rows are wall-clock milliseconds of one submission on a shared host and are not a claim'},
  {id: 'wgsl-bit-exactness-across-adapters', reason: 'integer modulo-2^32 results were compared on each adapter run here; no cross-adapter equivalence or float behaviour is claimed'},
  {id: 'device-loss-and-memory-pressure', reason: 'no device loss, out-of-memory or quota condition was induced on a real device'},
  {id: 'amdgpu-atomics', reason: 'the atomic WGSL lowering was not compared with an AMDGPU lowering (still a typed E0503 refusal)'},
];

async function main() {
  const khan = resolve(argument('--khan'));
  const out = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-webgpu-'));
  try {
    const built = {...build(khan, work), compilerSha256: sha256(readFileSync(khan))};
    const results = [];
    // A software adapter (SwiftShader) run of the system Chrome is a first-class labelled fixture, never a hardware claim.
    const chrome = engines().find(candidate => candidate.id === 'system-chrome');
    const software = {...chrome, softwareRequested: true, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
      webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox']};
    for (const engine of [...engines(), software].filter(candidate => !only || candidate.id === only)) {
      const receipt = await runEngine(engine, work, built);
      writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      results.push(receipt);
      console.log(engine.id, receipt.status, receipt.adapter ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} fallback=${receipt.adapter.isFallbackAdapter}` : '', Object.entries(receipt.counts ?? {}).map(([family, count]) => `${family}:${count.passed}/${count.passed + count.failed}`).join(' '));
    }
    const receipts = readdirSync(out).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
    const first = receipts[0];
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({
      schema_version: 1, kind: 'khan-browser-webgpu-wgsl-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations. Chromium-family runs used command-line WebGPU flags and are experimental; no environment here is a support-ledger qualified state.',
      compiler_sha256: first.inputs?.compiler_sha256, scenarios_sha256: first.inputs?.scenarios_sha256,
      receipts: receipts.map(receipt => ({file: `${receipt.profile_id}.json`, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, adapter_kind: receipt.adapter_kind ?? null, experimental: receipt.experimental ?? false})),
      unmeasured_gates: [...receipts.filter(receipt => receipt.status === 'unmeasured').map(receipt => ({id: receipt.profile_id, kind: 'installed-but-not-runnable', reason: receipt.reason, missing_shared_libraries: receipt.engine.missing_shared_libraries})), ...UNMEASURED_GATES],
    }, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
