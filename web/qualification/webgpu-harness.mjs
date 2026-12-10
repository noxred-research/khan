import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';

/**
 * Shared real-browser WebGPU harness for the P010 runtime/layout/selection qualification runners. A page served from a
 * loopback server runs inside the engine and posts one JSON report back; the Node side adds engine, host, flags and the
 * input digests. Chromium-family engines run headed under xvfb with command-line WebGPU flags, so every receipt is
 * `experimental`; nothing here qualifies an adapter or a platform.
 */
export const khanRoot = resolve(fileURLToPath(new URL('.', import.meta.url)), '../..');
export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
export const argument = name => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : undefined; };
export const WEBGPU_FLAGS = ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--enable-features=Vulkan', '--use-angle=vulkan', '--disable-vulkan-surface', '--no-sandbox'];
const TYPES = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/wgsl', '.wasm': 'application/wasm'};

/** The Chromium-family engines of this host plus the labelled SwiftShader software-adapter fixture. */
export function webgpuEngines(only) {
  const all = engines();
  const chrome = all.find(candidate => candidate.id === 'system-chrome');
  const software = {...chrome, softwareRequested: true, id: 'system-chrome-sw-adapter', source: `${chrome.source}; --use-webgpu-adapter=swiftshader`,
    webgpuFlags: ['--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--use-webgpu-adapter=swiftshader', '--use-angle=swiftshader', '--enable-features=Vulkan', '--no-sandbox']};
  return [...all.filter(candidate => candidate.family === 'chromium'), software].filter(candidate => !only || candidate.id === only);
}

async function serve({page, scenarios, assets}) {
  let resolveReport;
  const report = new Promise(r => { resolveReport = r; });
  const requests = [];
  const PAGE = `<!doctype html><meta charset="utf-8"><title>khan webgpu</title><pre id="status">running</pre><script type="module" src="${page}"></script>`;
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
    if (request.url === '/scenarios.json') { response.writeHead(200, {...headers, 'content-type': 'application/json'}); response.end(scenarios); return; }
    const hit = /^\/(web|vm|asset)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const root = hit && (hit[1] === 'asset' ? assets : join(khanRoot, hit[1]));
    const file = hit && root && resolve(root, hit[2]);
    if (!file || !file.startsWith(`${root}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[extname(file)] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  return {server, report, requests, port: server.address().port};
}

/** One engine, one page; returns the receipt skeleton with `status`, `page` (the posted report) and `unexpected_loopback_requests`. */
export async function runEngine(engine, {kind, scope, page, scenarios, assets, inputs, timeoutMs = 20 * 60 * 1000}) {
  const receipt = {
    schema_version: 1, kind, profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false, scope,
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine), inputs,
  };
  if (!existsSync(engine.path)) return {...receipt, status: 'unmeasured', reason: 'executable not present on this host'};
  const {server, report, requests, port} = await serve({page, scenarios, assets});
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`, {headed: true, gpu: true, extra: engine.webgpuFlags ?? WEBGPU_FLAGS});
  const outcome = await Promise.race([report.then(body => ({body})), launched.exited.then(info => ({launchFailure: info})), new Promise(r => setTimeout(() => r({timeout: true}), timeoutMs))]);
  const stderr = launched.stderr();
  launched.stop(); server.closeAllConnections(); server.close();
  receipt.flags = launched.flags.map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<fresh private profile>' : flag);
  receipt.experimental = true; receipt.display = 'xvfb (headed)';
  if (!outcome.body?.ok) return {...receipt, status: 'unmeasured', reason: unmeasuredReason(outcome), stderr_tail: stderr, partial: outcome.body?.partial};
  receipt.engine.user_agent = outcome.body.page.userAgent;
  receipt.page = outcome.body.report;
  receipt.unexpected_loopback_requests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|vm\/|asset\/|scenarios\.json$|report$|favicon\.ico$)/.test(entry));
  return receipt;
}

export const UNMEASURED_GATES = [
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
  {id: 'non-nvidia-adapters', reason: 'only the adapter(s) of this host were observed; AMD, Intel, Apple and mobile adapters were not run'},
  {id: 'webgpu-in-firefox-and-webkitgtk', reason: 'the installed Firefox and WebKitGTK builds expose no navigator.gpu here and were not re-run for this family'},
  {id: 'software-adapters-other-than-swiftshader', reason: 'only a SwiftShader software adapter (system Chrome, explicitly requested) was run'},
  {id: 'cross-adapter-equivalence', reason: 'each adapter was compared with the host oracle only; no cross-adapter equivalence is claimed'},
];

/** Write `<profile>.json` receipts and an `index.json` next to them. */
export function writeReceipts(out, indexKind, receipts, extra = {}) {
  mkdirSync(out, {recursive: true});
  for (const receipt of receipts) writeFileSync(join(out, `${receipt.profile_id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
  const all = readdirSync(out).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => JSON.parse(readFileSync(join(out, file), 'utf8')));
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({
    schema_version: 1, kind: indexKind, qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations. Chromium-family runs used command-line WebGPU flags and are experimental; no environment here is a support-ledger qualified state.',
    ...extra,
    receipts: all.map(r => ({file: `${r.profile_id}.json`, profile_id: r.profile_id, status: r.status, engine: r.engine.version_output ?? r.engine.user_agent ?? r.engine.source, adapter_kind: r.adapter_kind, counts: r.counts})),
    unmeasured_gates: [...all.filter(r => r.status === 'unmeasured').map(r => ({id: r.profile_id, kind: 'installed-but-not-runnable', reason: r.reason})), ...UNMEASURED_GATES],
  }, null, 1)}\n`);
}
export {mkdtempSync, rmSync, tmpdir, join, resolve, writeFileSync, readFileSync, existsSync, mkdirSync};
