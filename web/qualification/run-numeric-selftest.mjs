#!/usr/bin/env node
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import http from 'node:http';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';
import {WEBGPU_FLAGS} from './run-webgpu.mjs';
import {SOFTWARE_WEBGPU_FLAGS, adapterLabel, validateAdapterMode} from './run-cts.mjs';

/**
 * Real-browser collection for `numeric-selftest@v1` (ADR-K029, P013-T02): the pinned WGSL built-in corpus runs on every selected
 * engine for `stability.sessions` fresh browser launches x `stability.runs_per_session` passes (both fixed in the corpus before
 * collection). The output is a raw-sample file; khan/tools/numeric_selftest.py derives errors, stability and the divergence list
 * from it. Chromium-family engines run headed under xvfb with the run-webgpu.mjs flags (so the run is `experimental`); engines
 * without WebGPU record the typed refusal. Software adapters are labelled fallback-software and never a hardware claim.
 * Usage: run-numeric-selftest.mjs --out <new directory> [--only <engine id>] [--adapter-mode hardware|fallback-software] [--corpus <json>] [--khan <khan binary>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan numeric selftest</title><pre id="status">running</pre><script type="module" src="/page.mjs"></script>';

/** Raw-file name for an engine and adapter mode; both must be path-safe. */
export function rawName(engineId, mode) {
  validateAdapterMode(mode);
  if (typeof engineId !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(engineId) || engineId.includes('..')) throw new Error(`unsafe engine id for a file name: ${JSON.stringify(engineId)}`);
  return `${engineId}.numeric-${mode}.raw.json`;
}

/** A corpus must fix N before collection and every operation's row count must match its expected values. */
export function validateCorpus(corpus) {
  if (corpus?.kind !== 'khan-numeric-selftest-corpus' || !Array.isArray(corpus.operations) || corpus.operations.length === 0) throw new Error('not a numeric-selftest corpus');
  const {runs_per_session: runs, sessions} = corpus.stability ?? {};
  if (!Number.isInteger(runs) || runs < 2 || !Number.isInteger(sessions) || sessions < 2) throw new Error('corpus must fix runs_per_session >= 2 and sessions >= 2 before collection');
  for (const spec of corpus.operations) if (spec.input_bits.length === 0 || spec.input_bits.length !== spec.expected_bits.length) throw new Error(`${spec.id}: empty or inconsistent operation`);
  return corpus;
}

/** Build every Khan-emitted kernel of the corpus with the given CLI; returns the WGSL texts and the identities that go into the raw file. */
export function buildKhanKernels(corpus, khan) {
  const kernels = {};
  const emitted = corpus.operations.filter(spec => spec.source === 'khan-emitted');
  if (emitted.length === 0) return {kernels, identity: null};
  if (!khan) throw new Error('this corpus contains Khan-emitted kernels: pass --khan <khan binary>');
  const work = mkdtempSync(join(tmpdir(), 'khan-numeric-'));
  try {
    for (const spec of emitted) {
      const source = join(work, `${spec.op}.kh`), wgsl = join(work, `${spec.op}.wgsl`), reflect = join(work, `${spec.op}.reflect.json`);
      writeFileSync(source, spec.khan_kernel);
      const result = spawnSync(khan, ['build', source, '--target', 'webgpu-wgsl', '-o', wgsl], {encoding: 'utf8', timeout: 120000});
      if (result.status !== 0) throw new Error(`khan build ${spec.id}: ${result.stderr}`);
      const text = readFileSync(wgsl, 'utf8'), reflection = JSON.parse(readFileSync(reflect, 'utf8'));
      kernels[spec.id] = {wgsl: text, parameterBytes: reflection.parameterBytes, wgsl_sha256: sha256(text), reflection_sha256: sha256(readFileSync(reflect)), kernel_source_sha256: sha256(spec.khan_kernel)};
    }
  } finally { rmSync(work, {recursive: true, force: true}); }
  return {kernels, identity: {khan_binary_sha256: sha256(readFileSync(khan)), khan_binary: khan, kernels: Object.fromEntries(Object.entries(kernels).map(([id, kernel]) => [id, {wgsl_sha256: kernel.wgsl_sha256, reflection_sha256: kernel.reflection_sha256, kernel_source_sha256: kernel.kernel_source_sha256}]))}};
}

async function onePage(engine, mode, corpusText, kernels) {
  let resolveReport;
  const report = new Promise(resolveIt => { resolveReport = resolveIt; });
  const requests = [];
  const pageSource = readFileSync(join(here, 'numeric-selftest-page.mjs'));
  const libSource = readFileSync(join(here, 'numeric-selftest-lib.mjs'));
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    requests.push(`${request.method} ${request.url}`);
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    const body = {'/': [PAGE, 'text/html'], '/page.mjs': [pageSource, 'text/javascript'], '/lib.mjs': [libSource, 'text/javascript'],
      '/corpus.json': [corpusText, 'application/json'], '/config.json': [JSON.stringify({adapterMode: mode, kernels}), 'application/json']}[request.url];
    if (!body) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': body[1]});
    response.end(body[0]);
  });
  await new Promise(resolveIt => server.listen(0, '127.0.0.1', resolveIt));
  const chromium = engine.family === 'chromium';
  const flags = mode === 'fallback-software' ? SOFTWARE_WEBGPU_FLAGS : WEBGPU_FLAGS;
  const launched = launchEngine(engine, `http://127.0.0.1:${server.address().port}/`, {headed: chromium, gpu: chromium, extra: chromium ? flags : []});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolveIt => setTimeout(() => resolveIt({timeout: true}), 600000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  return {outcome, stderr, flags: launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag), unexpected: requests.filter(entry => !/^(GET|POST) \/(?:|page\.mjs|lib\.mjs|corpus\.json|config\.json|report|favicon\.ico)$/.test(entry))};
}

async function collect(engine, mode, corpus, corpusText, built) {
  const base = {schema_version: 1, kind: 'khan-numeric-selftest-raw', profile_id: engine.id, requested_adapter_mode: mode, corpus_id: corpus.id,
    corpus_sha256: sha256(corpusText), qualification: 'not-qualified', measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    stability: corpus.stability, khan_wgsl: built.identity};
  if (!existsSync(engine.path)) return {...base, status: 'unmeasured', reason: 'executable not present on this host'};
  if (mode === 'fallback-software' && engine.family !== 'chromium') return {...base, status: 'unmeasured', reason: 'the software-adapter mode is defined only for Chromium-family engines; this engine was not launched'};
  const sessions = [];
  let adapter, flags, features, skipped = {}, userAgent, unexpected = [];
  for (let session = 0; session < corpus.stability.sessions; session++) {
    const {outcome, stderr, flags: used, unexpected: extra} = await onePage(engine, mode, corpusText, built.kernels);
    flags = used; unexpected.push(...extra);
    if (!outcome.body?.ok) return {...base, flags, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, completed_sessions: sessions.length};
    const page = outcome.body;
    if (!page.ran) return {...base, flags, status: 'unmeasured', reason: `no usable WebGPU adapter: ${page.adapter.reason}`};
    if (adapter && JSON.stringify(adapter) !== JSON.stringify(page.adapter)) return {...base, flags, status: 'failed', reason: 'adapter identity changed between sessions', first: adapter, later: page.adapter};
    adapter = page.adapter; features = page.device_features; skipped = page.skipped_operations; userAgent = page.userAgent;
    sessions.push({runs: page.runs, uncaptured_errors: page.uncaptured_errors});
  }
  return {...base, flags, experimental: engine.family === 'chromium', display: engine.family === 'chromium' ? 'xvfb (headed)' : base.host.display,
    status: 'collected', engine: {...base.engine, user_agent: userAgent}, adapter, adapter_class: adapterLabel(adapter, mode), features,
    hardware_claim_eligible: adapterLabel(adapter, mode) === 'hardware' && mode === 'hardware',
    skipped_operations: skipped, sessions, unexpected_loopback_requests: unexpected};
}

async function main() {
  const out = argument('--out');
  if (!out) throw new Error('usage: run-numeric-selftest.mjs --out <new directory> [--only <engine id>] [--adapter-mode hardware|fallback-software] [--corpus <json>] [--khan <khan binary>]');
  const outDir = resolve(out);
  if (existsSync(outDir) && readdirSync(outDir).length > 0) throw new Error(`refusing to write into non-empty ${outDir}; raw samples are new-only`);
  const mode = validateAdapterMode(argument('--adapter-mode') ?? 'hardware');
  const corpusPath = resolve(argument('--corpus') ?? join(here, '../../conformance/numeric-selftest-v1.json'));
  const corpusText = readFileSync(corpusPath, 'utf8');
  const corpus = validateCorpus(JSON.parse(corpusText));
  const built = buildKhanKernels(corpus, argument('--khan') && resolve(argument('--khan')));
  const only = argument('--only');
  const selected = engines().filter(engine => !only || engine.id === only);
  if (selected.length === 0) throw new Error(`no engine matches --only ${only}`);
  mkdirSync(outDir, {recursive: true});
  for (const engine of selected) {
    const raw = await collect(engine, mode, corpus, corpusText, built);
    writeFileSync(join(outDir, rawName(engine.id, mode)), `${JSON.stringify(raw)}\n`, {flag: 'wx'});
    console.log(engine.id, mode, raw.status, raw.adapter ? `${raw.adapter.vendor}/${raw.adapter.architecture} class=${raw.adapter_class}` : '', raw.reason ?? '');
  }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
