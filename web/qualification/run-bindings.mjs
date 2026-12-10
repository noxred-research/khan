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
 * Real-browser run of the generated scalar JS binding (P009-T03) and of the release-artifact scan over the injected-defect
 * corpus (P009-T02) in every locally installed engine, one receipt per engine. The page imports the committed generated
 * module and the loader from a loopback server and posts its rows back; nothing is inferred for engines that were not run.
 * Usage: run-bindings.mjs --khan <khan binary> --out <receipt directory> [--only <profile-id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = resolve(here, '..');
const khanRoot = resolve(webRoot, '..');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wasm': 'application/wasm', '.js': 'text/javascript'};
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan bindings</title><pre id="status">running</pre><script type="module" src="/web/qualification/bindings-page.mjs"></script>';

function listing(directory) {
  const files = [];
  for (const entry of readdirSync(directory, {withFileTypes: true})) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) files.push(...listing(path)); else files.push(path);
  }
  return files.sort();
}

async function serve(corpusRoot) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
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
    const hit = /^\/(web|corpus)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'web' ? webRoot : corpusRoot);
    const file = hit && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {server, report, requests, port: server.address().port};
}

function inputs(khan, corpusRoot) {
  const generated = listing(join(webRoot, 'bindings/generated/scalar')).map(file => ({path: file.slice(khanRoot.length + 1), sha256: sha256(readFileSync(file))}));
  const index = JSON.parse(readFileSync(join(corpusRoot, 'index.json'), 'utf8'));
  return {
    compiler_sha256: sha256(readFileSync(khan)),
    generated_binding: generated,
    fixture_module_sha256: sha256(readFileSync(join(webRoot, 'bindings/fixtures/scalar.wasm'))),
    loader: {path: 'web/wasm-runtime.mjs', sha256: sha256(readFileSync(join(webRoot, 'wasm-runtime.mjs')))},
    scan: {path: 'web/wasm-binary.mjs', sha256: sha256(readFileSync(join(webRoot, 'wasm-binary.mjs')))},
    pins_sha256: sha256(readFileSync(join(webRoot, 'abi/wasm-profile-pins.json'))),
    corpus: {cases: index.cases.length, js_cases: index.cases.filter(item => item.engines.includes('js')).length, defect_classes: new Set(index.cases.filter(item => item.expect).map(item => item.defect)).size, index_sha256: sha256(readFileSync(join(corpusRoot, 'index.json')))},
  };
}

async function runEngine(engine, corpusRoot, recorded) {
  const receipt = {
    schema_version: 1, kind: 'khan-browser-bindings-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'The committed generated scalar JS binding (init single-flight, BigInt/boolean codecs, error table, reentrancy, disposal, unsafe subpath) and the release-artifact scan over the injected-defect corpus, executed in the engine. Scalar ABI only: strings, handles, resources, memory-growth views and async lifetimes are not covered.',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine), inputs: recorded,
  };
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const {server, report, requests, port} = await serve(corpusRoot);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`);
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolve => setTimeout(() => resolve({timeout: true}), 180000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag);
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr};
  const {report: page, page: pageInfo} = outcome.body;
  receipt.engine.user_agent = pageInfo.userAgent;
  receipt.page = pageInfo;
  receipt.counts = page.counts;
  receipt.rows = page.rows;
  receipt.failures = page.rows.filter(item => item.status !== 'passed');
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|corpus\/|report$|favicon\.ico$)/.test(entry));
  receipt.status = receipt.failures.length === 0 && receipt.unexpected_loopback_requests.length === 0 ? 'observed-all-passed' : 'observed-with-failures';
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
  {id: 'other-engine-versions-and-channels', reason: 'only the engine builds installed on this host were run'},
  {id: 'string-handle-resource-codecs', reason: 'the generated binding covers the scalar ABI only; UTF-8 spans, opaque handles, memory-growth views and async lifetimes have no generated binding yet'},
  {id: 'production-headers-and-csp', reason: 'a plain loopback origin served the page; no production header set or CSP was applied'},
  {id: 'wasm-shared-profile-scan', reason: 'the schema-8 shared profile has its own validator and is not part of the pinned release-scan catalog'},
];

async function main() {
  const khan = resolve(argument('--khan'));
  const out = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(out, {recursive: true});
  const work = mkdtempSync(join(tmpdir(), 'khan-bindings-'));
  try {
    const corpusRoot = join(work, 'corpus');
    const built = spawnSync(process.execPath, [join(webRoot, 'abi/release-mutants.mjs'), '--khan', khan, '--out', corpusRoot], {encoding: 'utf8', timeout: 600000});
    if (built.status !== 0) throw new Error(`corpus build failed: ${built.stderr}`);
    const recorded = inputs(khan, corpusRoot);
    for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
      const receipt = await runEngine(engine, corpusRoot, recorded);
      writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
      console.log(engine.id, receipt.status, receipt.counts ? `${receipt.counts.passed} passed ${receipt.counts.failed} failed` : receipt.reason);
    }
    const receipts = readdirSync(out).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
    writeFileSync(join(out, 'index.json'), `${JSON.stringify({
      schema_version: 1, kind: 'khan-browser-bindings-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations of the generated scalar binding and the release scan. No environment here is a support-ledger qualified state.',
      inputs: receipts[0]?.inputs,
      receipts: receipts.map(receipt => ({file: `${receipt.profile_id}.json`, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, counts: receipt.counts})),
      unmeasured_gates: [...receipts.filter(receipt => receipt.status === 'unmeasured').map(receipt => ({id: receipt.profile_id, kind: 'installed-but-not-runnable', reason: receipt.reason, missing_shared_libraries: receipt.engine.missing_shared_libraries})), ...UNMEASURED_GATES],
    }, null, 1)}\n`);
  } finally { rmSync(work, {recursive: true, force: true}); }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
