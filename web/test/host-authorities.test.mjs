import {test, before, after} from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {execFileSync} from 'node:child_process';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {
  ADAPTER_KINDS, FORBIDDEN_IMPORTS, HostAuthorityError, IMPORT_REGISTRY, coarsenAdapterInfo, instantiateHostPackage,
  readModuleImports, validateAuthorityManifest, validateHostPackage,
} from '../host-authorities.mjs';
import {runInHostWorker} from '../host-bridge.mjs';
import {buildFixture, manifestFor} from '../qualification/host-fixtures.mjs';
import {compilerPath} from './support.mjs';

const cli = compilerPath();
const fixtures = new Map();
const fixture = name => { if (!fixtures.has(name)) fixtures.set(name, buildFixture(name)); return fixtures.get(name); };

// --- loopback origins: A is granted, B is never granted (its hit log proves default-deny reached no network) ---
const hits = {a: [], b: []};
let origins;
const servers = [];
const listen = (name, handler) => new Promise(resolve => {
  const server = http.createServer((request, response) => { hits[name].push(request.url); handler(request, response); });
  server.listen(0, '127.0.0.1', () => { servers.push(server); resolve(`http://127.0.0.1:${server.address().port}`); });
});
before(async () => {
  const b = await listen('b', (request, response) => { response.writeHead(200, {'access-control-allow-origin': '*'}); response.end('secret-b'); });
  const a = await listen('a', (request, response) => {
    if (request.url === '/hello') { response.writeHead(200); response.end('hello from a'); }
    else if (request.url === '/slow') { setTimeout(() => { response.writeHead(200); response.end('late'); }, 150); }
    else if (request.url === '/big') { response.writeHead(200); response.end('x'.repeat(2000)); }
    else if (request.url === '/missing') { response.writeHead(404); response.end('no'); }
    else if (request.url === '/redirect') { response.writeHead(302, {location: `${b}/stolen`}); response.end(); }
    else { response.writeHead(404); response.end(); }
  });
  origins = {a, b};
});
after(() => { for (const server of servers) { server.closeAllConnections(); server.close(); } });

const sink = () => {
  const lines = [];
  return {lines, console: text => lines.push(text)};
};
const FETCH_AUTHORITY = {authorities: ['console.write', 'fetch.get'],
  imports: ['console_write', 'fetch_start', 'async_status', 'async_result', 'async_cancel', 'async_release'].map(name => ({module: 'khan_host', name})),
};
const fetchManifest = async (bytes, overrides = {}) => await manifestFor('fetch', bytes, {...FETCH_AUTHORITY, fetch: {origins: [origins.a], max_bytes: 1000, max_requests: 4, timeout_ms: 1000}, ...overrides});
const code = async promiseOrFn => {
  try { await (typeof promiseOrFn === 'function' ? promiseOrFn() : promiseOrFn); } catch (error) { return error.code ?? error.message; }
  return 'no error';
};

async function runFetch(path, overrides, extra = {}) {
  const bytes = fixture('fetch');
  const out = sink();
  const host = await instantiateHostPackage(await fetchManifest(bytes, overrides), bytes, {console: out.console, fetch: globalThis.fetch, baseUrl: origins.a, ...extra});
  const summary = await host.run(path);
  host.dispose();
  return {summary, lines: out.lines, host};
}

test('async fetch is an explicit state machine: the request is awaited between steps and the realm stays responsive', async () => {
  let ticks = 0;
  const timer = setInterval(() => { ticks++; }, 5);
  try {
    const {summary, lines} = await runFetch(`${origins.a}/slow`);
    assert.deepEqual(lines, ['ok:4:late']);
    assert.ok(summary.waits >= 1, 'the module reported waiting');
    assert.ok(ticks >= 3, `event loop kept turning while the request was pending (${ticks} ticks)`);
    assert.equal(summary.fetch.started, 1);
  } finally {
    clearInterval(timer);
  }
  const {lines} = await runFetch(`${origins.a}/hello`);
  assert.deepEqual(lines, ['ok:12:hello from a']);
});

test('fetch authority is an exact-origin allowlist: other origins, schemes and redirects never reach the network', async () => {
  hits.b.length = 0;
  assert.deepEqual((await runFetch(`${origins.b}/secret`)).lines, ['denied:-1']);
  assert.deepEqual((await runFetch('file:///etc/passwd')).lines, ['denied:-1']);
  assert.deepEqual((await runFetch('https://user:pw@example.invalid/')).lines, ['denied:-1']);
  assert.deepEqual(hits.b, [], 'default-deny made no request to the ungranted origin');
  // A granted origin that redirects to an ungranted one fails closed (redirect: error), not follows.
  const redirected = await runFetch(`${origins.a}/redirect`);
  assert.match(redirected.lines[0], /^failed:2:-10$/);
  assert.deepEqual(hits.b, [], 'the redirect target was never contacted');
});

test('fetch authority bounds size, status, time, concurrency and request count, and supports cancel', async () => {
  assert.match((await runFetch(`${origins.a}/big`, {fetch: {origins: [origins.a], max_bytes: 100, max_requests: 4, timeout_ms: 1000}})).lines[0], /^failed:2:-12$/);
  assert.match((await runFetch(`${origins.a}/missing`)).lines[0], /^failed:2:-11$/);
  assert.match((await runFetch(`${origins.a}/slow`, {fetch: {origins: [origins.a], max_bytes: 100, max_requests: 4, timeout_ms: 20}})).lines[0], /^failed:2:-13$/);
  assert.deepEqual((await runFetch(`!${origins.a}/slow`)).lines, ['cancelled:3']);
  const bytes = fixture('fetch');
  const out = sink();
  const host = await instantiateHostPackage(await fetchManifest(bytes, {fetch: {origins: [origins.a], max_bytes: 100, max_requests: 1, timeout_ms: 1000}}), bytes, {console: out.console, fetch: globalThis.fetch});
  await host.run(`${origins.a}/hello`);
  await host.run(`${origins.a}/hello`);
  assert.deepEqual(out.lines, ['ok:12:hello from a', 'denied:-3'], 'the request budget is per instance');
});

test('a manifest without fetch authority cannot reach fetch: validation refuses the module and the link set lacks the function', async () => {
  const bytes = fixture('fetch');
  const none = await manifestFor('fetch', bytes, {authorities: ['console.write'], imports: [{module: 'khan_host', name: 'console_write'}]});
  assert.equal(await code(async () => validateHostPackage(none, bytes)), 'H002');
  const lying = await manifestFor('fetch', bytes, {authorities: ['console.write'], imports: FETCH_AUTHORITY.imports});
  assert.equal(await code(async () => validateHostPackage(lying, bytes)), 'H003', 'approving an import without its authority is refused');
  const utility = fixture('utility');
  const host = await instantiateHostPackage(await manifestFor('utility', utility, {authorities: ['console.write', 'clock.coarse', 'random.fill', 'storage.session'],
    imports: ['console_write', 'clock_coarse_ms', 'random_fill', 'storage_set', 'storage_get'].map(name => ({module: 'khan_host', name})),
    clock: {resolution_ms: 100}, random: {max_bytes: 64}, storage: {max_bytes: 100, max_keys: 2}}), utility, {console() {}, now: () => 1234567, random: bytes => bytes.fill(7)});
  assert.deepEqual([...host.imports].sort(), ['clock_coarse_ms', 'console_write', 'random_fill', 'storage_get', 'storage_set']);
  assert.ok(!host.imports.includes('fetch_start'), 'ungranted functions are not even created');
});

test('console, storage, randomness and timer authorities are bounded and the timer is coarse', async () => {
  const bytes = fixture('utility');
  const out = sink();
  const manifest = await manifestFor('utility', bytes, {authorities: ['console.write', 'clock.coarse', 'random.fill', 'storage.session'],
    imports: ['console_write', 'clock_coarse_ms', 'random_fill', 'storage_set', 'storage_get'].map(name => ({module: 'khan_host', name})),
    clock: {resolution_ms: 250}, random: {max_bytes: 64}, storage: {max_bytes: 100, max_keys: 2}});
  const host = await instantiateHostPackage(manifest, bytes, {console: out.console, now: () => 1_234_567.891, random: array => array.fill(9)});
  await host.run();
  assert.deepEqual(out.lines, ['clock=1234500 random=16 set=0 get=5 big=-3']);
  assert.equal(1234500 % 250, 0, 'timer value is a multiple of the declared resolution, never the raw clock');
  assert.equal(await code(async () => validateAuthorityManifest({...manifest, authorities: {...manifest.authorities, clock: {resolution_ms: 1}}})), 'M001', 'a timer finer than 100 ms cannot be declared');
});

test('adapter kind, coarse adapter info and compute are three separate authorities', async () => {
  const kindBytes = fixture('adapter-info');
  const info = coarsenAdapterInfo({isFallbackAdapter: false, vendor: 'nvidia', architecture: 'blackwell'});
  assert.deepEqual({...info}, {kind: 'hardware', vendor: 'nvidia', architecture: 'blackwell'});
  const gpuImports = names => names.map(name => ({module: 'khan_host', name}));
  const run = async (name, authorities, importNames, adapter) => {
    const bytes = fixture(name);
    const out = sink();
    const host = await instantiateHostPackage(await manifestFor(name, bytes, {target: 'webgpu', authorities: ['console.write', ...authorities], imports: gpuImports(['console_write', ...importNames])}), bytes, {console: out.console, gpu: {adapter, compute: true}});
    await host.run();
    return out.lines;
  };
  // Each authority alone returns exactly its own data.
  assert.deepEqual(await run('adapter-kind', ['webgpu.adapter-kind'], ['gpu_adapter_kind'], info), [`kind=${ADAPTER_KINDS.indexOf('hardware')} `]);
  assert.deepEqual(await run('adapter-vendor-only', ['webgpu.coarse-adapter-info'], ['gpu_coarse_vendor', 'gpu_coarse_architecture'], info), ['vendor=nvidia arch=blackwell']);
  assert.deepEqual(await run('adapter-compute', ['webgpu.compute'], ['gpu_compute_granted'], info), ['compute=1 ']);
  // Coarse info does not carry kind and kind does not carry vendor.
  assert.equal(await code(async () => validateHostPackage(await manifestFor('a', kindBytes, {target: 'webgpu', authorities: ['console.write', 'webgpu.adapter-kind'], imports: gpuImports(['console_write', 'gpu_adapter_kind', 'gpu_coarse_vendor', 'gpu_coarse_architecture'])}), kindBytes)), 'H003');
  // K021-AC05: a manifest granting only webgpu.compute cannot read adapter kind or coarse info.
  const both = fixture('adapter-compute-and-kind');
  const computeOnly = await manifestFor('b', both, {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: gpuImports(['console_write', 'gpu_compute_granted'])});
  assert.equal(await code(async () => validateHostPackage(computeOnly, both)), 'H002', 'unapproved adapter-kind import is refused');
  const approving = await manifestFor('b', both, {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: gpuImports(['console_write', 'gpu_compute_granted', 'gpu_adapter_kind'])});
  assert.equal(await code(async () => validateHostPackage(approving, both)), 'H003', 'approving it without the authority is refused');
  for (const name of ['gpu_adapter_kind', 'gpu_coarse_vendor', 'gpu_coarse_architecture']) {
    const host = await instantiateHostPackage(await manifestFor('c', fixture('adapter-compute'), {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: gpuImports(['console_write', 'gpu_compute_granted'])}), fixture('adapter-compute'), {console() {}, gpu: {adapter: info, compute: true}});
    assert.ok(!host.imports.includes(name), `${name} is absent from a compute-only link set`);
  }
  // cpu-only artifacts hold none of the three, in manifest or in imports.
  const cpu = await manifestFor('d', both, {authorities: ['console.write', 'webgpu.adapter-kind'], imports: gpuImports(['console_write'])});
  assert.equal(await code(async () => validateAuthorityManifest(cpu)), 'M010');
  const cpuImports = await manifestFor('d', both, {authorities: ['console.write'], imports: gpuImports(['console_write'])});
  assert.equal(await code(async () => validateHostPackage(cpuImports, both)), 'H002');
});

test('the host never reads GPUAdapterInfo.device/.description or forwards extra fields', async () => {
  const touched = [];
  const spy = new Proxy({isFallbackAdapter: true, vendor: 'google', architecture: 'swiftshader', device: 'secret-device', description: 'secret-description'}, {
    get(target, property) { touched.push(String(property)); return Reflect.get(target, property); },
  });
  const info = coarsenAdapterInfo(spy);
  assert.deepEqual([...touched].sort(), ['architecture', 'isFallbackAdapter', 'vendor']);
  assert.deepEqual({...info}, {kind: 'fallback-software', vendor: 'google', architecture: 'swiftshader'});
  assert.deepEqual({...coarsenAdapterInfo({vendor: 'Intel Corp\nInjected!', architecture: 'x'.repeat(64)})}, {kind: 'unreported', vendor: '', architecture: ''});
  assert.deepEqual({...coarsenAdapterInfo(null)}, {kind: 'unreported', vendor: '', architecture: ''});
  assert.equal(Object.isFrozen(info), true);
  // An instance refuses adapter data carrying anything but the three coarse fields.
  const bytes = fixture('adapter-info');
  const manifest = await manifestFor('adapter-info', bytes, {target: 'webgpu', authorities: ['console.write', 'webgpu.adapter-kind', 'webgpu.coarse-adapter-info'],
    imports: ['console_write', 'gpu_adapter_kind', 'gpu_coarse_vendor', 'gpu_coarse_architecture'].map(name => ({module: 'khan_host', name}))});
  for (const adapter of [{kind: 'hardware', vendor: 'a', architecture: 'b', device: 'x'}, {kind: 'hardware', vendor: 'a', architecture: 'b', description: 'x'}, {kind: 'gpu', vendor: 'a', architecture: 'b'}, undefined]) {
    assert.equal(await code(async () => instantiateHostPackage(manifest, bytes, {console() {}, gpu: {adapter}})), 'H006');
  }
  const out = sink();
  const host = await instantiateHostPackage(manifest, bytes, {console: out.console, gpu: {adapter: info}});
  await host.run();
  assert.deepEqual(out.lines, [`kind=${ADAPTER_KINDS.indexOf('fallback-software')} vendor=google arch=swiftshader`]);
});

test('forbidden imports (device, description, raw self-test, raw timers, timestamp queries) are refused even when approved', async () => {
  for (const [name, fn] of [['forbidden-device', 'gpu_adapter_device'], ['forbidden-description', 'gpu_adapter_description'], ['forbidden-selftest', 'selftest_raw'],
    ['forbidden-timer', 'clock_raw'], ['forbidden-timestamp-query', 'timestamp_query']]) {
    const bytes = fixture(name);
    assert.ok(FORBIDDEN_IMPORTS.includes(fn));
    assert.ok(!Object.hasOwn(IMPORT_REGISTRY, fn), 'the registry has no such function');
    const unapproved = await manifestFor(name, bytes, {authorities: ['console.write'], imports: [{module: 'khan_host', name: 'console_write'}]});
    assert.equal(await code(async () => validateHostPackage(unapproved, bytes)), 'H001', `${fn} unapproved`);
    const approved = await manifestFor(name, bytes, {authorities: ['console.write'], imports: [{module: 'khan_host', name: fn}]});
    assert.equal(await code(async () => validateAuthorityManifest(approved)), 'H001', `${fn} approved`);
  }
  const unregistered = fixture('unregistered');
  assert.equal(await code(async () => validateHostPackage(await manifestFor('u', unregistered, {authorities: [], imports: []}), unregistered)), 'H001');
});

test('ambient imports, WASI imports, component binaries and foreign host profiles produce actionable mismatch diagnostics', async () => {
  const ambient = fixture('ambient');
  assert.match(await code(async () => validateHostPackage(await manifestFor('a', ambient, {}), ambient)), /H001/);
  const wasi = fixture('wasi');
  const wasiError = await (async () => { try { validateHostPackage(await manifestFor('w', wasi, {}), wasi); } catch (error) { return error; } })();
  assert.equal(wasiError.code, 'C002');
  assert.match(wasiError.message, /no pinned WASI adapter is installed/);
  // A component-model binary shares the magic but carries version 0x0d, layer 1.
  const component = Uint8Array.from([0, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00]);
  const componentError = await (async () => { try { readModuleImports(component); } catch (error) { return error; } })();
  assert.equal(componentError.code, 'C001');
  assert.match(componentError.message, /version-pinned component adapter/);
  const cpu = fixture('cpu-only');
  for (const world of ['wasi:cli/command@0.2.6', 'wasi-preview1', undefined, {world: 'wasi:cli/command'}]) {
    const manifest = await manifestFor('c', cpu, {});
    manifest.package.world = world;
    const error = await (async () => { try { validateAuthorityManifest(manifest); } catch (e) { return e; } })();
    assert.equal(error.code, 'C003', String(world));
    assert.match(error.message, /khan-web-host-v1/);
  }
  assert.equal(await code(async () => validateHostPackage(await manifestFor('c', cpu, {}), component)), 'C001');
  assert.equal(await code(async () => validateHostPackage({...await manifestFor('c', cpu, {}), surprise: true}, cpu)), 'M002');
});

test('default-deny also covers memory, section orphans, digest and exports', async () => {
  const bytes = fixture('dom');
  const base = {authorities: ['console.write', 'dom.text'], imports: ['console_write', 'dom_set_text'].map(name => ({module: 'khan_host', name})), dom: {slots: ['out']}};
  assert.equal(await code(async () => validateAuthorityManifest(await manifestFor('dom', bytes, {authorities: ['console.write'], imports: [], dom: {slots: ['out']}}))), 'M009', 'dom config without authority');
  assert.equal(await code(async () => validateAuthorityManifest(await manifestFor('dom', bytes, {authorities: ['console.write', 'dom.text'], imports: []}))), 'M009', 'authority without its configuration');
  assert.equal(await code(async () => validateAuthorityManifest(await manifestFor('dom', bytes, {...base, dom: {slots: ['a b']}}))), 'M009', 'slots are plain ids, not selectors');
  const swapped = fixture('cpu-only');
  assert.equal(await code(async () => instantiateHostPackage(await manifestFor('dom', bytes, base), swapped, {console() {}, dom() {}})), 'H007', 'bytes that differ from the manifest are refused');
  assert.equal(await code(async () => instantiateHostPackage(await manifestFor('dom', bytes, base), bytes, {dom() {}})), 'H005', 'a granted authority needs its host hook');
  const bare = Uint8Array.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 5, 4, 1, 1, 1, 1]); // one 1-page memory, no exports
  assert.equal(await code(async () => instantiateHostPackage(await manifestFor('bare', bare, {}), bare, {})), 'H008', 'protocol exports are required');
  const empty = Uint8Array.from([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);
  assert.equal(await code(async () => instantiateHostPackage(await manifestFor('empty', empty, {}), empty, {})), 'V008', 'a module without memory fails the ceiling check');
});

test('Worker bridge: DOM text reaches the main realm only through declared slots, console and fetch work in the Worker', async () => {
  const bytes = fixture('dom');
  const manifest = await manifestFor('dom', bytes, {authorities: ['console.write', 'dom.text'], imports: ['console_write', 'dom_set_text'].map(name => ({module: 'khan_host', name})), dom: {slots: ['khan-output']}});
  const dom = [];
  const out = sink();
  const result = await runInHostWorker({manifest, bytes, input: 'hello <b>not html</b>', platform: 'node', hooks: {console: out.console, dom: (id, text) => dom.push([id, text])}});
  assert.deepEqual(dom, [['khan-output', 'hello <b>not html</b>']]);
  assert.deepEqual(out.lines, ['dom:0,-1'], 'slot 7 is undeclared and was denied inside the Worker');
  assert.deepEqual(result.imports.sort(), ['console_write', 'dom_set_text']);
  // Default-deny is decided before any Worker exists.
  const denied = await manifestFor('dom', bytes, {authorities: ['console.write'], imports: [{module: 'khan_host', name: 'console_write'}]});
  assert.equal(await code(async () => runInHostWorker({manifest: denied, bytes, platform: 'node'})), 'H002');
  // Async fetch inside the Worker, enforced by the same allowlist.
  const fetchBytes = fixture('fetch');
  const lines = [];
  await runInHostWorker({manifest: await fetchManifest(fetchBytes), bytes: fetchBytes, input: `${origins.a}/hello`, baseUrl: origins.a, platform: 'node', hooks: {console: text => lines.push(text)}});
  hits.b.length = 0;
  await runInHostWorker({manifest: await fetchManifest(fetchBytes), bytes: fetchBytes, input: `${origins.b}/x`, baseUrl: origins.a, platform: 'node', hooks: {console: text => lines.push(text)}});
  assert.deepEqual(lines, ['ok:12:hello from a', 'denied:-1']);
  assert.deepEqual(hits.b, []);
});

test('Worker bridge forwards adapter data only to manifests that grant it', async () => {
  const info = coarsenAdapterInfo({isFallbackAdapter: false, vendor: 'amd', architecture: 'rdna'});
  const bytes = fixture('adapter-compute');
  const lines = [];
  await runInHostWorker({manifest: await manifestFor('x', bytes, {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: ['console_write', 'gpu_compute_granted'].map(name => ({module: 'khan_host', name}))}),
    bytes, platform: 'node', hooks: {console: text => lines.push(text), gpu: {adapter: info, compute: true}}});
  assert.deepEqual(lines, ['compute=1 ']);
});

test('a compiler-built cpu-only artifact holds no host imports; its ambient env imports are denied by this world', async () => {
  assert.ok(existsSync(cli), `compiler not built: ${cli}`);
  const dir = mkdtempSync(join(tmpdir(), 'khan-host-cpu-'));
  try {
    writeFileSync(join(dir, 'pure.kh'), 'fn add(a i64, b i64) -> i64 { a b + }');
    writeFileSync(join(dir, 'print.kh'), 'fn main() { 7 println }');
    for (const name of ['pure', 'print']) execFileSync(cli, ['build', join(dir, `${name}.kh`), '--target', 'wasm32-web', '-o', join(dir, `${name}.wasm`)], {stdio: 'pipe'});
    const pure = new Uint8Array(readFileSync(join(dir, 'pure.wasm')));
    assert.deepEqual(readModuleImports(pure), []);
    assert.equal(validateHostPackage(await manifestFor('pure', pure, {}), pure).target, 'cpu-only');
    const print = new Uint8Array(readFileSync(join(dir, 'print.wasm')));
    assert.deepEqual(readModuleImports(print).map(item => `${item.module}.${item.name}`), ['env.khan_print_i64']);
    assert.match(await code(async () => validateHostPackage(await manifestFor('print', print, {}), print)), /H001/);
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
});

test('HostAuthorityError carries a stable code', () => {
  const error = new HostAuthorityError('H001', 'x');
  assert.equal(error.code, 'H001');
  assert.equal(error.message, 'H001: x');
});

test('retained host-authority engine receipts are consistent, record zero ungranted-origin requests and claim nothing', () => {
  const directory = new URL('../../evidence/web/host-authority/', import.meta.url);
  const index = JSON.parse(readFileSync(new URL('index.json', directory), 'utf8'));
  assert.equal(index.kind, 'khan-browser-host-authority-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  const required = ['fetch-same-origin-async-state-machine', 'fetch-ungranted-origin-denied-before-network', 'compute-only-manifest-cannot-read-adapter-kind',
    'cpu-only-manifest-rejects-adapter-authorities', 'forbidden-device-import-refused', 'component-and-wasi-mismatch-diagnostics', 'worker-bridge-dom-text-only-declared-slot'];
  let measured = 0;
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, directory), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-host-authority-receipt');
    assert.equal(receipt.qualification, 'not-qualified');
    assert.match(receipt.scope, /not GPU support/);
    assert.equal(receipt.status, entry.status);
    if (receipt.status === 'unmeasured') { assert.ok(receipt.reason || Object.values(receipt.passes).every(pass => pass.reason)); continue; }
    measured++;
    for (const [name, pass] of Object.entries(receipt.passes)) {
      assert.equal(pass.ungranted_origin_requests, 0, `${entry.file}/${name}: the ungranted origin saw a request`);
      assert.equal(pass.counts.passed + pass.counts.failed, pass.counts.cells);
      assert.equal(pass.counts.failed, pass.failures.length);
      const ids = pass.scenarios.map(scenario => scenario.id);
      for (const id of required) assert.ok(ids.includes(id), `${entry.file}/${name} lacks ${id}`);
      assert.equal(pass.cross_origin_isolated, name === 'isolated');
    }
  }
  assert.ok(measured >= 2, 'at least two engines measured');
  assert.ok(index.unmeasured_gates.some(gate => gate.id === 'wasi-component-adapter-experiment'));
  for (const gate of index.unmeasured_gates) assert.ok(gate.id && gate.reason);
});
