import http from 'node:http';
import {existsSync, readFileSync, readdirSync, statSync} from 'node:fs';
import {dirname, join, relative, resolve} from 'node:path';
import {brotliCompressSync, constants, gzipSync} from 'node:zlib';
import {fileURLToPath} from 'node:url';

/**
 * Loopback server of the budget/lifecycle measurement lane. It serves the real web-dists built by the production CLI
 * with Accept-Encoding negotiation (each file is precompressed once: gzip level 9, brotli quality 11) and COUNTS the body
 * bytes it actually sends per request, so first-view payload is observed on the wire side, per engine. Headers and TLS
 * are not counted (plain loopback http): numbers are response-body bytes only. Every response is `cache-control: no-store`
 * so the HTTP cache cannot make a cold load look warm.
 */
const here = dirname(fileURLToPath(import.meta.url));
const TYPES = {mjs: 'text/javascript', json: 'application/json', wasm: 'application/wasm', html: 'text/html'};
const HARNESS = new Set(['measure-page.mjs', 'measure-lib.mjs']);
const compressed = new Map();

/** gzip(9) and brotli(11) of one file, computed once per process. */
export function encodings(file) {
  let entry = compressed.get(file);
  if (!entry) {
    const identity = readFileSync(file);
    entry = {identity, gzip: gzipSync(identity, {level: 9}), br: brotliCompressSync(identity, {params: {[constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: identity.length}})};
    compressed.set(file, entry);
  }
  return entry;
}

/** The encoding the server picks for an Accept-Encoding header: br, else gzip, else identity (q=0 refuses a coding). */
export function negotiate(acceptEncoding) {
  const accepted = new Set();
  for (const part of String(acceptEncoding ?? '').split(',')) {
    const [token, ...parameters] = part.trim().toLowerCase().split(';');
    const quality = parameters.map(item => /^\s*q=([\d.]+)$/.exec(item)?.[1]).find(value => value !== undefined);
    if (token && !(quality !== undefined && Number(quality) === 0)) accepted.add(token.trim());
  }
  return accepted.has('br') ? 'br' : accepted.has('gzip') ? 'gzip' : 'identity';
}

/** Sizes of every file of one dist under identity, gzip(9) and brotli(11): the static "all files" payload. */
export function distSizes(distDirectory) {
  const files = [];
  const walk = directory => { for (const name of readdirSync(directory).sort()) { const path = join(directory, name); if (statSync(path).isDirectory()) walk(path); else files.push(path); } };
  walk(distDirectory);
  const rows = files.map(file => { const entry = encodings(file); return {path: relative(distDirectory, file), identity: entry.identity.length, gzip: entry.gzip.length, br: entry.br.length}; });
  return {files: rows.length, identity: rows.reduce((sum, row) => sum + row.identity, 0), gzip: rows.reduce((sum, row) => sum + row.gzip, 0), br: rows.reduce((sum, row) => sum + row.br, 0), rows};
}

/**
 * Start a server on 127.0.0.1:<ephemeral>. `distsRoot` holds one directory per dist name (`/dist/<name>/...`).
 * Returned `events` is the ordered log of `{type:'request', ...}` and `{type:'stage', name, ...}` entries; `sampler` (settable)
 * is called at every stage marker and on the document request, and its result is stored in the log.
 */
export async function createMeasureServer({distsRoot, isolated = false, extraRoutes} = {}) {
  const events = [];
  let resolveReport; const report = new Promise(resolve => { resolveReport = resolve; });
  const handle = {sampler: () => undefined, events, report};
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    if (isolated) Object.assign(headers, {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'});
    const url = new URL(request.url, 'http://127.0.0.1');
    const send = (status, type, body, extra = {}) => { response.writeHead(status, {...headers, ...(type ? {'content-type': type} : {}), 'content-length': body.length, ...extra}); response.end(body); };
    if (request.method === 'POST' && url.pathname === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (url.pathname === '/') {
      events.push({type: 'stage', name: 'before-page-load', sample: handle.sampler()});
      send(200, TYPES.html, Buffer.from('<!doctype html><meta charset="utf-8"><title>khan budgets</title><pre id="status">measuring</pre><script type="module" src="/web/qualification/measure-page.mjs"></script>'));
      return;
    }
    if (url.pathname === '/blank') { send(200, TYPES.html, Buffer.from('<!doctype html><meta charset="utf-8"><title>khan blank</title><p>second tab</p>')); return; }
    if (url.pathname === '/stage') {
      const name = url.searchParams.get('name');
      events.push({type: 'stage', name, sample: handle.sampler()});
      send(200, 'text/plain', Buffer.from('ok'));
      return;
    }
    const harness = /^\/web\/qualification\/([a-z-]+\.mjs)$/.exec(url.pathname);
    if (harness && HARNESS.has(harness[1])) { send(200, TYPES.mjs, readFileSync(join(here, harness[1]))); return; }
    const dist = /^\/dist\/([A-Za-z0-9_-]+)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(url.pathname);
    if (dist) {
      const root = resolve(distsRoot, dist[1]);
      const file = resolve(root, dist[2]);
      if (!file.startsWith(`${root}/`) || !existsSync(file)) { events.push({type: 'request', path: url.pathname, status: 404, sent: 0}); send(404, 'text/plain', Buffer.from('not found')); return; }
      const entry = encodings(file);
      const encoding = negotiate(request.headers['accept-encoding']);
      const body = encoding === 'identity' ? entry.identity : entry[encoding];
      events.push({type: 'request', path: url.pathname.slice('/dist/'.length), status: 200, encoding, accept_encoding: request.headers['accept-encoding'] ?? null, identity: entry.identity.length, sent: body.length});
      send(200, TYPES[file.split('.').pop()] ?? 'application/octet-stream', body, {...(encoding === 'identity' ? {} : {'content-encoding': encoding}), vary: 'accept-encoding'});
      return;
    }
    if (extraRoutes?.(request, response, url, {headers, send, events})) return;
    send(404, 'text/plain', Buffer.from('not found'));
  });
  await new Promise(resolveListen => server.listen(0, '127.0.0.1', resolveListen));
  return Object.assign(handle, {server, port: server.address().port, origin: `http://127.0.0.1:${server.address().port}`, close() { server.closeAllConnections(); server.close(); }});
}
