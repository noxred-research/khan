import {createServer} from 'node:http';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

/**
 * Loopback fixture for the offline update/rollback qualification (run-offline.mjs). It serves the control page, the
 * service worker modules and every offline release of the plan from memory with public-distribution headers, and it
 * counts every request to `/offline/releases/`: served, refused by the network cut, faulted, or undeclared (a path the
 * release's offline manifest does not list). Switches live outside the service-worker scope (`/__ctl/`): `net` cuts the
 * network for release assets, `fault` makes one release misbehave (corrupt/missing/access/stall) and `sw` serves a changed
 * service-worker script. Nothing here reads the filesystem for a request path.
 */
const webRoot = fileURLToPath(new URL('..', import.meta.url));
const pageScript = fileURLToPath(new URL('./offline-page.mjs', import.meta.url));
export const BASE_PATH = '/offline/';
// Same policy as the synthetic offline fixture, except frame-ancestors 'self': the control page embeds each release in a same-origin iframe.
export const PUBLIC_HEADERS = Object.freeze({
  'x-khan-distribution': 'public', 'x-khan-offline': 'approved', 'cache-control': 'no-store',
  'content-security-policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'",
});
export const FAULT_KINDS = Object.freeze(['none', 'corrupt', 'missing', 'access', 'stall']);
const CONTROL_PAGE = '<!doctype html><html lang="en"><meta charset="utf-8"><title>Khan offline update qualification</title><body><h1>Public synthetic offline control</h1><pre id="status">running</pre><div id="frames"></div><script type="module" src="/offline/control.mjs"></script></body></html>';

export function createOfflineServer({releases, controlScript = pageScript}) {
  const byId = new Map([...releases.values()].map(release => [release.releaseId, release]));
  const state = {net: 'up', swVersion: 1, faults: new Map(), log: [], other: new Map()};
  const sockets = new Set();
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const counters = () => {
    const by = {};
    for (const entry of state.log) {
      const row = by[entry.release] ??= {served: 0, refused: 0, faulted: 0, undeclared: 0};
      if (!entry.declared) row.undeclared++;
      if (entry.outcome === 'served') row.served++;
      else if (entry.outcome === 'refused-net-cut') row.refused++;
      else if (entry.outcome.startsWith('fault-')) row.faulted++;
    }
    const sum = key => Object.values(by).reduce((total, row) => total + row[key], 0);
    return {net: state.net, total: state.log.length, served: sum('served'), refused: sum('refused'), faulted: sum('faulted'), undeclared: sum('undeclared'), other_requests: Object.fromEntries([...state.other.entries()].sort()), by_release: by};
  };
  const send = (response, status, body, mediaType, extra = {}) => {
    const bytes = Buffer.from(body);
    response.writeHead(status, {...PUBLIC_HEADERS, 'content-type': mediaType, 'content-length': bytes.length, ...extra});
    response.end(bytes);
  };
  function serveRelease(url, response) {
    const [, , , id, ...rest] = url.pathname.split('/');
    const path = rest.join('/');
    const release = byId.get(id);
    const file = release?.files.get(path);
    const entry = {release: id, path, declared: Boolean(file), outcome: 'served'};
    state.log.push(entry);
    if (state.net === 'cut') { entry.outcome = 'refused-net-cut'; send(response, 503, 'network cut by the qualification harness', 'text/plain'); return; }
    if (!file) { entry.outcome = 'undeclared-404'; send(response, 404, 'not found', 'text/plain'); return; }
    const fault = state.faults.get(id) ?? 'none';
    if (fault !== 'none' && file.mediaType === 'application/wasm') {
      entry.outcome = `fault-${fault}`;
      if (fault === 'missing') { send(response, 404, 'not found', 'text/plain'); return; }
      if (fault === 'access') { send(response, 200, file.bytes, file.mediaType, {'cf-access-authenticated-user-email': 'synthetic@example.invalid'}); return; }
      if (fault === 'corrupt') { const bytes = Buffer.from(file.bytes); bytes[bytes.length - 1] ^= 1; send(response, 200, bytes, file.mediaType); return; }
      // stall: declare the full body, send half of it, then never finish.
      response.writeHead(200, {...PUBLIC_HEADERS, 'content-type': file.mediaType, 'content-length': file.bytes.length});
      response.write(file.bytes.subarray(0, Math.floor(file.bytes.length / 2)));
      return;
    }
    send(response, 200, file.bytes, file.mediaType);
  }
  const server = createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    if (url.pathname.startsWith('/offline/releases/')) { if (request.method === 'GET') serveRelease(url, response); else send(response, 405, 'method not allowed', 'text/plain'); return; }
    if (!url.pathname.startsWith('/__ctl/')) state.other.set(`${request.method} ${url.pathname}`, (state.other.get(`${request.method} ${url.pathname}`) ?? 0) + 1);
    if (request.method === 'POST' && url.pathname === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, PUBLIC_HEADERS); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (url.pathname === '/__ctl/stats') { send(response, 200, JSON.stringify(counters()), 'application/json'); return; }
    if (request.method === 'POST' && url.pathname === '/__ctl/net') {
      const next = url.searchParams.get('state');
      if (next !== 'up' && next !== 'cut') { send(response, 400, 'state must be up or cut', 'text/plain'); return; }
      state.net = next; send(response, 200, JSON.stringify({net: state.net}), 'application/json'); return;
    }
    if (request.method === 'POST' && url.pathname === '/__ctl/fault') {
      const id = url.searchParams.get('release'); const kind = url.searchParams.get('kind');
      if (!byId.has(id) || !FAULT_KINDS.includes(kind)) { send(response, 400, 'unknown release or fault', 'text/plain'); return; }
      state.faults.set(id, kind); send(response, 200, JSON.stringify({release: id, fault: kind}), 'application/json'); return;
    }
    if (request.method === 'POST' && url.pathname === '/__ctl/sw') {
      state.swVersion = Number(url.searchParams.get('version')) === 2 ? 2 : 1;
      send(response, 200, JSON.stringify({sw_version: state.swVersion}), 'application/json'); return;
    }
    if (url.pathname === '/offline/') { send(response, 200, CONTROL_PAGE, 'text/html'); return; }
    // The same control page outside the service-worker scope: an uncontrolled document whose fetches reach the network directly (cross-instance cache races).
    if (url.pathname === '/direct/') { send(response, 200, CONTROL_PAGE, 'text/html'); return; }
    if (url.pathname === '/offline/control.mjs') { send(response, 200, readFileSync(controlScript), 'text/javascript'); return; }
    const module = /^\/offline\/(offline-(?:cache|client|service-worker)\.mjs)$/.exec(url.pathname);
    if (module) {
      let source = readFileSync(`${webRoot}/${module[1]}`, 'utf8');
      if (module[1] === 'offline-service-worker.mjs' && state.swVersion === 2) source += '\n// khan offline qualification: service-worker script update probe (v2)\n';
      send(response, 200, source, 'text/javascript'); return;
    }
    if (url.pathname === '/offline/plan') {
      const plan = Object.fromEntries([...releases.entries()].map(([name, release]) => [name, {
        release_id: release.releaseId, build_id: release.buildId, manifestText: release.manifestText, approvalText: release.approvalText,
        base_path: release.manifest.base_path, entry_path: release.manifest.base_path + release.manifest.entrypoint,
        asset_paths: release.manifest.assets.map(asset => asset.path), expected: release.call.expected,
        wasm_paths: release.manifest.assets.filter(asset => asset.media_type === 'application/wasm').map(asset => release.manifest.base_path + asset.path),
      }]));
      send(response, 200, JSON.stringify(plan), 'application/json'); return;
    }
    send(response, 404, 'not found', 'text/plain');
  });
  server.on('connection', socket => { sockets.add(socket); socket.on('close', () => sockets.delete(socket)); });
  return {
    server, report, state, counters,
    listen: () => new Promise(resolve => server.listen(0, '127.0.0.1', () => resolve(server.address().port))),
    close() { for (const socket of sockets) socket.destroy(); server.close(); },
  };
}
