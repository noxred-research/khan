// Real headed Chrome driver for the P013-T04 web benchmark protocol (run under xvfb-run on a display-less host).
// Serves this repository's khan/ directory (served read-only) and the artifact directory from a loopback server, drives the page over
// CDP with a fresh private profile, and writes the raw rows the page streams. Nothing is measured here.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createWriteStream} from 'node:fs';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {extname, join, normalize, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';

const [artifacts, protocolPath, output, chrome, mode = 'run'] = process.argv.slice(2);
if (!artifacts || !protocolPath || !output || !chrome) throw new Error('usage: promotion-chrome.mjs <artifact-dir> <protocol.json> <new-raw.jsonl> <chrome> [probe]');
const khanRoot = resolve(fileURLToPath(new URL('../../', import.meta.url)));
const types = {'.mjs': 'text/javascript', '.html': 'text/html', '.json': 'application/json', '.wgsl': 'text/plain', '.wasm': 'application/wasm', '.css': 'text/css'};
const sleep = ms => new Promise(r => setTimeout(r, ms));

const server = createServer(async (request, response) => {
  try {
    const url = new URL(request.url, 'http://127.0.0.1');
    const path = decodeURIComponent(url.pathname);
    const [root, relative] = path.startsWith('/artifacts/') ? [resolve(artifacts), path.slice('/artifacts/'.length)] : [khanRoot, path.slice(1)];
    const file = resolve(root, normalize(relative));
    if (file !== root && !file.startsWith(root + '/')) { response.writeHead(403).end(); return; }
    const body = await readFile(file);
    response.writeHead(200, {'content-type': types[extname(file)] ?? 'application/octet-stream', 'cache-control': 'no-store'}).end(body);
  } catch { response.writeHead(404).end(); }
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const port = server.address().port;

const profile = await mkdtemp(join(tmpdir(), 'khan-webbench-chrome-'));
const flags = ['--no-first-run', '--no-default-browser-check', '--disable-background-networking', '--disable-component-update', '--disable-sync',
  '--disable-extensions', '--metrics-recording-only', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', `--user-data-dir=${profile}`,
  '--enable-unsafe-webgpu', '--ignore-gpu-blocklist', '--enable-features=Vulkan', '--use-angle=vulkan', '--disable-vulkan-surface', '--no-sandbox', 'about:blank'];
const child = spawn(chrome, flags, {stdio: ['ignore', 'ignore', 'pipe']});
let socket;
try {
  const endpoint = await new Promise((resolvePromise, reject) => {
    let text = '';
    child.stderr.on('data', chunk => { text = (text + chunk).slice(-16384); const m = text.match(/DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[\w-]+)/); if (m) resolvePromise(m[1]); });
    child.once('close', () => reject(new Error('Chrome exited before DevTools opened')));
    setTimeout(() => reject(new Error('Chrome startup timeout')), 30000);
  });
  socket = new WebSocket(endpoint);
  await new Promise((ok, fail) => { socket.addEventListener('open', ok, {once: true}); socket.addEventListener('error', () => fail(new Error('DevTools unavailable')), {once: true}); });
  let next = 1; const pending = new Map(); let closed = false;
  // A browser that disappears mid-run (killed or crashed) must end the run, not leave it waiting forever.
  socket.addEventListener('close', () => { closed = true; for (const p of pending.values()) p.reject(new Error(`${p.method}: DevTools connection closed`)); pending.clear(); });
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) { const p = pending.get(message.id); pending.delete(message.id); message.error ? p.reject(new Error(`${p.method}: ${message.error.message}`)) : p.resolve(message.result); }
  });
  const send = (method, params = {}, sessionId) => new Promise((ok, fail) => {
    const id = next++; pending.set(id, {resolve: ok, reject: fail, method});
    socket.send(JSON.stringify({id, method, params, ...(sessionId ? {sessionId} : {})}));
  });
  const version = await send('Browser.getVersion');
  const {targetId} = await send('Target.createTarget', {url: 'about:blank'});
  const {sessionId} = await send('Target.attachToTarget', {targetId, flatten: true});
  await send('Page.enable', {}, sessionId); await send('Runtime.enable', {}, sessionId);
  await send('Page.navigate', {url: `http://127.0.0.1:${port}/benchmarks/web/page.html`}, sessionId);
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true}, sessionId);
    if (result.exceptionDetails) throw new Error(`page exception: ${result.exceptionDetails.text} ${JSON.stringify(result.exceptionDetails.exception?.description ?? '')}`);
    return result.result.value;
  };
  for (let i = 0; i < 100 && await evaluate("document.documentElement.dataset.ready === '1'") !== true; i++) await sleep(100);
  const protocol = JSON.parse(await readFile(protocolPath, 'utf8')).environments.chrome;
  const stream = createWriteStream(output, {flags: 'wx'});
  let sequence = 0;
  const write = row => stream.write(JSON.stringify({sequence: sequence++, ...row}) + '\n');
  write({kind: 'browser', product: version.product, protocolVersion: version.protocolVersion, userAgent: version.userAgent, jsVersion: version.jsVersion, flags: flags.slice(0, -1), displayEnv: process.env.DISPLAY ?? null});
  await evaluate(`khanBench.start(${JSON.stringify(mode === 'probe' ? {...protocol, series: [], schedule: [], startup: {...protocol.startup, schedule: []}} : protocol)})`);
  let quiet = 0, failed = false;
  for (;;) {
    let drained;
    try { drained = await Promise.race([evaluate('khanBench.drain()'), sleep(120000).then(() => { throw new Error('page did not answer for 120 s'); })]); }
    catch (error) { write({kind: 'page-error', error: String(error.message ?? error), closed}); failed = true; break; }
    const {rows, done, error} = drained;
    for (const row of rows) write(row);
    if (error) { write({kind: 'page-error', error}); failed = true; }
    if (done) break;
    quiet = rows.length ? 0 : quiet + 1;
    if (quiet > 900) { write({kind: 'page-error', error: 'no rows for 900 s'}); failed = true; break; }
    await sleep(1000);
  }
  await new Promise(r => stream.end(r));
  console.log(JSON.stringify({rows: sequence, failed}));
  if (failed) process.exitCode = 3;
} finally {
  socket?.close(); if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
  server.close(); await rm(profile, {recursive: true, force: true, maxRetries: 3});
}
