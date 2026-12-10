#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';

/**
 * Replays the exact Wasm artifacts built by `conformance.py cts-wasm --keep-artifacts` in every installed browser engine (CPU
 * only: no WebGPU flags) through the production host, and writes the raw per-program stdout/trap observations. Judging happens in
 * `cts_wasm.py browser-merge`. An engine that cannot launch records `unmeasured` with the observed reason.
 * Usage: run-numeric-wasm.mjs --artifacts <dir with index.json> --out <new directory> [--only <engine id>] [--web-root <khan/web>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
const TYPES = {'.mjs': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm', '.html': 'text/html'};
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan numeric wasm</title><pre id="status">running</pre><script type="module" src="/page.mjs"></script>';

/** Receipt file names come from the engine id, which must be path-safe. */
export function receiptName(engineId) {
  if (typeof engineId !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(engineId) || engineId.includes('..')) throw new Error(`unsafe engine id for a file name: ${JSON.stringify(engineId)}`);
  return `${engineId}.wasm-browser.raw.json`;
}

/** Every program must name a module and manifest that exist, with a dense 0..n-1 index. */
export function validateIndex(index, exists) {
  if (!Array.isArray(index?.programs) || index.programs.length === 0) throw new Error('artifact index has no programs');
  index.programs.forEach((entry, position) => {
    if (entry.index !== position) throw new Error(`program ${position}: index ${entry.index} is not dense`);
    for (const key of ['module', 'manifest']) if (typeof entry[key] !== 'string' || !/^[A-Za-z0-9_.-]+$/.test(entry[key]) || !exists(entry[key])) throw new Error(`program ${position}: missing ${key}`);
  });
  return index;
}

async function runEngine(engine, artifacts, indexText, webRoot) {
  let resolveReport;
  const report = new Promise(resolveIt => { resolveReport = resolveIt; });
  const pageSource = readFileSync(join(here, 'numeric-wasm-page.mjs'));
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': TYPES['.html']}); response.end(PAGE); return; }
    if (request.url === '/page.mjs') { response.writeHead(200, {...headers, 'content-type': TYPES['.mjs']}); response.end(pageSource); return; }
    if (request.url === '/artifacts/index.json') { response.writeHead(200, {...headers, 'content-type': TYPES['.json']}); response.end(indexText); return; }
    const hit = /^\/(web|artifacts)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const base = hit && (hit[1] === 'web' ? webRoot : artifacts);
    const file = hit && resolve(base, hit[2]);
    if (!file || !file.startsWith(`${base}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(resolveIt => server.listen(0, '127.0.0.1', resolveIt));
  const launched = launchEngine(engine, `http://127.0.0.1:${server.address().port}/`);
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(resolveIt => setTimeout(() => resolveIt({timeout: true}), 300000))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  const base = {schema_version: 1, kind: 'khan-numeric-wasm-browser-raw', profile_id: engine.id, measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
    flags: launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag), qualification: 'not-qualified'};
  if (!outcome.body?.ok) return {...base, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr};
  return {...base, status: 'collected', engine: {...base.engine, user_agent: outcome.body.userAgent}, programs: outcome.body.programs};
}

async function main() {
  const artifacts = argument('--artifacts') && resolve(argument('--artifacts'));
  const out = argument('--out');
  if (!artifacts || !out) throw new Error('usage: run-numeric-wasm.mjs --artifacts <dir> --out <new directory> [--only <engine id>]');
  const outDir = resolve(out);
  if (existsSync(outDir) && readdirSync(outDir).length > 0) throw new Error(`refusing to write into non-empty ${outDir}`);
  const webRoot = resolve(argument('--web-root') ?? join(here, '..'));
  const indexText = readFileSync(join(artifacts, 'index.json'), 'utf8');
  validateIndex(JSON.parse(indexText), name => existsSync(join(artifacts, name)));
  const only = argument('--only');
  const selected = engines().filter(engine => !only || engine.id === only);
  if (selected.length === 0) throw new Error(`no engine matches --only ${only}`);
  mkdirSync(outDir, {recursive: true});
  for (const engine of selected) {
    const receipt = existsSync(engine.path) ? await runEngine(engine, artifacts, indexText, webRoot) : {schema_version: 1, kind: 'khan-numeric-wasm-browser-raw', profile_id: engine.id, status: 'unmeasured', reason: 'executable not present on this host'};
    writeFileSync(join(outDir, receiptName(engine.id)), `${JSON.stringify(receipt)}\n`, {flag: 'wx'});
    console.log(engine.id, receipt.status, receipt.reason ?? `${receipt.programs.length} programs`);
  }
  process.exit(0);
}
if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
