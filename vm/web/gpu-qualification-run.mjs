#!/usr/bin/env node
// P012-T04 runner: both common32 GPU VM dispatch forms (switch, select-chain) through the production GPU VM host in every locally
// installed engine that exposes WebGPU, compared with the native CPU VM / independent Python reference corpus.
// Usage: gpu-qualification-run.mjs --out <receipt dir> [--corpus-qual <dir>] [--corpus-base <dir>] [--only <profile-id>] [--node-only]
// Without --corpus-* the corpora are generated with `cargo run --example gpu_qualification_corpus|gpu_corpus` (needs cargo + python3).
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from '../../web/qualification/engines.mjs';
import {WEBGPU_FLAGS} from '../../web/qualification/run-webgpu.mjs';
import {FAMILIES, FORMS, launchShapeCases, hostRefusalRow, loadCasePackage, readbackPredicateRows, staticMutationRows} from './gpu-qualification-lib.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const khanRoot = resolve(here, '../..'), vmRoot = resolve(here, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/plain', '.wasm': 'application/wasm'};
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan gpu vm qualification</title><pre id="status">running</pre><script type="module" src="/vm/web/gpu-qualification-page.mjs"></script>';
export const HARNESS_FILES = ['vm/web/gpu-qualification-run.mjs', 'vm/web/gpu-qualification-page.mjs', 'vm/web/gpu-qualification-lib.mjs', 'vm/web/gpu-static-check.mjs', 'vm/web/gpu-host.mjs', 'vm/web/gpu-package.mjs',
  'vm/web/gpu-differential.mjs', 'vm/web/test-gpu-vm.mjs', 'vm/web/contract.mjs', 'vm/examples/gpu_qualification_corpus.rs', 'vm/examples/gpu_corpus.rs', 'vm/src/wgsl.rs', 'vm/generated/vm-switch.wgsl', 'vm/generated/vm-select.wgsl',
  'vm/generated/gpu-contract.mjs', 'vm/generated/reference.py', 'web/runtime.mjs', 'web/qualification/engines.mjs', 'web/qualification/run-webgpu.mjs'];
const hashFiles = () => Object.fromEntries(HARNESS_FILES.map(file => [`khan/${file}`, sha256(readFileSync(join(khanRoot, file)))]));

function buildCorpus(example, work, name) {
  const out = join(work, name);
  const result = spawnSync('cargo', ['run', '-q', '--manifest-path', join(vmRoot, 'Cargo.toml'), '--example', example, '--', out], {encoding: 'utf8', timeout: 1_800_000});
  if (result.status !== 0) throw new Error(`cargo ${example}: ${result.stderr.slice(-600)}`);
  return out;
}
function corpusIdentity(dir, file) {
  const manifestBytes = readFileSync(join(dir, file)), manifest = JSON.parse(manifestBytes);
  return {manifest: file, manifest_sha256: sha256(manifestBytes), cases: manifest.cases.length, packages: manifest.cases.flatMap(c => c.packages).length,
    package_sha256_of_sorted: sha256(manifest.cases.flatMap(c => c.packages.map(p => `${p.artifact}:${p.sha256}`)).sort().join('\n')), claim_class: manifest.claimClass};
}

async function serve(dirs) {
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
    const hit = /^\/(web|vm|corpus-qual|corpus-base)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'corpus-qual' ? dirs.qual : hit[1] === 'corpus-base' ? dirs.base : join(khanRoot, hit[1]));
    const file = hit && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file) || !TYPES[extname(file)]) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)]}); response.end(readFileSync(file));
  });
  await new Promise(resolvePromise => server.listen(0, '127.0.0.1', resolvePromise));
  return {server, report, requests, port: server.address().port};
}

const summarise = rows => {
  const table = {};
  for (const family of FAMILIES) for (const form of [...FORMS, 'both']) table[`${family}/${form}`] = {passed: 0, failed: 0, observed: 0};
  for (const row of rows) {
    const keys = row.form ? [`${row.family}/${row.form}`] : FORMS.map(form => `${row.family}/${form}`);
    for (const key of keys) { table[key] ??= {passed: 0, failed: 0, observed: 0}; table[key][row.status === 'passed' ? 'passed' : row.status === 'observed' ? 'observed' : 'failed']++; }
  }
  return Object.fromEntries(Object.entries(table).filter(([key, value]) => !key.endsWith('/both') && value.passed + value.failed + value.observed > 0));
};
const SCOPE = 'Both common32 GPU VM WGSL dispatch forms (switch, select-chain) executed through the production GPU VM host (createGpuVmSession on a GpuRuntime) in the engine\'s WebGPU adapter, compared with the native CPU VM and independent Python reference over same-PC, distinct-PC and continuation-fault workloads; under-dispatch and lane-collision launch shapes refused by the host (with raw-device negative controls); static WGSL structure checked for collectives and returns in the interpreter loop. Chromium-family runs need command-line WebGPU flags (experimental). No performance, wall-clock preemption, cross-adapter or profile qualification claim.';

async function runEngine(engine, base) {
  const receipt = {schema_version: 1, kind: 'khan-gpu-vm-host-qualification-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false, scope: SCOPE,
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine), inputs: base.inputs};
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium', flags = engine.webgpuFlags ?? WEBGPU_FLAGS;
  // An engine killed by an outside signal (shared host: other jobs reap browsers) is relaunched; every attempt stays in the receipt.
  const attempts = [];
  let server, requests, launched, stderr, outcome;
  for (let attempt = 1; attempt <= 3; attempt++) {
    let report, port;
    ({server, report, requests, port} = await serve(base.dirs));
    launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? flags : []});
    const started = Date.now();
    outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolvePromise => setTimeout(() => resolvePromise({timeout: true}), 25 * 60 * 1000))]);
    stderr = launched.stderr(); launched.stop(); server.closeAllConnections(); server.close();
    attempts.push({attempt, outcome: outcome.body ? (outcome.body.ok ? 'report' : 'page-error') : outcome.timeout ? 'timeout' : 'launch-failure', launch_failure: outcome.launchFailure ?? null, seconds: Math.round((Date.now() - started) / 1000)});
    if (!outcome.launchFailure?.signal) break;
  }
  receipt.launch_attempts = attempts;
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag.startsWith('/tmp/khan-qual-') ? '<fresh private profile>' : flag);
  receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, partial_rows: outcome.body?.partial?.rows?.length};
  const {report: page, page: pageInfo} = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent; receipt.adapter = page.adapter;
  receipt.adapter_kind = !page.adapter.available ? 'unavailable' : page.adapter.isFallbackAdapter || engine.softwareRequested ? 'sw-adapter' : 'hardware-or-driver-reported';
  if (engine.softwareRequested) receipt.adapter_label_note = `software adapter requested with --use-webgpu-adapter=swiftshader; the engine reported isFallbackAdapter=${page.adapter.isFallbackAdapter} and architecture ${JSON.stringify(page.adapter.architecture)}`;
  if (!page.ran) return {...receipt, status: 'adapter-unavailable', reason: page.adapter.reason, rows: [], counts: {}};
  receipt.counts = summarise(page.rows); receipt.rows = page.rows;
  receipt.baseline_differential = page.baseline.ok ? {ok: true, claim_class: page.baseline.claimClass, adapter: page.baseline.adapter, cases: page.baseline.cases, negative_cases: page.baseline.negativeCases, covered_opcodes: page.baseline.coveredOpcodes.length,
    outcomes_sha256: sha256(JSON.stringify(page.baseline.outcomes)), outcomes: page.baseline.outcomes.map(({case: name, form, status}) => ({case: name, form, status})), remaining_runtime: page.baseline.remaining, non_claims: page.baseline.nonClaims} : page.baseline;
  receipt.host_refusal_codes_observed = page.refusalCodes; receipt.runtime_log = page.runtimeLog;
  receipt.failures = page.rows.filter(row => row.status === 'failed'); if (!page.baseline.ok) receipt.failures.push({family: 'baseline-differential', id: 'gpu-differential.mjs', status: 'failed', detail: page.baseline});
  receipt.family_status = Object.fromEntries(FAMILIES.map(family => [family, Object.fromEntries(FORMS.map(form => {
    const mine = page.rows.filter(row => row.family === family && row.form === form);
    return [form, mine.length === 0 ? 'unmeasured' : mine.some(row => row.status === 'failed') ? 'failed' : 'observed-all-passed'];
  }))]));
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|corpus-qual\/|corpus-base\/|report$|favicon\.ico$)/.test(entry));
  receipt.status = receipt.failures.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  return receipt;
}

/** Everything that needs no device: the static WGSL rules (with negative controls), host launch-shape refusals and the readback predicate. */
async function nodeLevel(base) {
  const fetchQual = async name => new Uint8Array(readFileSync(join(base.dirs.qual, name)));
  const qual = JSON.parse(readFileSync(join(base.dirs.qual, 'gpu-qualification-corpus.json')));
  const templates = {switch: readFileSync(join(vmRoot, 'generated/vm-switch.wgsl'), 'utf8'), 'select-chain': readFileSync(join(vmRoot, 'generated/vm-select.wgsl'), 'utf8')};
  const rows = staticMutationRows(templates);
  for (const name of ['same-pc-memory-64', 'distinct-pc-branch-64']) {
    const c = qual.cases.find(candidate => candidate.name === name);
    for (const info of c.packages) {
      const vmPackage = await loadCasePackage(fetchQual, info);
      for (const shape of launchShapeCases(c.options)) rows.push({...await hostRefusalRow(shape, c, vmPackage, null), form: info.form});
      if (name === 'same-pc-memory-64') rows.push(...readbackPredicateRows(c, vmPackage, info.form));
    }
  }
  return rows;
}

async function main() {
  const out = resolve(argument('--out') ?? 'khan/evidence/web/vm-gpu'), only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-gpu-vm-qual-'));
  try {
    const dirs = {qual: argument('--corpus-qual') ? resolve(argument('--corpus-qual')) : buildCorpus('gpu_qualification_corpus', work, 'qual'),
      base: argument('--corpus-base') ? resolve(argument('--corpus-base')) : buildCorpus('gpu_corpus', work, 'base')};
    const base = {dirs, inputs: {harness_sha256: hashFiles(), qualification_corpus: corpusIdentity(dirs.qual, 'gpu-qualification-corpus.json'), baseline_corpus: corpusIdentity(dirs.base, 'gpu-corpus.json')}};
    const rows = await nodeLevel(base), failed = rows.filter(row => row.status === 'failed');
    writeFileSync(join(out, 'node-host-level.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-gpu-vm-node-level-receipt', qualification: 'not-qualified', publication_authorized: false, measured_at_utc: new Date().toISOString(), node: process.version,
      scope: 'Device-free checks: static WGSL structure of the generated templates with in-memory negative controls, production-host refusal of under-dispatch and lane-collision launch shapes with runtime=null (no device exists), and the production readback predicate over CPU-oracle control words. Not GPU execution evidence.',
      inputs: base.inputs, counts: summarise(rows), status: failed.length ? 'observed-with-failures' : 'observed-all-passed', failures: failed, rows}, null, 1)}\n`);
    console.log('node-host-level', failed.length ? `FAILED ${failed.length}` : 'observed-all-passed', JSON.stringify(summarise(rows)));
    if (!process.argv.includes('--node-only')) {
      const chrome = engines().find(candidate => candidate.id === 'system-chrome');
      const software = {...chrome, softwareRequested: true, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
        webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox']};
      for (const engine of [...engines(), software].filter(candidate => !only || candidate.id === only)) {
        const receipt = await runEngine(engine, base);
        writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
        console.log(engine.id, receipt.status, receipt.adapter?.available ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} fallback=${receipt.adapter.isFallbackAdapter}` : receipt.reason ?? '', Object.entries(receipt.counts ?? {}).map(([key, count]) => `${key}:${count.passed}/${count.passed + count.failed}`).join(' '));
      }
    }
    const receipts = readdirSync(out).filter(name => name.endsWith('.json') && !['index.json', 'node-host-level.json'].includes(name)).sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
    const node = JSON.parse(readFileSync(join(out, 'node-host-level.json'), 'utf8'));
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-gpu-vm-host-qualification-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations of the common32 GPU VM production host. Chromium-family runs use command-line WebGPU flags and are experimental; software-adapter results are labelled and are not hardware evidence; no environment here is a support-ledger qualified state.',
      inputs: node.inputs, node_level: {file: 'node-host-level.json', status: node.status, counts: node.counts},
      receipts: receipts.map(receipt => ({file: `${receipt.profile_id}.json`, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, adapter_kind: receipt.adapter_kind ?? null,
        adapter: receipt.adapter?.available ? {vendor: receipt.adapter.vendor, architecture: receipt.adapter.architecture, device: receipt.adapter.device, description: receipt.adapter.description, isFallbackAdapter: receipt.adapter.isFallbackAdapter} : null,
        experimental: receipt.experimental ?? false, family_status: receipt.family_status ?? null, counts: receipt.counts ?? null, reason: receipt.reason ?? null})),
      unmeasured_gates: [...receipts.filter(receipt => receipt.status === 'unmeasured').map(receipt => ({id: receipt.profile_id, kind: 'installed-but-not-runnable', reason: receipt.reason, missing_shared_libraries: receipt.engine.missing_shared_libraries})),
        ...receipts.filter(receipt => receipt.status === 'adapter-unavailable').map(receipt => ({id: receipt.profile_id, kind: 'no-webgpu-adapter', reason: receipt.reason})),
        {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed; AMD, Intel, Apple and mobile adapters were not run'},
        {id: 'software-adapters-other-than-swiftshader', reason: 'only a SwiftShader software adapter (system Chrome, explicitly requested) was run'},
        {id: 'performance-and-timing', reason: 'elapsedMs fields are wall-clock milliseconds of a shared host and are not a claim'},
        {id: 'device-loss-and-memory-pressure', reason: 'device destruction of a pending VM quantum is exercised only by the baseline differential; no memory-pressure or loss-recovery measurement'}]}, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
