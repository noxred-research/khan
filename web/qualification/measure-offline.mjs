import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import http from 'node:http';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {launchEngine} from './engines.mjs';
import {buildRows, checkRows, offlineMeasurements, unmeasuredRows} from './measure-lib.mjs';
import {buildOfflineRelease, readDist} from '../web-dist-offline.mjs';

/**
 * Offline-deployment measurement (K028-AC02) of a real dist release. The release comes from web-dist-offline.mjs (the
 * adapter owned by the update/rollback lane) and runs through the existing offline-cache / offline-client /
 * offline-service-worker modules unmodified. The server counts every release-URL request that reaches it.
 * Release URLs are served identity-encoded: the offline cache verifies exact byte sizes and digests of what it stores.
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = join(here, '..');
const publicHeaders = {
  'x-khan-distribution': 'public', 'x-khan-offline': 'approved', 'cache-control': 'no-store',
  // Same policy as the offline fixture server, except frame-ancestors 'self' so the release entry can be framed by the control page.
  'content-security-policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'",
};
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const SOURCES = {'offline-cache.mjs': webRoot, 'offline-client.mjs': webRoot, 'offline-service-worker.mjs': webRoot, 'measure-offline-page.mjs': here, 'measure-lib.mjs': here};

async function serve(release) {
  const events = []; let refuse = false; let refusedHits = 0;
  let resolveReport; const report = new Promise(resolve => { resolveReport = resolve; });
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const send = (status, type, body, headers = publicHeaders) => { body = Buffer.from(body); response.writeHead(status, {...headers, 'content-type': type, 'content-length': body.length}); response.end(body); };
    if (request.method === 'POST' && url.pathname === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, {'cache-control': 'no-store'}); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (url.pathname === '/offline/') { send(200, 'text/html', '<!doctype html><meta charset="utf-8"><title>khan offline budgets</title><body><pre>measuring</pre><script type="module" src="/offline/measure-offline-page.mjs"></script>'); return; }
    const source = /^\/offline\/([a-z-]+\.mjs)$/.exec(url.pathname);
    if (source && SOURCES[source[1]]) { send(200, 'text/javascript', readFileSync(join(SOURCES[source[1]], source[1]))); return; }
    if (url.pathname === '/offline/descriptor') { send(200, 'application/json', JSON.stringify({manifestText: release.manifestText, approvalText: release.approvalText})); return; }
    if (url.pathname === '/offline/__control') {
      if (url.searchParams.has('refuse')) refuse = url.searchParams.get('refuse') === '1';
      if (url.searchParams.has('mark')) events.push({type: 'stage', name: url.searchParams.get('mark')});
      send(200, 'application/json', JSON.stringify({refuse, refused_hits: refusedHits}), {'cache-control': 'no-store'});
      return;
    }
    const asset = url.pathname.startsWith(release.manifest.base_path) ? release.files.get(url.pathname.slice(release.manifest.base_path.length)) : undefined;
    if (asset) {
      if (refuse) { refusedHits++; send(503, 'text/plain', 'release URLs refused: offline measurement'); return; }
      events.push({type: 'request', path: url.pathname.slice(release.manifest.base_path.length), sent: asset.bytes.length});
      send(200, asset.mediaType, asset.bytes);
      return;
    }
    send(404, 'text/plain', 'not found');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {server, report, events, port: server.address().port, close() { server.closeAllConnections(); server.close(); }};
}

/** Bytes the server sent between the first stage-start and the last stage-end markers: what staging transferred. */
export function stagedBytes(events) {
  const perStage = []; let current;
  for (const event of events) {
    if (event.type === 'stage' && event.name.startsWith('stage-start-')) current = {requests: 0, bytes: 0};
    else if (event.type === 'stage' && event.name.startsWith('stage-end-') && current) { perStage.push(current); current = undefined; }
    else if (event.type === 'request' && current) { current.requests++; current.bytes += event.sent; }
  }
  return perStage;
}

export async function runOfflineMeasure(engine, {distsRoot, budgets}) {
  let release;
  try { release = buildOfflineRelease(readDist(join(distsRoot, 'a')), {call: {name: 'add', args: ['40', '2']}}); }
  catch (error) { const reason = `web-dist offline adapter failed: ${error.message}`; return {summary: {status: 'unmeasured', reason, rows: unmeasuredRows(budgets, 'offline', reason)}, raw: {error: String(error.stack ?? error)}}; }
  const server = await serve(release);
  const launched = launchEngine(engine, `http://127.0.0.1:${server.port}/offline/`);
  const outcome = await Promise.race([
    server.report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolve => setTimeout(() => resolve({timeout: true}), 240000)),
  ]);
  const stderr = launched.stderr();
  launched.stop(); server.close();
  const inputs = {offline_release_manifest_sha256: release.offlineManifestSha256, release_id: release.releaseId, build_id: release.buildId, adapter: 'khan/web/web-dist-offline.mjs'};
  if (!outcome.body?.ok) {
    const detail = outcome.timeout ? 'no report within the deadline' : outcome.body ? `page error: ${outcome.body.error}` : `launch failure: ${JSON.stringify(outcome.launchFailure)}`;
    const reason = `offline measurement did not complete: ${detail}`;
    return {summary: {status: 'unmeasured', reason, ...inputs, stderr_tail: stderr, rows: unmeasuredRows(budgets, 'offline', reason)}, raw: {failure: detail}};
  }
  const body = outcome.body;
  const staged = stagedBytes(server.events);
  const measurements = offlineMeasurements(body, staged);
  const rows = buildRows(budgets, 'offline', measurements);
  const problems = checkRows(rows, budgets, 'offline');
  if (problems.length) throw new Error(`internal row inconsistency (offline): ${problems.join('; ')}`);
  const unavailable = body.offline?.unavailable;
  return {
    summary: {status: unavailable ? 'unmeasured' : 'measured', ...(unavailable ? {reason: unavailable} : {}), ...inputs, timer_resolution: body.timer_resolution, release: body.release,
      online_start_ms: body.online.summary, offline_start_ms: body.offline.summary, staging: body.staging && {first_register_ms: body.staging.first_register_ms, stage: body.staging.stage, storage_estimate: body.staging.storage_estimate},
      staged_transfer: staged, network_requests_to_release_urls_while_offline: body.offline.network_requests_to_release_urls, sw_controlled: body.offline.sw_controlled, rows},
    raw: {report: body, server_log: server.events},
  };
}
