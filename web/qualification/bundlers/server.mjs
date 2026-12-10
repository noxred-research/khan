import {existsSync, readFileSync} from 'node:fs';
import http from 'node:http';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {walk} from './build-bundles.mjs';
import {RELOCATED_PATH, parseBundlerPath, relocatedRelative} from './scenario-catalog.mjs';
import {mutateFile, mutatedListing} from './server-mutations.mjs';

const here = fileURLToPath(new URL('.', import.meta.url));
const TYPES = {mjs: 'text/javascript', js: 'text/javascript', json: 'application/json', wasm: 'application/wasm', html: 'text/html', css: 'text/css'};
const PAGE = '<!doctype html><meta charset="utf-8"><title>khan bundler relocation</title><pre id="status">running</pre><script type="module" src="/__driver.mjs"></script>';
const SAFE = /^(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+$/;

/**
 * Loopback fixture server: the driver page, each bundler's output directory under /b/<bundler>/, on-the-fly mutated
 * views of the relocated dist under /m/<mutation>/b/<bundler>/..., a directory-listing endpoint and the report sink.
 * Every request is logged against the mark the page set before running the scenario, so the runner can judge what the
 * engine really requested independently of the page's own report.
 */
export async function createFixtureServer({outputs, isolated, config}) {
  let resolveReport;
  const report = new Promise(resolve => { resolveReport = resolve; });
  const log = [];
  let mark = 'boot';
  const manifests = Object.fromEntries(Object.entries(outputs).map(([name, out]) => [name, JSON.parse(readFileSync(join(out, RELOCATED_PATH, 'khan.web.json'), 'utf8'))]));
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const headers = {'cache-control': 'no-store'};
    if (isolated) Object.assign(headers, {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'});
    const send = (status, body, type) => {
      log.push({mark, method: request.method, path: url.pathname, status});
      response.writeHead(status, type ? {...headers, 'content-type': type} : headers);
      response.end(body);
    };
    if (request.method === 'POST' && url.pathname === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { send(204); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (url.pathname === '/') return send(200, PAGE, TYPES.html);
    if (url.pathname === '/__driver.mjs') return send(200, readFileSync(join(here, 'fixtures/driver.mjs')), TYPES.mjs);
    if (url.pathname === '/__config') return send(200, JSON.stringify(config), TYPES.json);
    if (url.pathname === '/__mark') { mark = url.searchParams.get('tag'); response.writeHead(204, headers); response.end(); return; }
    if (url.pathname === '/__listing') {
      const parsed = parseBundlerPath(url.searchParams.get('dir') ?? '');
      if (!parsed || !outputs[parsed.bundler] || parsed.rest !== `${RELOCATED_PATH}/`) return send(404);
      const root = join(outputs[parsed.bundler], RELOCATED_PATH);
      return send(200, JSON.stringify(mutatedListing(parsed.mutation, walk(root), manifests[parsed.bundler])), TYPES.json);
    }
    const parsed = parseBundlerPath(url.pathname);
    if (!parsed || !outputs[parsed.bundler] || !SAFE.test(parsed.rest)) return send(404);
    const out = resolve(outputs[parsed.bundler]);
    const file = resolve(out, parsed.rest);
    if (!file.startsWith(`${out}/`)) return send(404);
    const bytes = existsSync(file) ? readFileSync(file) : undefined;
    const relative = relocatedRelative(parsed.rest);
    if (relative !== undefined && parsed.mutation !== 'none') {
      const view = mutateFile(parsed.mutation, relative, bytes, manifests[parsed.bundler]);
      return send(view.status, view.body, view.type ?? TYPES[relative.split('.').pop()] ?? 'application/octet-stream');
    }
    if (!bytes) return send(404);
    return send(200, bytes, TYPES[file.split('.').pop()] ?? 'application/octet-stream');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {
    port: server.address().port, report, log,
    close() { server.closeAllConnections(); server.close(); },
  };
}

/** Group the request log by mark into {dist: [relative path...], other: [{path, status}...]} per bundler/scenario tag. */
export function groupObservations(log, bundlers) {
  const groups = new Map();
  for (const entry of log) {
    if (!groups.has(entry.mark)) groups.set(entry.mark, {dist: [], other: []});
    const group = groups.get(entry.mark);
    const parsed = parseBundlerPath(entry.path);
    const relative = parsed && bundlers.includes(parsed.bundler) ? relocatedRelative(parsed.rest) : undefined;
    if (relative !== undefined && entry.method === 'GET') group.dist.push(relative);
    else if (!entry.path.startsWith('/__mark')) group.other.push({path: entry.path, status: entry.status});
  }
  return groups;
}
