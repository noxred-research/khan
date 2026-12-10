#!/usr/bin/env node
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';
import {WEBGPU_FLAGS} from './run-webgpu.mjs';

/**
 * Real-browser run of a pinned subset of the WebGPU CTS (P013-T02): the f32 and f16 cases of the sin, cos, exp, log, inversesqrt,
 * sqrt, fma and atan2 builtin groups, executed in the page's main thread through the CTS's own loader. Chromium-family
 * engines run headed under xvfb with the run-webgpu.mjs WebGPU flags (a run that needs a flag is `experimental`); engines
 * without `navigator.gpu` record the typed `unmeasured` refusal. One new receipt per engine; nothing is overwritten.
 * Usage: run-cts.mjs --out <new receipt directory> [--only <engine id>] [--queries-file <json>] [--max-cases N]
 *                    [--adapter-mode hardware|fallback-software] [--cts-dir <gpuweb-cts checkout>] [--timeout-min N]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };

const SUITE_PINS = JSON.parse(readFileSync(join(here, '../../conformance/cts-pins-v1.json'), 'utf8'));
const CTS_PIN = SUITE_PINS.webgpu_cts;
export const PINNED_CTS = {
  repository: CTS_PIN.repository.replace('https://', ''), commit: CTS_PIN.commit,
  source_tarball_sha256: CTS_PIN.archive_sha256,
  build: CTS_PIN.build,
};
export const DEFAULT_CTS_DIR = join(process.env[SUITE_PINS.root_env] ?? SUITE_PINS.default_root, CTS_PIN.directory);
export const BUILTIN_GROUPS = ['sin', 'cos', 'exp', 'log', 'inversesqrt', 'sqrt', 'fma', 'atan2'];
export const FORMATS = ['f32', 'f16'];
export const DEFAULT_QUERIES = FORMATS.flatMap(format => BUILTIN_GROUPS.map(name => `webgpu:shader,execution,expression,call,builtin,${name}:${format}:*`));
export const ADAPTER_MODES = ['hardware', 'fallback-software'];
export const SCOPE = `Pinned WebGPU CTS (gpuweb/cts ${PINNED_CTS.commit}) subset only: the queries listed in \`queries\`, run in the main thread of the engine's page on the adapter recorded in \`adapter\`; skip and warn are never counted as pass; a run that needs a command-line flag is experimental; CTS success is not Khan language soundness proof`;
// Flags of the software-adapter run in run-webgpu.mjs (system Chrome, --use-webgpu-adapter=swiftshader).
export const SOFTWARE_WEBGPU_FLAGS = ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox'];
const TYPES = {'.js': 'text/javascript', '.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.bin': 'application/octet-stream', '.map': 'application/json', '.wgsl': 'text/wgsl'};
const QUERY_PATTERN = /^webgpu:[A-Za-z0-9_,]+(?::[A-Za-z0-9_,;="'.*+\-]*)*$/;

/** A query list must be a non-empty array of distinct `webgpu:` CTS query strings without whitespace or control characters. */
export function validateQueries(list) {
  if (!Array.isArray(list) || list.length === 0) throw new Error('query list must be a non-empty array of strings');
  const seen = new Set();
  for (const query of list) {
    if (typeof query !== 'string' || !QUERY_PATTERN.test(query)) throw new Error(`invalid CTS query ${JSON.stringify(query)}: must be a webgpu: query string without whitespace`);
    if (seen.has(query)) throw new Error(`duplicate CTS query ${query}`);
    seen.add(query);
  }
  return list;
}

/** The queries file is a JSON array of strings, or an object whose `queries` member is that array. */
export function parseQueriesFile(text) {
  const parsed = JSON.parse(text);
  return validateQueries(Array.isArray(parsed) ? parsed : parsed?.queries);
}

export function validateAdapterMode(mode) {
  if (!ADAPTER_MODES.includes(mode)) throw new Error(`--adapter-mode must be one of ${ADAPTER_MODES.join(', ')}, got ${JSON.stringify(mode)}`);
  return mode;
}

export function validateMaxCases(text) {
  if (text === undefined) return undefined;
  if (!/^[1-9][0-9]*$/.test(text)) throw new Error(`--max-cases must be a positive integer, got ${JSON.stringify(text)}`);
  return Number(text);
}

/** Receipt files are named from the engine id and requested adapter mode; both must be path-safe. */
export function receiptName(engineId, mode) {
  validateAdapterMode(mode);
  if (typeof engineId !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(engineId) || engineId.includes('..')) throw new Error(`unsafe engine id for a receipt name: ${JSON.stringify(engineId)}`);
  return `${engineId}.cts-${mode}.json`;
}

const emptyCounts = () => ({discovered: 0, executed: 0, pass: 0, fail: 0, warn: 0, skip: 0, other: 0});

/** Recount rows independently of the page's own tally. `discovered` is supplied by the page per query. */
export function countRows(rows, discovered = 0) {
  const counts = {...emptyCounts(), discovered};
  for (const row of rows) { counts.executed++; counts[['pass', 'fail', 'warn', 'skip'].includes(row.status) ? row.status : 'other']++; }
  return counts;
}

export function addCounts(...all) {
  const total = emptyCounts();
  for (const counts of all) for (const key of Object.keys(total)) total[key] += counts[key] ?? 0;
  return total;
}

export function countsConsistent(counts) { return counts.pass + counts.fail + counts.warn + counts.skip + counts.other === counts.executed; }

/**
 * The run verdict. Zero discovered cases (overall, or in any single query) is a failure of the run; only a run whose every
 * discovered case was executed and passed is `observed-all-passed`; skip and warn are never pass.
 */
export function verdict(counts, groups = []) {
  if (counts.discovered === 0 || groups.some(group => group.discovered === 0)) return 'failed-zero-discovered';
  if (!countsConsistent(counts)) return 'failed-inconsistent-counts';
  if (counts.fail > 0 || counts.other > 0) return 'observed-with-failures';
  if (counts.executed < counts.discovered) return 'observed-partial-capped';
  if (counts.warn > 0 || counts.skip > 0) return 'observed-with-warnings-or-skips';
  return counts.pass === counts.discovered ? 'observed-all-passed' : 'failed-inconsistent-counts';
}

/** `fallback-software` whenever the engine says so, the software adapter was requested, or the adapter identifies as SwiftShader. */
export function adapterLabel(adapter, mode) {
  if (!adapter?.available) return 'unavailable';
  const names = [adapter.vendor, adapter.architecture, adapter.device, adapter.description].join(' ').toLowerCase();
  return adapter.isFallbackAdapter === true || mode === 'fallback-software' || /swiftshader|llvmpipe|lavapipe|software/.test(names) ? 'fallback-software' : 'hardware';
}

export function firstFailures(rows, limit = 5) {
  return rows.filter(row => row.status !== 'pass' && row.status !== 'skip' && row.status !== 'warn').slice(0, limit).map(row => ({query: row.query, name: row.name, status: row.status, logs: row.logs}));
}

const fileSha256 = path => existsSync(path) ? sha256(readFileSync(path)) : null;

async function serve(ctsOut, pageSource, config) {
  let resolveReport;
  const report = new Promise(resolveIt => { resolveReport = resolveIt; });
  const requests = [];
  let progress = null;
  const PAGE = '<!doctype html><meta charset="utf-8"><title>khan cts</title><pre id="status">running</pre><script type="module" src="/page.mjs"></script>';
  const readBody = (request, then) => { const chunks = []; request.on('data', chunk => chunks.push(chunk)); request.on('end', () => then(JSON.parse(Buffer.concat(chunks)))); };
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    requests.push(`${request.method} ${request.url.split('?')[0]}`);
    if (request.method === 'POST' && request.url === '/report') { readBody(request, body => { response.writeHead(204, headers); response.end(); resolveReport(body); }); return; }
    if (request.method === 'POST' && request.url === '/progress') { readBody(request, body => { progress = body; response.writeHead(204, headers); response.end(); }); return; }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': 'text/html'}); response.end(PAGE); return; }
    if (request.url === '/page.mjs') { response.writeHead(200, {...headers, 'content-type': 'text/javascript'}); response.end(pageSource); return; }
    if (request.url === '/queries.json') { response.writeHead(200, {...headers, 'content-type': 'application/json'}); response.end(JSON.stringify(config)); return; }
    const hit = /^\/cts\/((?:[A-Za-z0-9_.=,-]+\/)*[A-Za-z0-9_.=,-]+)$/.exec(request.url);
    const file = hit && resolve(ctsOut, hit[1]);
    if (!file || !file.startsWith(`${ctsOut}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(resolveIt => server.listen(0, '127.0.0.1', resolveIt));
  return {server, report, requests, progress: () => progress, port: server.address().port};
}

function baseReceipt(engine, context) {
  const {mode, queries, ctsInputs, queriesFile, maxCases} = context;
  return {
    schema_version: 1, kind: 'khan-browser-webgpu-cts-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false, scope: SCOPE,
    requested_adapter_mode: mode, measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    pinned_cts: {...PINNED_CTS, ...ctsInputs},
    queries, query_list_sha256: sha256(`${JSON.stringify(queries)}\n`), queries_file: queriesFile,
    max_cases_per_query: maxCases ?? null,
    cts_options: {worker: 'none (main thread)', compatibility: false, unrollConstEvalLoops: false, forceFallbackAdapter: mode === 'fallback-software', expectations: 'none'},
  };
}

async function runEngine(engine, context) {
  const {mode, queries, maxCases, ctsOut, pageSource, timeoutMs} = context;
  const receipt = baseReceipt(engine, context);
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const gpuFlags = engine.family === 'chromium';
  if (mode === 'fallback-software' && !gpuFlags) return {...receipt, status: 'unmeasured', reason: 'the software-adapter mode is defined only for Chromium-family engines (--use-webgpu-adapter=swiftshader); this engine was not launched'};
  const flags = mode === 'fallback-software' ? SOFTWARE_WEBGPU_FLAGS : WEBGPU_FLAGS;
  const {server, report, requests, progress, port} = await serve(ctsOut, pageSource, {queries, adapterMode: mode, maxCasesPerQuery: maxCases ?? null});
  const started = performance.now();
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: gpuFlags, gpu: gpuFlags, extra: gpuFlags ? flags : []});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolveIt => setTimeout(() => resolveIt({timeout: true}), timeoutMs))]);
  const wall = Math.round(performance.now() - started);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag);
  receipt.experimental = gpuFlags; receipt.display = gpuFlags ? 'xvfb (headed)' : receipt.host.display;
  receipt.wall_time_ms = wall;
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, partial_progress: progress()};
  const page = outcome.body;
  receipt.engine.user_agent = page.userAgent;
  receipt.adapter = page.adapter;
  receipt.adapter_label = adapterLabel(page.adapter, mode);
  receipt.hardware_claim_eligible = receipt.adapter_label === 'hardware' && mode === 'hardware';
  if (receipt.adapter_label === 'fallback-software' && mode === 'hardware') receipt.adapter_label_note = 'hardware was requested but the adapter is a software/fallback adapter; the rows are labelled fallback-software and are not a hardware claim';
  if (mode === 'fallback-software' && page.adapter.available && page.adapter.isFallbackAdapter !== true) receipt.adapter_label_note = `software adapter requested (--use-webgpu-adapter=swiftshader, forceFallbackAdapter); the engine reported isFallbackAdapter=${page.adapter.isFallbackAdapter} and architecture ${JSON.stringify(page.adapter.architecture)}`;
  if (!page.ran) return {...receipt, status: 'unmeasured', reason: `no usable WebGPU adapter: ${page.adapter.reason}`, counts: page.counts, groups: []};
  const rows = page.rows.map(row => ({...row, adapter_label: receipt.adapter_label}));
  const groups = page.groups.map(group => {
    const recount = countRows(rows.filter(row => row.query === group.query), group.discovered);
    return {query: group.query, ...recount, wall_ms: group.wall_ms, error: group.error, page_tally_matches: ['discovered', 'executed', 'pass', 'fail', 'warn', 'skip', 'other'].every(key => recount[key] === group[key])};
  });
  const counts = addCounts(...groups);
  receipt.counts = counts; receipt.groups = groups; receipt.rows = rows;
  receipt.page_tally_matches = groups.every(group => group.page_tally_matches) && Object.keys(counts).every(key => counts[key] === page.counts[key]);
  receipt.cts_version = page.ctsVersion;
  receipt.first_failures = firstFailures(rows);
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|page\.mjs$|queries\.json$|cts\/|report$|progress$|favicon\.ico$)/.test(entry));
  receipt.status = receipt.page_tally_matches ? verdict(counts, groups) : 'failed-inconsistent-counts';
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'cts-outside-the-pinned-subset', reason: 'only the queries listed in each receipt were run (f32 and f16 cases of eight builtin groups); no other CTS test, no abstract-float case, no API or validation test'},
  {id: 'worker-and-compatibility-modes', reason: 'cases ran in the page main thread, core feature level; dedicated/shared/service workers and compatibility mode were not run'},
  {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed'},
  {id: 'language-soundness', reason: 'CTS success is not Khan language soundness proof'},
];

async function main() {
  const out = argument('--out');
  if (!out) throw new Error('usage: run-cts.mjs --out <new receipt directory> [--only <engine id>] [--queries-file <json>] [--max-cases N] [--adapter-mode hardware|fallback-software]');
  const outDir = resolve(out);
  if (existsSync(outDir) && readdirSync(outDir).length > 0) throw new Error(`refusing to write into non-empty ${outDir}; receipts are new-only`);
  const mode = validateAdapterMode(argument('--adapter-mode') ?? 'hardware');
  const maxCases = validateMaxCases(argument('--max-cases'));
  const only = argument('--only');
  const queriesPath = argument('--queries-file') && resolve(argument('--queries-file'));
  const queries = queriesPath ? parseQueriesFile(readFileSync(queriesPath, 'utf8')) : validateQueries([...DEFAULT_QUERIES]);
  const ctsDir = resolve(argument('--cts-dir') ?? process.env.KHAN_GPUWEB_CTS ?? DEFAULT_CTS_DIR);
  const ctsOut = join(ctsDir, 'out');
  if (!existsSync(join(ctsOut, 'common/internal/file_loader.js'))) throw new Error(`no built CTS at ${ctsOut}`);
  const tarball = `${ctsDir}.tar.gz`;
  const tarballSha = fileSha256(tarball);
  if (tarballSha !== PINNED_CTS.source_tarball_sha256) throw new Error(`CTS source tarball ${tarball} sha256 ${tarballSha} does not match the pin ${PINNED_CTS.source_tarball_sha256}`);
  for (const [name, digest] of Object.entries(CTS_PIN.files)) {
    const actual = fileSha256(join(ctsDir, name));
    if (actual !== digest) throw new Error(`CTS file ${name} sha256 ${actual} does not match the pin ${digest}`);
  }
  const ctsInputs = {
    directory: ctsDir, verified_source_tarball: tarball, verified_source_tarball_sha256: tarballSha,
    verified_file_sha256: CTS_PIN.files,
    resources_cache_hashes_json_sha256: fileSha256(join(ctsOut, 'resources/cache/hashes.json')),
  };
  const queriesFile = queriesPath ? {path: queriesPath, sha256: fileSha256(queriesPath)} : null;
  const timeoutMs = Number(argument('--timeout-min') ?? 30) * 60 * 1000;
  const context = {mode, queries, maxCases, ctsOut, ctsInputs, queriesFile, timeoutMs, pageSource: readFileSync(join(here, 'cts-page.mjs'))};
  const selected = engines().filter(engine => !only || engine.id === only);
  if (selected.length === 0) throw new Error(`no engine matches --only ${only}`);
  mkdirSync(outDir, {recursive: true});
  const started = performance.now();
  const results = [];
  for (const engine of selected) {
    const receipt = await runEngine(engine, context);
    writeFileSync(join(outDir, receiptName(engine.id, mode)), `${JSON.stringify(receipt, null, 1)}\n`, {flag: 'wx'});
    results.push(receipt);
    console.log(engine.id, mode, receipt.status, receipt.adapter?.available ? `${receipt.adapter.vendor}/${receipt.adapter.architecture} label=${receipt.adapter_label}` : '', receipt.reason ?? '', receipt.wall_time_ms !== undefined ? `${receipt.wall_time_ms}ms` : '');
    for (const group of receipt.groups ?? []) console.log(`  ${group.query} discovered=${group.discovered} executed=${group.executed} pass=${group.pass} fail=${group.fail} warn=${group.warn} skip=${group.skip}${group.other ? ` other=${group.other}` : ''}${group.error ? ` error=${group.error}` : ''}`);
    if (receipt.counts && receipt.groups?.length) console.log('  TOTAL', JSON.stringify(receipt.counts));
    for (const failure of receipt.first_failures ?? []) console.log('  FAIL', failure.name, JSON.stringify(failure.logs));
  }
  writeFileSync(join(outDir, 'index.json'), `${JSON.stringify({
    schema_version: 1, kind: 'khan-browser-webgpu-cts-index', qualification: 'not-qualified', publication_authorized: false, scope: SCOPE,
    requested_adapter_mode: mode, total_wall_time_ms: Math.round(performance.now() - started), query_list_sha256: sha256(`${JSON.stringify(queries)}\n`),
    receipts: results.map(receipt => ({file: receiptName(receipt.profile_id, mode), profile_id: receipt.profile_id, status: receipt.status, adapter_label: receipt.adapter_label ?? null, counts: receipt.counts ?? null, reason: receipt.reason ?? null})),
    unmeasured_gates: UNMEASURED_GATES,
  }, null, 1)}\n`, {flag: 'wx'});
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
