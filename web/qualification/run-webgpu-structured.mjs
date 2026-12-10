#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';

/**
 * Real-browser WebGPU execution of the Proposed `structured-workgroup-0` kernels (workgroup memory + workgroup barrier,
 * ABI `structured-workgroup-wgsl-0`), built from khan/examples/gpu-structured with `--workgroup-size N` and run through
 * the production `loadKernelPackage` + `GpuRuntime.submitKernel` path. Every GPU result over the logical extent is
 * compared bit for bit with an independent JS oracle (webgpu-structured-page.mjs); a 256-word guard region after the
 * logical end and the inputs are checked untouched; tile-gather fault cells assert the exact minimum failing global
 * invocation. Controls: (a) every `workgroupBarrier();` deleted at workgroup size 256 (observed, never asserted to race),
 * (b) one barrier wrapped in `if (lid < 4u)`, fed to `naga --capabilities none` (Naga 30.0.0 has no barrier-uniformity check and accepts it: recorded as an observed limitation) and to the browser's shader compiler (Tint), which must refuse it with its compilation messages recorded verbatim.
 *
 * Chromium-family engines run headed under xvfb with WEBGPU_FLAGS (a run that needs a flag is `experimental`), exactly as
 * run-webgpu.mjs does; engines without WebGPU record the typed refusal instead. Chrome run command line (the runner
 * spawns it itself; per engine `xvfb-run -a <engine> <flags> http://127.0.0.1:<port>/`):
 *   xvfb-run -a /usr/bin/google-chrome --no-first-run --no-default-browser-check --disable-extensions --disable-sync \
 *     --disable-background-networking --proxy-server=http://127.0.0.1:9 '--proxy-bypass-list=<-loopback>;127.0.0.1' \
 *     --user-data-dir=<fresh private profile> --enable-unsafe-webgpu --ignore-gpu-blocklist --enable-features=Vulkan \
 *     --use-angle=vulkan --disable-vulkan-surface --no-sandbox http://127.0.0.1:<port>/
 * Usage: run-webgpu-structured.mjs --khan <khan binary> --out <receipt directory> [--only <profile-id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
export const WEBGPU_FLAGS = ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--enable-features=Vulkan', '--use-angle=vulkan', '--disable-vulkan-surface', '--no-sandbox'];
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/wgsl'};
export const WORKGROUP_SIZES = [1, 3, 33, 64, 100, 256];
export const KERNELS = [
  {id: 'tile_reverse', file: 'tile-reverse-u32.kh', label: 'tile-reverse'},
  {id: 'tile_sum', file: 'tile-sum-u32.kh', label: 'tile-sum'},
  {id: 'tile_scan', file: 'tile-scan-u32.kh', label: 'tile-scan'},
  {id: 'tile_phases', file: 'tile-phases-u32.kh', label: 'tile-phases'},
  {id: 'tile_phase_first', file: 'tile-phase-workgroup-u32.kh', label: 'tile-phase-workgroup'},
  {id: 'tile_gather', file: 'tile-gather-u32.kh', label: 'tile-gather'},
];
const CONTROLLED = ['tile_reverse', 'tile_sum', 'tile_scan'];
const BARRIER = /^[ \t]*workgroupBarrier\(\);\n/gm;

function run(program, args) {
  const result = spawnSync(program, args, {encoding: 'utf8', timeout: 120000});
  return {status: result.status, stdout: result.stdout ?? '', stderr: result.stderr ?? ''};
}
function nagaVerdict(file) {
  const result = run('naga', ['--capabilities', 'none', file]);
  return {command: 'naga --capabilities none <file>', exit: result.status, output: `${result.stdout}${result.stderr}`.trim(), verdict: result.status === 0 ? 'accepted' : 'rejected'};
}

function build(khan, work) {
  mkdirSync(join(work, 'pkg'));
  const packages = {}, listing = [];
  for (const kernel of KERNELS) {
    for (const wg of WORKGROUP_SIZES) {
      const base = `${kernel.label}-wg${wg}`, out = join(work, 'pkg', `${base}.wgsl`);
      const result = run(khan, ['build', join(khanRoot, 'examples/gpu-structured', kernel.file), '--target', 'webgpu-wgsl', '--workgroup-size', String(wg), '-o', out]);
      if (result.status !== 0) throw new Error(`khan build ${base}: ${result.stderr}`);
      const wgsl = readFileSync(out), reflectionText = readFileSync(join(work, 'pkg', `${base}.reflect.json`));
      const reflection = JSON.parse(reflectionText);
      packages[`${kernel.id}/${wg}`] = {wgsl: `/pkg/${base}.wgsl`, reflection: `/pkg/${base}.reflect.json`, sha256: sha256(wgsl)};
      listing.push({kernel: kernel.label, workgroup_size: wg, wgsl_sha256: sha256(wgsl), reflection_sha256: sha256(reflectionText), build_id: reflection.buildId, abi: reflection.abiVersion, workgroup_bytes: reflection.structured.workgroupBytes, barriers: reflection.structured.barriers});
    }
  }
  // Controls are built from the exact Khan output at workgroup size 256.
  const controls = [], controlNaga = [];
  for (const kernel of KERNELS.filter(candidate => CONTROLLED.includes(candidate.id))) {
    const base = `${kernel.label}-wg256`, text = readFileSync(join(work, 'pkg', `${base}.wgsl`), 'utf8');
    const reflection = JSON.parse(readFileSync(join(work, 'pkg', `${base}.reflect.json`), 'utf8'));
    const barriers = [...text.matchAll(BARRIER)].length;
    if (barriers !== reflection.structured.barriers.perInvocation) throw new Error(`${base}: ${barriers} textual barriers, reflection says ${reflection.structured.barriers.perInvocation}`);
    const noBarrier = text.replace(BARRIER, '');
    if (noBarrier.includes('workgroupBarrier')) throw new Error(`${base}: a barrier survived the deletion`);
    const divergent = text.replace('  workgroupBarrier();\n', '  if (lid < 4u) {\n    workgroupBarrier();\n  }\n');
    if (divergent === text) throw new Error(`${base}: no barrier to wrap`);
    const files = {original: `${base}.wgsl`, noBarrier: `${base}.no-barrier.wgsl`, divergent: `${base}.divergent.wgsl`};
    writeFileSync(join(work, 'pkg', files.noBarrier), noBarrier); writeFileSync(join(work, 'pkg', files.divergent), divergent);
    controls.push({kernel: kernel.id, label: kernel.label, reflection, original: `/pkg/${files.original}`, noBarrier: `/pkg/${files.noBarrier}`, divergent: `/pkg/${files.divergent}`, barriersRemoved: barriers,
      divergentEdit: 'the first `workgroupBarrier();` replaced by `if (lid < 4u) { workgroupBarrier(); }`'});
    for (const variant of ['original', 'noBarrier', 'divergent']) controlNaga.push({kernel: kernel.label, variant, file: files[variant], sha256: sha256(readFileSync(join(work, 'pkg', files[variant]))), naga: nagaVerdict(join(work, 'pkg', files[variant]))});
  }
  const scenarios = {workgroupSizes: WORKGROUP_SIZES, packages, controls};
  const text = `${JSON.stringify(scenarios)}\n`;
  writeFileSync(join(work, 'scenarios.json'), text);
  const nagaVersion = run('naga', ['--version']);
  return {scenarios, scenariosSha256: sha256(text), packages: listing, controlNaga, nagaVersion: nagaVersion.stdout.trim() || nagaVersion.stderr.trim()};
}

async function serve(work) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
  let lastProgress = '';
  const PAGE = '<!doctype html><meta charset="utf-8"><title>khan webgpu structured</title><pre id="status">running</pre><script type="module" src="/web/qualification/webgpu-structured-page.mjs"></script>';
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    requests.push(`${request.method} ${request.url}`);
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (request.method === 'POST' && request.url === '/progress') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); lastProgress = Buffer.concat(chunks).toString(); if (process.env.KHAN_STRUCTURED_VERBOSE) console.error(lastProgress); });
      return;
    }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': 'text/html'}); response.end(PAGE); return; }
    if (request.url === '/scenarios.json') { response.writeHead(200, {...headers, 'content-type': 'application/json'}); response.end(readFileSync(join(work, 'scenarios.json'))); return; }
    const hit = /^\/(pkg|web|vm)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'pkg' ? join(work, 'pkg') : join(khanRoot, hit[1]));
    const file = hit && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {server, report, requests, port: server.address().port, progress: () => lastProgress};
}

const tally = rows => Object.fromEntries(['passed', 'failed', 'skipped', 'observed'].map(status => [status, rows.filter(row => row.status === status).length]));

async function runEngine(engine, work, built) {
  const receipt = {
    schema_version: 1, kind: 'khan-browser-webgpu-structured-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'Proposed structured-workgroup-0 kernels (tile-reverse, tile-sum, tile-scan, tile-phases, tile-phase-workgroup, tile-gather; ABI structured-workgroup-wgsl-0) executed on the engine\'s WebGPU adapter through loadKernelPackage + GpuRuntime.submitKernel at workgroup sizes 1, 3, 33, 64, 100 and 256, compared bit for bit with an independent JS oracle over the logical extent with guard-region, input-immutability and exact minimum-fault-lane checks, plus a missing-barrier observation control and a divergent-barrier compile-refusal control; a run that needs a command-line flag is experimental; no performance, cross-adapter or constant-time claim',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    inputs: {compiler_sha256: built.compilerSha256, scenarios_sha256: built.scenariosSha256, naga_version: built.nagaVersion, packages: built.packages},
    naga_controls: built.controlNaga,
  };
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium';
  const flagsFor = engine.webgpuFlags ?? WEBGPU_FLAGS;
  const {server, report, requests, port, progress} = await serve(work);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? flagsFor : []});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolve => setTimeout(() => resolve({timeout: true}), 40 * 60 * 1000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag); receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), last_page_progress: progress(), stderr_tail: stderr, partial: outcome.body?.partial};
  const {report: page, page: pageInfo} = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent;
  receipt.adapter = page.adapter;
  receipt.adapter_kind = !page.adapter.available ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
  if (engine.softwareRequested) receipt.adapter_label_note = `software adapter requested with --use-webgpu-adapter=swiftshader; the engine reported isFallbackAdapter=${page.adapter.isFallbackAdapter} and architecture ${JSON.stringify(page.adapter.architecture)}`;
  receipt.typed_refusals = page.refusals;
  receipt.rows = page.rows;
  // Naga 30.0.0 does not implement workgroupBarrier uniformity: its verdict on the divergent-barrier text is recorded as an observed limitation, never required to be a refusal. The browser's own compiler must refuse it (page row).
  const naga = built.controlNaga.filter(entry => entry.variant === 'divergent');
  const nagaRows = naga.map(entry => ({family: 'control-divergent-naga', id: `${entry.kernel}/divergent-barrier-naga`, status: 'observed', observed: entry.naga.verdict, naga_command: entry.naga.command, naga_exit: entry.naga.exit, naga_output: entry.naga.output, file: entry.file,
    note: 'Naga 30.0.0 does not check workgroupBarrier uniformity (also accepted under every --validate bitmask); an accepted verdict is a recorded limitation of the offline validator, not a pass or a failure'}));
  receipt.rows.push(...nagaRows);
  const counts = page.counts;
  for (const row of nagaRows) { counts[row.family] ??= {passed: 0, failed: 0, skipped: 0, observed: 0}; counts[row.family][row.status]++; }
  receipt.counts = counts;
  const cells = receipt.rows.filter(row => row.family === 'structured' || row.family === 'structured-fault');
  receipt.cell_totals = {cells: cells.length, ...tally(cells), skipped_workgroup_sizes_and_cells: receipt.rows.filter(row => row.status === 'skipped').length};
  receipt.control_summary = {
    divergent_barrier: naga.map(entry => ({kernel: entry.kernel, naga: entry.naga.verdict, browser: !page.ran ? 'not-run-no-adapter' : receipt.rows.find(row => row.id === `${entry.kernel}/divergent-barrier-compile`)?.status === 'passed' ? 'rejected' : 'not-rejected'})),
    missing_barrier: receipt.rows.filter(row => row.family === 'control-no-barrier' && row.status === 'observed').map(row => ({kernel: row.kernel, length: row.length, runs: row.runs, runsWithMismatch: row.runsWithMismatch, mismatchedCells: row.mismatchedCells, totalCells: row.totalCells})),
  };
  receipt.failures = [...receipt.rows.filter(row => !['passed', 'skipped', 'observed'].includes(row.status)), ...page.refusals.filter(row => row.status === 'failed')];
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|pkg\/|scenarios\.json$|report$|progress$|favicon\.ico$)/.test(entry));
  receipt.status = !page.ran ? (page.refusals.every(row => row.status === 'passed') ? 'adapter-unavailable' : 'observed-with-failures')
    : receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
  {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed; AMD, Intel, Apple and mobile adapters were not run'},
  {id: 'webgpu-in-firefox-and-webkitgtk', reason: 'the installed Firefox and WebKitGTK builds expose no navigator.gpu here; they record the typed refusal only'},
  {id: 'software-adapters-other-than-swiftshader', reason: 'only a SwiftShader software adapter (system Chrome, explicitly requested) was run; Mesa lavapipe/llvmpipe and WARP were not'},
  {id: 'performance-and-timing', reason: 'no GPU timing, throughput or contention-cost measurement; row timings are wall-clock milliseconds of one submission on a shared host and are not a claim'},
  {id: 'barrier-race-detection', reason: 'the missing-barrier control is an observation on one adapter; a run without mismatches does not show the barrier is unnecessary and a run with mismatches does not bound the race'},
  {id: 'wgsl-bit-exactness-across-adapters', reason: 'integer modulo-2^32 results were compared on each adapter run here; no cross-adapter equivalence is claimed'},
  {id: 'workgroup-sizes-beyond-256-and-non-1d-dispatch', reason: 'the profile caps the workgroup size at 256 and the dispatch at one dimension; neither bound was exceeded'},
  {id: 'device-loss-and-memory-pressure', reason: 'no device loss, out-of-memory or quota condition was induced on a real device'},
];

async function main() {
  const khan = resolve(argument('--khan'));
  const out = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-webgpu-structured-'));
  try {
    const built = {...build(khan, work), compilerSha256: sha256(readFileSync(khan))};
    const chrome = engines().find(candidate => candidate.id === 'system-chrome');
    const software = {...chrome, softwareRequested: true, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
      webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox']};
    for (const engine of [...engines(), software].filter(candidate => !only || candidate.id === only)) {
      const receipt = await runEngine(engine, work, built);
      writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      console.log(engine.id, receipt.status, receipt.adapter?.available ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} fallback=${receipt.adapter.isFallbackAdapter}` : '', receipt.cell_totals ? JSON.stringify(receipt.cell_totals) : '', Object.entries(receipt.counts ?? {}).map(([family, count]) => `${family}:${count.passed}p/${count.failed}f/${count.skipped}s/${count.observed}o`).join(' '));
    }
    const receipts = readdirSync(out).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
    const first = receipts[0];
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({
      schema_version: 1, kind: 'khan-browser-webgpu-structured-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations of the Proposed structured-workgroup-0 profile. Chromium-family runs used command-line WebGPU flags and are experimental; no environment here is a support-ledger qualified state.',
      compiler_sha256: first?.inputs?.compiler_sha256, scenarios_sha256: first?.inputs?.scenarios_sha256,
      receipts: receipts.map(receipt => ({file: `${receipt.profile_id}.json`, sha256: sha256(readFileSync(join(out, `${receipt.profile_id}.json`))), profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, adapter_kind: receipt.adapter_kind ?? null, experimental: receipt.experimental ?? false, cell_totals: receipt.cell_totals ?? null})),
      unmeasured_gates: [...receipts.filter(receipt => receipt.status === 'unmeasured').map(receipt => ({id: receipt.profile_id, kind: 'installed-but-not-runnable', reason: receipt.reason, missing_shared_libraries: receipt.engine.missing_shared_libraries})), ...UNMEASURED_GATES],
    }, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
