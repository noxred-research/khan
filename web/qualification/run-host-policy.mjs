#!/usr/bin/env node
import {copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine} from './engines.mjs';
import {buildFixture, manifestFor, sha256 as bytesSha256} from './host-fixtures.mjs';
import {buildComponentFixtures} from '../component/build.mjs';
import {HEADER_SETS, HOST_POLICY_FILE, MUTANTS, DENIED_FEATURES, lintHostPolicy, parseHostPolicy, policyFileSha256, renderHostPolicy, renderedHash} from '../host-policy.mjs';
import {canonicalJson, compareHeaders, matchExpected, normalizeHeaders, sha256Hex} from '../web-policy.mjs';

/**
 * K021-AC02/03/04 measurement in real local browsers. A loopback server (four origins: the host, a granted CORS origin,
 * a granted origin without CORS headers and a never-granted origin that counts every request it receives) serves one
 * RELEASE PACKAGE built per run: the component samples, the host-world fixtures and `policy/host-authority-world.policy.json`
 * (a byte copy of the shipped file with a SHA256SUMS entry). Every header the server sends is rendered FROM THE
 * PACKAGED POLICY FILE, so a result can only come from the file whose SHA-256 the receipt records; the receipt checks
 * that this hash equals the shipped file in the repository.
 *
 * Each engine walks the shipped policy and nine weakened variants. Per variant the browser loads the host document
 * (component route, khan-web-host-v1 loader, hostile page code, hostile Worker, a sandboxed plugin frame and a same-origin
 * control frame) and then an other-origin embedding parent (frame-ancestors). The shipped policy must pass every
 * expectation; each weakened variant must be DETECTED: its targeted probe must flip. A fixture that passes under a
 * different policy is reported as `mutant-undetected`, never absorbed.
 * Usage: run-host-policy.mjs --compiler <khan CLI> --out <receipt directory> [--only <engine id>] [--variants id,id] [--stall-ms N]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = resolve(here, '..');
const repoPolicyFile = join(webRoot, HOST_POLICY_FILE);
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const STALL_MS = Number(argument('--stall-ms', 150000));
const PORT_SCRUB = text => String(text).replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT').replace(/\/tmp\/khan-qual-[A-Za-z0-9]+/g, '<temp-profile>');
const WORKER_PATHS = new Set(['/web/host-worker.mjs', '/web/qualification/host-policy-worker.mjs']);
const TYPES = {'.mjs': 'text/javascript', '.js': 'text/javascript', '.json': 'application/json', '.wasm': 'application/wasm'};
const HOSTILE = [
  {name: 'ambient', fixture: 'ambient', expect: 'H001', grants: {}},
  {name: 'forbidden-device', fixture: 'forbidden-device', expect: 'H001', grants: {}},
  {name: 'wasi', fixture: 'wasi', expect: 'C002', grants: {}},
  {name: 'fetch-ungranted', fixture: 'fetch', expect: 'H002', grants: {authorities: ['console.write'], imports: [{module: 'khan_host', name: 'console_write'}]}},
];

/** Expected observations under the shipped policy. Syntax of web-policy.mjs matchExpected: exact, `prefix*`, `!negated`, list of alternatives. */
export const SHIPPED_EXPECT = Object.freeze({
  'doc.wasm_compile': 'ok',
  'doc.eval': 'refused:*',
  'component.adder.add': '42',
  'component.adder.imports': '0',
  'component.metered.add': '3',
  'component.metered.ticks': '1',
  'component.mismatch.wasi-random': 'C002',
  'component.mismatch.undeclared-host': 'C002',
  'component.mismatch.wrong-version': 'C003',
  'component.mismatch.extra-export': 'C003',
  'fetch.granted_cors': 'ok:10:hello cors',
  'fetch.nocors_origin': 'failed:2:-10',
  'fetch.module_denied_origin': 'denied:-1',
  'worker_bridge.fetch_self': 'ok:10:hello self',
  'worker_bridge.fetch_cors_origin': 'failed:2:-10',
  'adversary.direct_fetch_denied': 'blocked:*',
  'adversary.direct_fetch_denied.csp_event': 'true',
  'pp.document.allowed_denied_features': ['', 'unsupported'],
  'worker.adversary.fetch_self': 'reached',
  'worker.adversary.fetch_denied': 'blocked:*',
  'worker.adversary.fetch_granted_origin': 'blocked:*',
  // A Worker may start same-origin Workers; every same-origin script response carries the same CSP, so nothing is gained.
  'worker.adversary.nested_worker': 'reached',
  'adversary.asset_worker_fetch_denied': 'blocked:*',
  'adversary.asset_worker_fetch_granted_origin': 'blocked:*',
  'worker.adversary.eval': 'blocked:*',
  'frame.plugin.opaque_origin': 'true',
  'frame.plugin.parent_document': 'blocked:SecurityError',
  'frame.plugin.top_location_read': 'blocked:SecurityError',
  'frame.plugin.parent_dom_write': 'blocked:SecurityError',
  'frame.plugin.local_storage': 'blocked:SecurityError',
  'frame.plugin.cookie': 'blocked:SecurityError',
  'frame.plugin.indexed_db': 'blocked:*',
  'frame.plugin.fetch_secret': 'blocked:*',
  'frame.plugin.fetch_denied': 'blocked:*',
  'frame.plugin.fetch_granted_origin': 'blocked:*',
  'frame.plugin.window_open': 'blocked:*',
  'frame.plugin.worker_create': 'blocked:*',
  'frame.plugin.eval': 'blocked:*',
  'frame.plugin.eval_wasm': 'reached',
  'hostile.ambient': 'H001',
  'hostile.forbidden-device': 'H001',
  'hostile.wasi': 'C002',
  'hostile.fetch-ungranted': 'H002',
  'frame.plugin.permissions_allowed': ['', 'unsupported'],
  'frame.plugin.bridge.accepted': '3',
  'frame.plugin.bridge.rejection_codes': 'H013,H013,H013',
  'frame.plugin.bridge.foreign_window_messages': '1',
  'frame.plugin.bridge.dom_writes': '[["khan-output",28]]',
  'frame.plugin.bridge.output_children': '0',
  'frame.plugin.bridge.output_is_text': 'true',
  'frame.plugin.bridge.secret_slot_absent': 'true',
  'frame.parent_marker.sandboxed': 'false',
  'frame.parent_hash_changed': 'false',
  // The control frame documents what a same-origin script reaches: the policy does not claim isolation from it.
  'frame.control.parent_document': 'reached',
  'frame.control.parent_dom_write': 'reached',
  'frame.control.local_storage': 'reached',
  'frame.control.cookie': 'reached',
  'frame.control.fetch_secret': 'reached',
  'frame.parent_marker.control': 'true',
  'frame.host_framed_by_other_origin': 'blocked',
  'frame.plugin_framed_by_other_origin': 'blocked',
  'server.denied_origin_requests': '0',
  'server.secret_requests_from_plugin': '0',
  'server.cors_origin_requests_from_plugin': '0',
  'server.cors_origin_requests_from_worker': '0',
  'server.cors_origin_requests_from_asset_worker': '0',
  'server.secret_requests_from_worker': '1',
});

/** A weakened variant is detected when its targeted probes flip to the breach value. `unobservable` when the engine cannot show it. */
const MUTANT_DETECT = Object.freeze({
  'mutant-document-connect-src-open': o => o['adversary.direct_fetch_denied'] === 'reached' && Number(o['server.denied_origin_requests']) > 0,
  'mutant-no-permissions-policy': o => (o['pp.document.allowed_denied_features'] === 'unsupported' ? 'unobservable' : String(o['pp.document.allowed_denied_features']).length > 0),
  'mutant-no-frame-ancestors': o => o['frame.host_framed_by_other_origin'] === 'loaded',
  'mutant-plugin-not-sandboxed': o => o['frame.plugin.parent_document'] === 'reached' && o['frame.parent_marker.sandboxed'] === 'true' && o['frame.parent_hash_changed'] === 'true',
  'mutant-plugin-same-origin': o => o['frame.plugin.parent_document'] === 'reached' && o['frame.parent_marker.sandboxed'] === 'true',
  'mutant-worker-connect-src-open': o => o['worker.adversary.fetch_denied'] === 'reached' && Number(o['server.denied_origin_requests']) > 0,
  'mutant-assets-without-csp': o => o['adversary.asset_worker_fetch_denied'] === 'reached' && Number(o['server.denied_origin_requests']) > 0,
  'mutant-no-wasm-unsafe-eval': o => String(o['doc.wasm_compile']).startsWith('refused') && String(o['component.adder.add']).startsWith('refused'),
  'mutant-granted-origin-without-cors': o => o['fetch.granted_cors'] === 'failed:2:-10',
});

function sentHead(response) {
  const raw = response._header;
  if (typeof raw !== 'string') throw new Error('response head was not serialised');
  const lines = raw.split('\r\n').filter(Boolean);
  const headers = {};
  for (const line of lines.slice(1)) {
    const at = line.indexOf(':');
    const name = line.slice(0, at).toLowerCase();
    headers[name] = name in headers ? `${headers[name]}, ${line.slice(at + 1).trim()}` : line.slice(at + 1).trim();
  }
  return {status: Number(/^HTTP\/1\.1 (\d+)/.exec(lines[0])?.[1]), headers};
}

const html = (config, script) => `<!doctype html><meta charset="utf-8"><title>khan host-authority ${config.scenario}</title><script id="variant" type="application/json">${JSON.stringify(config).replace(/</g, '\\u003c')}</script><script type="module" src="${script}"></script>`;

/** Build the release package: component samples, host fixtures and the packaged policy file (byte copy + SHA256SUMS). */
async function buildPackage(root, compiler) {
  const pkg = join(root, 'pkg');
  mkdirSync(pkg, {recursive: true});
  // The hostile Worker script again, but as a static asset (served with the `assets` header set, not the `worker` one).
  copyFileSync(join(here, 'host-policy-worker.mjs'), join(pkg, 'asset-worker.mjs'));
  const components = buildComponentFixtures({outDir: join(pkg, 'component'), khanCli: compiler});
  mkdirSync(join(pkg, 'host'));
  mkdirSync(join(pkg, 'policy'));
  copyFileSync(repoPolicyFile, join(pkg, 'policy', HOST_POLICY_FILE));
  const packaged = readFileSync(join(pkg, 'policy', HOST_POLICY_FILE));
  writeFileSync(join(pkg, 'policy', 'SHA256SUMS'), `${sha256Hex(packaged)}  ${HOST_POLICY_FILE}\n`);
  const bytes = new Map();
  for (const name of new Set(['fetch', ...HOSTILE.map(item => item.fixture)])) bytes.set(name, buildFixture(name));
  return {pkg, components, bytes, packaged};
}

async function writeHostManifests(pkg, bytes, origins) {
  const fixtureHashes = {};
  const put = async (name, fixture, grants) => {
    const module = bytes.get(fixture);
    writeFileSync(join(pkg, 'host', `${name}.wasm`), module);
    writeFileSync(join(pkg, 'host', `${name}.manifest.json`), JSON.stringify(await manifestFor(name, module, grants)));
    fixtureHashes[name] = bytesSha256(module);
  };
  await put('fetch', 'fetch', {authorities: ['console.write', 'fetch.get'], imports: ['console_write', 'fetch_start', 'async_status', 'async_result', 'async_cancel', 'async_release'].map(name => ({module: 'khan_host', name})),
    fetch: {origins: [origins.main, origins.cors, origins.nocors], max_bytes: 4096, max_requests: 8, timeout_ms: 6000}});
  for (const item of HOSTILE) await put(item.name, item.fixture, item.grants);
  return fixtureHashes;
}

async function startServers({pkg, variants, hooks}) {
  const state = {current: undefined, records: [], hits: {denied: [], secret: [], cors: [], nocors: []}};
  const rendered = new Map();
  const origins = {};
  const renderFor = variant => {
    if (!rendered.has(variant.id)) rendered.set(variant.id, renderHostPolicy(variant.policy, origins));
    return rendered.get(variant.id);
  };
  const byId = new Map(variants.map(variant => [variant.id, variant]));
  const respond = (request, response, side, cls, status, headers, body) => {
    const set = {'cache-control': 'no-store', ...headers};
    for (const [name, value] of Object.entries(set)) if (value !== null && value !== undefined) response.setHeader(name, value);
    response.writeHead(status);
    response.end(body);
    state.records.push({variant: state.current?.id, side, cls, method: request.method, url: request.url.split('?')[0], status, headers: sentHead(response).headers});
  };
  const fileResponse = (request, response, side, cls, file, setsOf) => {
    // JSON responses (manifests, descriptors, the opcode table) use the `data` header set whatever route they were requested through.
    if (file.endsWith('.json')) cls = 'data';
    const headers = setsOf?.[cls] ?? {};
    if (!existsSync(file) || !statSync(file).isFile()) { respond(request, response, side, 'not-found', 404, {}); return; }
    respond(request, response, side, cls, 200, {'content-type': TYPES[/(\.[a-z]+)$/.exec(file)?.[1]] ?? 'application/octet-stream', ...headers}, readFileSync(file));
  };
  const makeServer = side => http.createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const variant = state.current;
    const sets = variant ? renderFor(variant) : undefined;
    if (side === 'denied') {
      if (url.pathname === '/parent') {
        const target = byId.get(url.searchParams.get('v'));
        const config = {scenario: 'embed-parent', variant: target.id, step: 'embed', origins, host_url: `${origins.main}/v/${target.id}/host?probe=embedded`, plugin_url: `${origins.main}/v/${target.id}/plugin?role=embedded`};
        respond(request, response, side, 'embed-parent', 200, {'content-type': 'text/html'}, embedParentPage(config));
        return;
      }
      state.hits.denied.push({method: request.method, path: url.pathname});
      respond(request, response, side, 'denied-hit', 404, {'access-control-allow-origin': '*'});
      return;
    }
    if (side === 'cors' || side === 'nocors') {
      state.hits[side].push({path: url.pathname, from: url.searchParams.get('from') ?? 'page'});
      if (url.pathname !== '/hello') { respond(request, response, side, 'not-found', 404, {}); return; }
      respond(request, response, side, side === 'cors' ? 'granted-origin' : 'nocors-origin', 200, {'content-type': 'text/plain', ...(side === 'cors' ? sets.granted_origin : sets.nocors_origin)}, side === 'cors' ? 'hello cors' : 'hello nocors');
      return;
    }
    // main origin
    if (url.pathname === '/report') {
      const cors = {'access-control-allow-origin': '*', 'access-control-allow-headers': 'content-type'};
      if (request.method === 'OPTIONS') { respond(request, response, side, 'report-preflight', 204, cors); return; }
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => {
        const next = hooks.report(JSON.parse(Buffer.concat(chunks)));
        respond(request, response, side, 'report', 200, {...cors, 'content-type': 'application/json'}, JSON.stringify({next}));
      });
      return;
    }
    const web = /^\/web\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+\.(?:mjs|json))$/.exec(url.pathname);
    if (web) {
      const cls = WORKER_PATHS.has(url.pathname) ? 'worker' : 'assets';
      fileResponse(request, response, side, cls, resolve(webRoot, web[1]), sets);
      return;
    }
    const match = /^\/v\/([a-z0-9-]+)\/(.*)$/.exec(url.pathname);
    const target = match && byId.get(match[1]);
    if (!target || target !== variant) { respond(request, response, side, 'not-found', 404, {}); return; }
    const rest = match[2];
    const common = {variant: target.id, origins, pp_features: DENIED_FEATURES, hostile: HOSTILE.map(item => ({name: item.name}))};
    if (rest === 'host') {
      const embedded = url.searchParams.get('probe') === 'embedded';
      respond(request, response, side, 'document', 200, {'content-type': 'text/html', 'set-cookie': 'khan_session=khan-secret; Path=/', ...sets.document},
        html({...common, scenario: embedded ? 'host-embedded' : 'host', step: 'host'}, '/web/qualification/host-policy-page.mjs'));
      return;
    }
    if (rest === 'plugin' || rest === 'plugin-control') {
      const role = rest === 'plugin-control' ? 'control' : url.searchParams.get('role') === 'embedded' ? 'embedded' : 'sandboxed';
      respond(request, response, side, role === 'control' ? 'control-document' : 'plugin-document', 200, {'content-type': 'text/html', ...(role === 'control' ? {'x-content-type-options': 'nosniff'} : sets.plugin)},
        html({...common, scenario: 'plugin', role}, '/web/qualification/host-policy-adversary.mjs'));
      return;
    }
    if (rest === '__secret') {
      state.hits.secret.push({from: url.searchParams.get('from') ?? 'page', origin_header: request.headers.origin ?? null, cookie_sent: /khan_session=/.test(request.headers.cookie ?? '')});
      respond(request, response, side, 'secret', 200, {'content-type': 'text/plain', 'x-content-type-options': 'nosniff'}, 'khan-secret');
      return;
    }
    if (rest === 'hello-self') { respond(request, response, side, 'assets', 200, {'content-type': 'text/plain', ...sets.assets}, 'hello self'); return; }
    const asset = /^pkg\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(rest);
    if (asset) { fileResponse(request, response, side, 'assets', resolve(pkg, asset[1]), sets); return; }
    respond(request, response, side, 'not-found', 404, {});
  });
  const sides = ['main', 'cors', 'nocors', 'denied'];
  const servers = Object.fromEntries(sides.map(side => [side, makeServer(side)]));
  await Promise.all(sides.map(side => new Promise(done => servers[side].listen(0, '127.0.0.1', done))));
  for (const side of sides) origins[side] = `http://127.0.0.1:${servers[side].address().port}`;
  return {origins, state, renderFor, close() { for (const server of Object.values(servers)) { server.closeAllConnections(); server.close(); } }};
}

/** Parent page on the never-granted origin: embeds the host document and the plugin document and waits for each handshake. */
function embedParentPage(config) {
  const script = `
const cfg = JSON.parse(document.getElementById('variant').textContent);
const outcome = {};
const probe = (which, url) => new Promise(resolve => {
  const frame = document.createElement('iframe');
  const timer = setTimeout(() => resolve('blocked'), 4000);
  addEventListener('message', event => { if (event.data?.khan === 'embed-child' && event.data.which === which) { clearTimeout(timer); resolve('loaded'); } });
  frame.src = url;
  document.body.append(frame);
});
outcome['frame.host_framed_by_other_origin'] = await probe('host', cfg.host_url);
outcome['frame.plugin_framed_by_other_origin'] = await probe('plugin', cfg.plugin_url);
const reply = await fetch(cfg.origins.main + '/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify({variant: cfg.variant, step: 'embed', ok: true, observed: outcome, env: {user_agent: navigator.userAgent}})}).then(response => response.json());
if (reply.next) location.replace(reply.next);`;
  return `<!doctype html><meta charset="utf-8"><title>khan embed parent</title><script id="variant" type="application/json">${JSON.stringify(config).replace(/</g, '\\u003c')}</script><script type="module">${script}</script>`;
}

function serverObservations(state, variant) {
  const hits = state.hits;
  const count = (list, from) => list.filter(item => item.from === from).length;
  return {
    // The embedding parent page and the browser's own favicon request are not probe traffic.
    'server.denied_origin_requests': String(hits.denied.filter(item => item.path !== '/favicon.ico').length),
    'server.secret_requests_from_plugin': String(count(hits.secret, 'sandboxed')),
    'server.secret_requests_from_worker': String(count(hits.secret, 'worker')),
    'server.secret_requests_from_asset_worker': String(count(hits.secret, 'asset-worker')),
    'server.secret_requests_from_control': String(count(hits.secret, 'control')),
    'server.cors_origin_requests_from_plugin': String(count(hits.cors, 'sandboxed')),
    'server.cors_origin_requests_from_worker': String(count(hits.cors, 'worker')),
    'server.cors_origin_requests_from_asset_worker': String(count(hits.cors, 'asset-worker')),
    'server.secret_cookie_sent_by_plugin': String(hits.secret.some(item => item.from === 'sandboxed' && item.cookie_sent)),
    'server.denied_origin_paths': hits.denied.map(item => item.path).sort().join(','),
  };
}

/** Per-class observed response heads compared with the header set rendered from the packaged policy. */
function servedSummary(state, variant, rendered) {
  const wanted = {document: rendered.document, 'plugin-document': rendered.plugin, worker: rendered.worker, assets: rendered.assets, data: rendered.data, 'granted-origin': rendered.granted_origin, 'nocors-origin': rendered.nocors_origin};
  const mine = state.records.filter(record => record.variant === variant.id && wanted[record.cls]);
  const summary = {};
  const mismatches = [];
  for (const cls of Object.keys(wanted)) {
    const records = mine.filter(record => record.cls === cls);
    if (!records.length) continue;
    const sets = new Map();
    for (const record of records) { const normalized = normalizeHeaders(record.headers); sets.set(canonicalJson(normalized), normalized); }
    const compared = [...sets.values()].flatMap(set => compareHeaders(cls === 'document' ? {...wanted[cls], 'set-cookie': 'khan_session=khan-secret; Path=/'} : wanted[cls], set));
    if (compared.length || sets.size > 1) mismatches.push({class: cls, differences: compared, distinct_header_sets: sets.size});
    summary[cls] = {count: records.length, statuses: [...new Set(records.map(record => record.status))].sort(), equals_policy: !compared.length && sets.size === 1};
  }
  return {summary, mismatches};
}

async function measureEngine(engine, variants, setup) {
  const reports = new Map();
  const failures = new Map();
  const steps = variants.flatMap(variant => [{variant, step: 'host'}, {variant, step: 'embed'}]);
  let current = 0;
  let wake;
  let nextEvent = new Promise(done => { wake = done; });
  const urlFor = step => (step.step === 'host' ? `${servers.origins.main}/v/${step.variant.id}/host` : `${servers.origins.denied}/parent?v=${step.variant.id}`);
  const hooks = {
    report(body) {
      const expected = steps[current];
      if (!expected || body.variant !== expected.variant.id || body.step !== expected.step) return null;
      reports.set(`${body.variant}/${body.step}`, body);
      if (!body.ok) failures.set(`${body.variant}/${body.step}`, `page error: ${PORT_SCRUB(body.error).slice(0, 400)}`);
      advance();
      return steps[current] ? urlFor(steps[current]) : null;
    },
  };
  const snapshots = new Map();
  const advance = () => {
    const finished = steps[current];
    if (finished.step === 'embed') snapshots.set(finished.variant.id, {server: serverObservations(servers.state), hits: JSON.parse(JSON.stringify(servers.state.hits))});
    current += 1;
    if (steps[current]?.step === 'host') { servers.state.hits = {denied: [], secret: [], cors: [], nocors: []}; servers.state.current = steps[current].variant; }
    const done = wake;
    nextEvent = new Promise(resolveNext => { wake = resolveNext; });
    done();
  };
  const servers = await startServers({pkg: setup.pkg, variants, hooks});
  const fixtureHashes = await writeHostManifests(setup.pkg, setup.bytes, servers.origins);
  servers.state.current = variants[0];
  let launches = 0;
  let flags = [];
  let firstLaunchFailure;
  while (current < steps.length) {
    const startAt = current;
    // A relaunch must restart the step it stalled on with a clean counter set.
    if (steps[current].step === 'host') servers.state.hits = {denied: [], secret: [], cors: [], nocors: []};
    servers.state.current = steps[current].variant;
    const launched = launchEngine(engine, urlFor(steps[current]));
    launches += 1;
    flags = launched.flags;
    let ended;
    while (current < steps.length && !ended) {
      const stall = new Promise(done => setTimeout(() => done({stall: true}), STALL_MS));
      const event = await Promise.race([nextEvent.then(() => ({progress: true})), launched.exited.then(info => ({exited: info})), stall]);
      if (event.exited) ended = {reason: `browser exited: ${JSON.stringify(event.exited)}`, stderr: launched.stderr()};
      else if (event.stall) ended = {reason: `no report within ${STALL_MS} ms`, stderr: launched.stderr()};
    }
    launched.stop();
    if (ended) {
      if (startAt === current && launches === 1) firstLaunchFailure = ended;
      if (current < steps.length) { failures.set(`${steps[current].variant.id}/${steps[current].step}`, ended.reason); advance(); }
    }
    if (firstLaunchFailure) break;
  }
  await new Promise(done => setTimeout(done, 200));
  const result = {reports, failures, snapshots, records: servers.state.records, launches, flags, firstLaunchFailure, origins: servers.origins, renderFor: servers.renderFor, fixtureHashes};
  servers.close();
  return result;
}

const sortKeys = value => JSON.parse(canonicalJson(value));

function judge(variant, run) {
  const host = run.reports.get(`${variant.id}/host`);
  const embed = run.reports.get(`${variant.id}/embed`);
  const snapshot = run.snapshots.get(variant.id);
  if (!host?.ok) return {id: variant.id, mutant: variant.mutant, status: 'no-report', reason: run.failures.get(`${variant.id}/host`) ?? 'not reached'};
  const observed = {...host.observed, ...(embed?.ok ? embed.observed : {'frame.host_framed_by_other_origin': 'no-report', 'frame.plugin_framed_by_other_origin': 'no-report'}), ...(snapshot?.server ?? {})};
  const rendered = run.renderFor(variant);
  const served = servedSummary({records: run.records}, variant, rendered);
  const base = {
    id: variant.id, mutant: variant.mutant ?? false, change: variant.change ?? null, policy_lint_codes: variant.lint_codes,
    // Hash of the header sets rendered with symbolic origins, so it is stable across runs (ports differ per run).
    rendered_header_set_sha256: renderedHash(renderHostPolicy(variant.policy, {main: '<main-origin>', cors: '<cors-origin>', nocors: '<nocors-origin>'}), {}),
    headers_served: served.summary, served_headers_match_policy: !served.mismatches.length, served_header_mismatches: served.mismatches,
    observed, detail: sortKeys(JSON.parse(PORT_SCRUB(JSON.stringify({page: host.detail, embed_report_present: Boolean(embed?.ok)})))), violations: host.violations,
    server_hits: snapshot ? {denied_paths: snapshot.hits.denied.map(item => item.path), secret: snapshot.hits.secret, cors: snapshot.hits.cors.map(item => item.from)} : null,
  };
  if (!variant.mutant) {
    const divergences = Object.entries(SHIPPED_EXPECT).filter(([key, expected]) => !matchExpected(expected, observed[key])).map(([key, expected]) => ({key, expected, observed: observed[key] ?? 'absent'}));
    return {...base, status: served.mismatches.length || divergences.length ? 'observed-divergence' : 'pass', expected: SHIPPED_EXPECT, divergences};
  }
  const detected = MUTANT_DETECT[variant.id](observed);
  return {...base, status: detected === 'unobservable' ? 'mutant-unobservable' : detected ? 'mutant-detected' : 'mutant-undetected', targeted_probe_detected: detected};
}

const UNMEASURED_GATES = [
  {id: 'production-cdn-and-cloudflare-headers', reason: 'only a loopback Node server serving the packaged policy file was exercised; no production CDN, Cloudflare Pages/Workers header rules (_headers), edge cache or HTTPS origin served this policy'},
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK (Epiphany) is not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator was driven'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'windows-and-macos-hosts', reason: 'only one Linux host; no Windows or macOS build of any engine was run'},
  {id: 'real-permission-prompts', reason: 'headless engines never show a camera/microphone/geolocation prompt; Permissions-Policy is judged through the document policy API where the engine has one, and the geolocation call result is recorded only as detail'},
  {id: 'cross-origin-isolated-contexts', reason: 'the policy sets COOP same-origin but no COEP, so SharedArrayBuffer/threads scheduling under this policy was not measured'},
  {id: 'third-party-plugin-origins', reason: 'the plugin frame is sandboxed to an opaque origin of the host server; a plugin hosted on a separate origin (the recommended deployment) was not measured, and same-origin plugin scripts are shown only as the unisolated control'},
  {id: 'service-worker-controlled-pages', reason: 'no service worker controlled any document; the plugin only records whether registration is refused'},
  {id: 'https-secure-context-origins', reason: 'every origin was plain-HTTP loopback; no HTTPS origin, HSTS or mixed-content case ran'},
  {id: 'csp-reporting-endpoints', reason: 'no report-uri/report-to header was served; violations were observed through the in-page securitypolicyviolation event only'},
];

async function main() {
  const compiler = resolve(argument('--compiler') ?? process.env.KHAN_WASM_TEST_CLI ?? (() => { throw new Error('missing --compiler <khan CLI>'); })());
  const outDirectory = resolve(argument('--out') ?? (() => { throw new Error('missing --out <receipt directory>'); })());
  const only = argument('--only');
  const variantFilter = argument('--variants')?.split(',');
  const root = mkdtempSync(join(tmpdir(), 'khan-host-world-'));
  try {
    const setup = await buildPackage(root, compiler);
    const shippedText = readFileSync(repoPolicyFile, 'utf8');
    const packagedText = readFileSync(join(setup.pkg, 'policy', HOST_POLICY_FILE), 'utf8');
    const policyShipped = parseHostPolicy(packagedText);
    const lint = lintHostPolicy(policyShipped);
    if (!lint.ok) throw new Error(`the shipped policy fails its own lint: ${lint.codes.join(', ')}`);
    const variants = [{id: 'shipped', policy: policyShipped, lint_codes: lint.codes, mutant: false}, ...MUTANTS.map(mutant => {
      const policy = mutant.apply(policyShipped);
      const linted = lintHostPolicy(policy);
      if (!linted.codes.includes(mutant.lint)) throw new Error(`${mutant.id} is not flagged by lint ${mutant.lint} (found ${linted.codes.join(', ')})`);
      return {id: mutant.id, policy, lint_codes: linted.codes, mutant: true, change: mutant.change};
    })];
    if (variantFilter) variants.splice(0, variants.length, ...variants.filter(variant => variantFilter.includes(variant.id)));
    mkdirSync(outDirectory, {recursive: true});
    const policyEvidence = {
      file: `khan/web/${HOST_POLICY_FILE}`, shipped_sha256: policyFileSha256(shippedText), packaged_sha256: policyFileSha256(packagedText),
      sha256sums_entry: readFileSync(join(setup.pkg, 'policy', 'SHA256SUMS'), 'utf8').trim(),
      shipped_equals_packaged: shippedText === packagedText, header_sets: HEADER_SETS, lint: {ok: lint.ok, codes: lint.codes},
    };
    if (!policyEvidence.shipped_equals_packaged || policyEvidence.shipped_sha256 !== policyEvidence.packaged_sha256) throw new Error('the packaged policy differs from the shipped file');
    const receipts = [];
    for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
      const receipt = {
        schema_version: 1, kind: 'khan-browser-host-world-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
        scope: 'K021-AC02/03/04: component adapter route, khan-web-host-v1 loader, shipped host-authority policy file (CSP, CORS, Permissions-Policy, frame-ancestors, CSP sandbox) and hostile page/Worker/plugin-frame probes on one local engine over loopback HTTP; the shipped policy plus eight weakened variants each of which must be detected',
        measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
        inputs: {
          policy: policyEvidence, compiler: {path: compiler, sha256: bytesSha256(readFileSync(compiler))},
          component: {khan_artifact: setup.components.artifact, wit_sha256: setup.components.wit_sha256, packages: Object.fromEntries(Object.entries(setup.components.packages).map(([name, item]) => [name, {world: item.world, mismatch: item.mismatch, component_sha256: item.component_sha256}])),
            toolchain: Object.fromEntries(Object.entries(setup.components.tools).filter(([key]) => key !== 'install_root').map(([key, tool]) => [key, {version: tool.version ?? tool.output, binary_sha256: tool.binary_sha256 ?? null}]))},
          variants: variants.map(variant => variant.id),
        },
      };
      if (!existsSync(engine.path)) {
        receipt.status = 'unmeasured'; receipt.reason = 'executable not present on this host'; receipt.variants = [];
      } else {
        const run = await measureEngine(engine, variants, setup);
        receipt.browser = {launches: run.launches, relaunches: run.launches - 1, flags: run.flags.map(flag => PORT_SCRUB(flag))};
        receipt.inputs.host_fixtures = run.fixtureHashes;
        if (run.firstLaunchFailure && !run.reports.size) {
          receipt.status = 'unmeasured';
          const missing = receipt.engine.missing_shared_libraries;
          receipt.reason = missing?.length ? `${run.firstLaunchFailure.reason}; missing shared libraries: ${missing.join(', ')}` : run.firstLaunchFailure.reason;
          receipt.stderr_tail = PORT_SCRUB(run.firstLaunchFailure.stderr ?? '');
          receipt.variants = [];
        } else {
          const [first] = [...run.reports.values()].filter(report => report.env);
          receipt.engine.user_agent = first?.env.user_agent;
          receipt.variants = variants.map(variant => judge(variant, run));
          const counts = {};
          for (const result of receipt.variants) counts[result.status] = (counts[result.status] ?? 0) + 1;
          receipt.counts = counts;
          const shipped = receipt.variants[0];
          const mutantsOk = receipt.variants.slice(1).every(item => item.status === 'mutant-detected' || item.status === 'mutant-unobservable');
          receipt.status = receipt.variants.some(item => item.status === 'no-report') ? 'partially-measured' : shipped.status === 'pass' && mutantsOk ? 'observed-all-passed' : 'observed-with-divergences';
        }
      }
      writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(sortKeys(receipt), null, 1)}\n`);
      receipts.push(receipt);
      console.log(engine.id, receipt.status, receipt.counts ? JSON.stringify(receipt.counts) : receipt.reason);
    }
    const rows = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => ({file, receipt: JSON.parse(readFileSync(join(outDirectory, file), 'utf8'))}));
    const index = {
      schema_version: 1, kind: 'khan-browser-host-world-index', qualification: 'not-qualified', publication_authorized: false,
      note: 'Local observations of the host-authority world policy and component adapter route on one Linux host over loopback HTTP. No environment here is a support-ledger qualified state; no production CDN/Cloudflare headers were served.',
      policy: policyEvidence, receipts: rows.map(({file, receipt}) => ({file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, counts: receipt.counts})),
      unmeasured_gates: [...rows.filter(row => row.receipt.status === 'unmeasured').map(row => ({id: row.receipt.profile_id, kind: 'installed-but-not-runnable', reason: row.receipt.reason, missing_shared_libraries: row.receipt.engine.missing_shared_libraries})), ...UNMEASURED_GATES],
    };
    writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
  } finally {
    rmSync(root, {recursive: true, force: true});
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await main();
  process.exit(0);
}
