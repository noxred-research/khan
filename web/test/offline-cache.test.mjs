import test from 'node:test';
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {OfflineReleaseCache, offlineDigest, validateOfflineRelease, readOfflineBody} from '../offline-cache.mjs';
import {registerOfflineRelease} from '../offline-client.mjs';
import {syntheticRelease, createOfflineFixtureServer} from './offline-fixture-server.mjs';

const origin = 'http://127.0.0.1:8766';
const options = {origin, basePath: '/offline/'};
const headers = {'x-khan-distribution': 'public', 'x-khan-offline': 'approved'};
// `dead` models a killed service-worker process: every later call from the old instance fails while the
// persisted entries survive for a restarted instance. Real CacheStorage durability is browser evidence only.
class MemoryCache {
  constructor(storage, name) { this.storage = storage; this.name = name; this.entries = new Map(); }
  async match(url) { this.storage.alive(); return this.entries.get(typeof url === 'string' ? url : url.url)?.clone(); }
  async put(url, response) {
    this.storage.alive();
    if (this.storage.crashOnPut?.(this.name, url)) this.storage.die();
    if (this.storage.deny?.(this.name, url)) throw new DOMException('synthetic quota denial', 'QuotaExceededError');
    this.entries.set(url, response.clone());
  }
}
class MemoryStorage {
  constructor() { this.entries = new Map(); this.dead = false; }
  alive() { if (this.dead) throw new Error('synthetic process death'); }
  die() { this.dead = true; throw new Error('synthetic process death'); }
  restart() { this.dead = false; this.crashOnPut = null; this.crashOnDelete = null; }
  async open(name) { this.alive(); if (!this.entries.has(name)) this.entries.set(name, new MemoryCache(this, name)); return this.entries.get(name); }
  async keys() { this.alive(); return [...this.entries.keys()]; }
  async delete(name) { this.alive(); if (this.crashOnDelete?.(name)) this.die(); return this.entries.delete(name); }
}
function setup({fetcher, liveClientUrls, requestTimeoutMs, stageTimeoutMs} = {}) {
  const storage = new MemoryStorage(); const releases = new Map(); const calls = [];
  const cache = new OfflineReleaseCache({...options, namespace: 'test', storage, locks: null, liveClientUrls, requestTimeoutMs, stageTimeoutMs, fetcher: fetcher || (async (url, init) => {
    calls.push({url, init});
    for (const release of releases.values()) {
      const path = new URL(url).pathname.slice(release.manifest.base_path.length);
      if (!new URL(url).pathname.startsWith(release.manifest.base_path)) continue;
      const file = release.files.get(path);
      if (file) return new Response(file.bytes, {headers: {...headers, 'content-type': file.mediaType}});
    }
    return new Response('missing', {status: 404});
  })});
  const add = id => { const release = syntheticRelease(id); releases.set(id, release); return release; };
  const stage = release => cache.stage(release.manifestText, release.approvalText);
  return {storage, cache, releases, calls, add, stage};
}
const assetUrl = (release, asset = release.manifest.assets[0]) => origin + release.manifest.base_path + asset.path;
const entryUrl = release => origin + release.manifest.base_path + release.manifest.entrypoint;

test('full hash-verified release serves exact bytes without further network and rejects mixed releases', async () => {
  const env = setup(); const first = env.add('r1'); const second = env.add('r2');
  await env.stage(first); await env.stage(second); const count = env.calls.length;
  const script = first.manifest.assets[1];
  const response = await env.cache.respond(new Request(assetUrl(first, script)), entryUrl(first));
  assert.deepEqual(Buffer.from(await response.arrayBuffer()), first.files.get(script.path).bytes);
  assert.equal(env.calls.length, count);
  await assert.rejects(env.cache.respond(new Request(assetUrl(second, second.manifest.assets[1])), entryUrl(first)), {code: 'OFFLINE_MIXED'});
  await assert.rejects(env.cache.respond(new Request(origin + first.manifest.base_path + 'unlisted.js'), entryUrl(first)), {code: 'OFFLINE_REQUEST'});
  for (const call of env.calls) {
    const {signal, ...policy} = call.init;
    assert.ok(signal instanceof AbortSignal);
    assert.deepEqual(policy, {credentials: 'omit', redirect: 'error', cache: 'no-store'});
  }
});
test('corrupt and missing updates retain last good release and remove partial staging', async () => {
  const env = setup(); const first = env.add('r1'); await env.stage(first);
  const corrupt = env.add('corrupt'); const file = corrupt.files.get(corrupt.manifest.assets[2].path); file.bytes[0] ^= 1;
  await assert.rejects(env.stage(corrupt), {code: 'OFFLINE_DIGEST'});
  const incomplete = env.add('incomplete'); incomplete.files.delete(incomplete.manifest.assets[2].path);
  await assert.rejects(env.stage(incomplete), {code: 'OFFLINE_RESPONSE'});
  assert.equal((await env.cache.status()).active, 'r1');
  assert.equal((await env.storage.keys()).length, 2);
});
test('explicit rollback, bounded eviction, old-tab retention and restart are consumer-visible', async () => {
  let clients = []; const env = setup({liveClientUrls: async () => clients});
  const first = env.add('r1'); const second = env.add('r2'); const third = env.add('r3');
  await env.stage(first); await env.stage(second);
  assert.equal((await env.cache.rollback('r1')).active, 'r1');
  await env.cache.rollback('r2'); clients = [entryUrl(first)];
  await assert.rejects(env.stage(third), {code: 'OFFLINE_BUSY'});
  assert.equal((await env.cache.status()).active, 'r2'); clients = [];
  await env.stage(third);
  assert.equal((await env.cache.status()).releases.length, 2);
  await assert.rejects(env.cache.rollback('r1'), {code: 'OFFLINE_INCOMPLETE'});
  const restarted = new OfflineReleaseCache({...options, namespace: 'test', storage: env.storage, fetcher: () => {throw new Error('no network');}});
  assert.equal((await restarted.status()).active, 'r3');
  assert.equal((await restarted.rollback('r2')).active, 'r2');
});
test('incomplete markers and post-stage corruption never become executable cache hits', async () => {
  const env = setup(); const first = env.add('r1'); const second = env.add('r2');
  await env.stage(first); await env.stage(second);
  const digest = JSON.parse(second.approvalText).manifest_sha256;
  const stored = await env.storage.open(env.cache.cacheName(digest));
  const url = assetUrl(second, second.manifest.assets[2]);
  stored.entries.delete(url);
  await assert.rejects(env.cache.rollback('r2'), {code: 'OFFLINE_INCOMPLETE'});
  await env.cache.rollback('r1');
  await stored.put(url, new Response(Buffer.alloc(second.manifest.assets[2].size), {headers: {...headers, 'content-type': 'application/wasm'}}));
  await assert.rejects(env.cache.respond(new Request(url), entryUrl(second)), {code: 'OFFLINE_DIGEST'});
  stored.entries.delete(env.cache.markerUrl);
  await assert.rejects(env.cache.rollback('r2'), {code: 'OFFLINE_INCOMPLETE'});
  assert.equal((await env.cache.status()).active, 'r1');
});
test('quota denial at complete marker or pointer leaves old release active', async () => {
  for (const deniedUrl of ['marker', 'state']) {
    const env = setup(); await env.stage(env.add('r1'));
    const second = env.add('r2');
    env.storage.deny = (name, url) => url === (deniedUrl === 'marker' ? env.cache.markerUrl : env.cache.stateUrl);
    await assert.rejects(env.stage(second), {name: 'QuotaExceededError'});
    env.storage.deny = null;
    assert.equal((await env.cache.status()).active, 'r1');
    assert.equal((await env.storage.keys()).length, 2);
  }
});
test('private, confidential and Access approval deny before asset network', async () => {
  const env = setup(); const release = env.add('r1');
  for (const patch of [{audience: 'private-review'}, {confidential: true}, {access_protected: true}, {offline_distribution: false}]) {
    await assert.rejects(env.cache.stage(release.manifestText, JSON.stringify({...JSON.parse(release.approvalText), ...patch})), {code: 'OFFLINE_POLICY'});
  }
  assert.equal(env.calls.length, 0);
  assert.deepEqual(await env.storage.keys(), []);
});
test('unsafe paths, duplicate URLs, unbounded assets and unpinned approval reject', async () => {
  const release = syntheticRelease('r1');
  for (const patch of [
    {assets: [...release.manifest.assets, release.manifest.assets[0]]},
    {assets: [{...release.manifest.assets[0], path: '../demo.html'}]},
    {assets: [{...release.manifest.assets[0], path: '%2e%2e/demo.html'}]},
    {assets: [{...release.manifest.assets[0], size: 33554433}]},
    {base_path: 'https://other.invalid/releases/r1/'},
    {entrypoint: './' + release.manifest.entrypoint},
  ]) {
    const text = JSON.stringify({...release.manifest, ...patch});
    const approval = JSON.stringify({...JSON.parse(release.approvalText), manifest_sha256: await offlineDigest(new TextEncoder().encode(text))});
    await assert.rejects(validateOfflineRelease(text, approval, options));
  }
  await assert.rejects(validateOfflineRelease(release.manifestText + ' ', release.approvalText, options), {code: 'OFFLINE_DIGEST'});
});
test('authentication, Access, opaque, redirects, oversized bodies and wrong MIME deny', async () => {
  const release = syntheticRelease('r1'); const asset = release.manifest.assets[0];
  const variants = [
    new Response('auth', {status: 401}),
    new Response('login', {status: 302, headers: {location: '/login'}}),
    new Response(release.files.get(asset.path).bytes, {headers: {...headers, 'content-type': 'text/html', 'cf-access-jwt-assertion': 'synthetic'}}),
    new Response(release.files.get(asset.path).bytes, {headers: {...headers, 'content-type': 'text/html', 'www-authenticate': 'Basic'}}),
    new Response(release.files.get(asset.path).bytes, {headers: {...headers, 'content-type': 'text/plain'}}),
    new Response(Buffer.alloc(asset.size + 1), {headers: {...headers, 'content-type': 'text/html'}}),
    new Response(release.files.get(asset.path).bytes, {headers: {'content-type': 'text/html'}}),
  ];
  const opaque = new Response('opaque'); Object.defineProperty(opaque, 'type', {value: 'opaque'}); variants.push(opaque);
  const redirected = new Response('redirected'); Object.defineProperty(redirected, 'redirected', {value: true}); variants.push(redirected);
  for (const response of variants) {
    const env = setup({fetcher: async () => response.clone()});
    // Response.clone() does not preserve synthetic overridden browser flags.
    if (response === opaque || response === redirected) env.cache.fetcher = async () => response;
    await assert.rejects(env.stage(release));
    assert.equal((await env.cache.status()).active, null);
  }
});
test('real loopback HTTP stages synthetic bytes and rejects corrupt, incomplete and Access responses', async t => {
  const server = createOfflineFixtureServer();
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => server.close(resolve)));
  const localOrigin = `http://127.0.0.1:${server.address().port}`;
  const cache = new OfflineReleaseCache({origin: localOrigin, basePath: '/offline/', namespace: 'http-test', storage: new MemoryStorage()});
  for (const id of ['r1', 'corrupt', 'incomplete', 'access']) {
    const data = await (await fetch(localOrigin + '/offline/descriptor/' + id)).json();
    if (id === 'r1') await cache.stage(data.manifestText, data.approvalText);
    else await assert.rejects(cache.stage(data.manifestText, data.approvalText));
  }
  assert.equal((await cache.status()).active, 'r1');
});

test('registration requires server public approval on document, exact configured script and imported module', async () => {
  const saved = new Map(['location', 'navigator', 'fetch'].map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  const release = syntheticRelease('r1');
  let registrations = 0;
  try {
    Object.defineProperty(globalThis, 'location', {configurable: true, value: {origin, href: origin + '/offline/'}});
    Object.defineProperty(globalThis, 'navigator', {configurable: true, value: {serviceWorker: {register() {registrations++; throw new Error('registration must not run');}}}});
    for (const deniedIndex of [0, 1, 2]) {
      let requests = 0;
      Object.defineProperty(globalThis, 'fetch', {configurable: true, value: async url => {
        const index = requests++;
        if (index === 1) assert.equal(url, origin + '/offline/offline-service-worker.mjs?namespace=test&maxReleases=2');
        return new Response('synthetic preflight', {headers: index === deniedIndex ? {'cf-access-jwt-assertion': 'synthetic'} : headers});
      }});
      await assert.rejects(registerOfflineRelease({manifestText: release.manifestText, approvalText: release.approvalText, basePath: '/offline/', namespace: 'test', workerUrl: '/offline/offline-service-worker.mjs'}), {code: 'OFFLINE_POLICY'});
      assert.equal(requests, deniedIndex + 1);
    }
    assert.equal(registrations, 0);
    Object.defineProperty(globalThis, 'navigator', {configurable: true, value: {}});
    await assert.rejects(registerOfflineRelease({manifestText: release.manifestText, approvalText: release.approvalText, basePath: '/offline/', namespace: 'test', workerUrl: '/offline/offline-service-worker.mjs'}), {code: 'OFFLINE_UNAVAILABLE'});
  } finally {
    for (const [name, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
  }
});

test('oversized cloned response rejects while its tee sibling remains unread', async () => {
  const original = new Response(Uint8Array.of(1, 2));
  const clone = original.clone();
  let timer;
  try {
    await assert.rejects(Promise.race([
      readOfflineBody(clone, 1),
      new Promise((resolve, reject) => { timer = setTimeout(() => reject(new Error('tee cancellation blocked quota rejection')), 750); }),
    ]), {code: 'OFFLINE_SIZE'});
    assert.equal(original.bodyUsed, false, 'regression must not consume the sibling to unblock cancellation');
    assert.equal(clone.body.locked, false);
  } finally {
    clearTimeout(timer);
    // Dispose only after the production call has already settled and assertions ran.
    await original.body.cancel();
  }
});

test('body cancellation failure remains attached to original size diagnostic without unhandled rejection', async () => {
  const cleanupFailure = new Error('synthetic stream cancellation failure');
  const response = new Response(new ReadableStream({
    start(controller) { controller.enqueue(Uint8Array.of(1, 2)); },
    cancel() { return Promise.reject(cleanupFailure); },
  }));
  let originalError;
  await assert.rejects(readOfflineBody(response, 1), error => { originalError = error; return error.code === 'OFFLINE_SIZE'; });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(originalError.cleanupErrors, [cleanupFailure]);
  assert.equal(response.body.locked, false);
});

test('staging deadlines abort hanging fetch and body, retain last good release and release exclusive queue', async () => {
  for (const kind of ['fetch', 'body', 'endless-body']) {
    const env = setup({requestTimeoutMs: 30, stageTimeoutMs: 1000});
    const first = env.add('r1'); await env.stage(first);
    const second = env.add('r2');
    const ordinaryFetcher = env.cache.fetcher;
    let signal; let canceled = false; let interval;
    env.cache.fetcher = async (url, init) => {
      signal = init.signal;
      if (kind === 'fetch') return new Promise(() => {});
      return new Response(new ReadableStream({
        start(controller) {
          if (kind === 'endless-body') interval = setInterval(() => controller.enqueue(new Uint8Array(0)), 2);
        },
        cancel() { canceled = true; clearInterval(interval); },
      }), {headers: {...headers, 'content-type': 'text/html'}});
    };
    try {
      await assert.rejects(env.stage(second), {code: 'OFFLINE_TIMEOUT'});
      assert.equal(signal.aborted, true);
      if (kind !== 'fetch') {
        await new Promise(resolve => setImmediate(resolve));
        assert.equal(canceled, true);
      }
      assert.equal((await env.cache.status()).active, 'r1');
      assert.equal((await env.storage.keys()).length, 2, 'timed-out staging must be removed');
      env.cache.fetcher = ordinaryFetcher;
      await env.stage(second);
      assert.equal((await env.cache.status()).active, 'r2', 'next explicit operation must acquire the queue');
    } finally { clearInterval(interval); }
  }
});

test('failed staging cleanup preserves original quota diagnostic and reports deletion failure', async () => {
  const env = setup(); await env.stage(env.add('r1')); const second = env.add('r2');
  const cleanupFailure = new Error('synthetic cache deletion failure');
  const digest = JSON.parse(second.approvalText).manifest_sha256;
  const originalDelete = env.storage.delete.bind(env.storage);
  env.storage.delete = async name => {
    if (name === env.cache.cacheName(digest)) throw cleanupFailure;
    return originalDelete(name);
  };
  env.storage.deny = () => true;
  await assert.rejects(env.stage(second), error => error.name === 'QuotaExceededError' && error.message === 'synthetic quota denial' && error.cleanupErrors?.[0] === cleanupFailure);
  env.storage.deny = null;
  assert.equal((await env.cache.status()).active, 'r1');
  env.storage.delete = originalDelete;
  await env.stage(second);
  assert.equal((await env.cache.status()).active, 'r2');
});

test('default browser fetch keeps the global receiver instead of the cache instance', async () => {
  const originalFetch = globalThis.fetch;
  const release = syntheticRelease('r1'); let calls = 0;
  try {
    globalThis.fetch = function(url) {
      assert.equal(this, globalThis, 'native browser fetch requires its global receiver');
      calls++;
      const file = release.files.get(new URL(url).pathname.slice(release.manifest.base_path.length));
      return Promise.resolve(new Response(file.bytes, {headers: {...headers, 'content-type': file.mediaType}}));
    };
    const cache = new OfflineReleaseCache({...options, namespace: 'receiver-regression', storage: new MemoryStorage()});
    await cache.stage(release.manifestText, release.approvalText);
    assert.equal((await cache.status()).active, 'r1');
    assert.equal(calls, release.manifest.assets.length);
  } finally { globalThis.fetch = originalFetch; }
});

test('native loopback fetch aborts stalled headers and stalled bodies without changing active release', async t => {
  const releases = new Map(['r1', 'r2'].map(id => [id, syntheticRelease(id)]));
  let blocked = ''; let closedRequests = 0;
  const server = createServer((request, response) => {
    const parts = request.url.split('/'); const id = parts[3];
    const file = releases.get(id)?.files.get(parts.slice(4).join('/'));
    if (id === 'r2' && blocked) {
      response.on('close', () => { closedRequests++; });
      if (blocked === 'body') {
        response.writeHead(200, {...headers, 'content-type': file.mediaType});
        response.flushHeaders();
      }
      return;
    }
    response.writeHead(200, {...headers, 'content-type': file.mediaType});
    response.end(file.bytes);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    server.closeAllConnections();
    return new Promise(resolve => server.close(resolve));
  });
  const localOrigin = `http://127.0.0.1:${server.address().port}`;
  for (const kind of ['fetch', 'body']) {
    const storage = new MemoryStorage();
    const cache = new OfflineReleaseCache({origin: localOrigin, basePath: '/offline/', namespace: 'native-abort-' + kind, storage, requestTimeoutMs: 100, stageTimeoutMs: 1000});
    const first = releases.get('r1'); const second = releases.get('r2');
    blocked = '';
    await cache.stage(first.manifestText, first.approvalText);
    blocked = kind;
    await assert.rejects(cache.stage(second.manifestText, second.approvalText), {code: 'OFFLINE_TIMEOUT'});
    assert.equal((await cache.status()).active, 'r1');
    assert.equal((await storage.keys()).length, 2);
    blocked = '';
    await cache.stage(second.manifestText, second.approvalText);
    assert.equal((await cache.status()).active, 'r2');
  }
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(closedRequests, 2, 'native abort must close both stalled HTTP responses');
});

test('cumulative prepublication budget stays bounded despite a backward wall-clock jump', async () => {
  const env = setup({requestTimeoutMs: 100, stageTimeoutMs: 80});
  const first = env.add('r1'); await env.stage(first); const second = env.add('r2');
  const ordinaryFetcher = env.cache.fetcher; let requests = 0;
  const originalDateNow = Date.now; let wallClockOffset = 0;
  Date.now = () => originalDateNow() + wallClockOffset;
  env.cache.fetcher = async (url, init) => {
    requests++;
    await new Promise(resolve => setTimeout(resolve, 50));
    wallClockOffset = -1000000000000;
    return ordinaryFetcher(url, init);
  };
  try {
    await assert.rejects(env.stage(second), {code: 'OFFLINE_TIMEOUT'});
    assert.equal((await env.cache.status()).active, 'r1');
    assert.equal((await env.storage.keys()).length, 2);
    assert.equal(requests, 2, 'clock jumps must not allow a third asset or retry');
    env.cache.fetcher = ordinaryFetcher;
    assert.equal((await env.cache.rollback('r1')).active, 'r1', 'completed timeout cleanup must release the queue');
  } finally { Date.now = originalDateNow; }
});

const digestOf = release => JSON.parse(release.approvalText).manifest_sha256;
const ids = status => status.releases.map(item => item.release_id);
async function expectServed(cache, release) {
  const script = release.manifest.assets[1];
  const response = await cache.respond(new Request(assetUrl(release, script)), entryUrl(release));
  assert.deepEqual(Buffer.from(await response.arrayBuffer()), release.files.get(script.path).bytes);
}

test('process death at every publication point leaves one coherent release set and a restartable update', async () => {
  const points = [
    {name: 'assets written, no complete marker', arm: env => { env.storage.crashOnPut = (name, url) => url === env.cache.markerUrl; }, active: 'r2', retained: ['r2', 'r1'], orphan: 'r3', restage: 'r3', restaged: ['r3', 'r2']},
    {name: 'marker written, pointer not saved', arm: env => { env.storage.crashOnPut = (name, url) => url === env.cache.stateUrl; }, active: 'r2', retained: ['r2', 'r1'], orphan: 'r3', restage: 'r3', restaged: ['r3', 'r2']},
    {name: 'pointer saved, evicted cache not deleted', arm: (env, releases) => { env.storage.crashOnDelete = name => name === env.cache.cacheName(digestOf(releases.r1)); }, active: 'r3', retained: ['r3', 'r2'], orphan: 'r1', restage: 'r1', restaged: ['r1', 'r3']},
  ];
  for (const point of points) {
    const env = setup(); const releases = {r1: env.add('r1'), r2: env.add('r2'), r3: env.add('r3')};
    await env.stage(releases.r1); await env.stage(releases.r2);
    point.arm(env, releases);
    await assert.rejects(env.stage(releases.r3), /synthetic process death/, point.name);
    // The old process cannot clean up after itself. A restarted instance sees only persisted bytes.
    env.storage.restart();
    const restarted = new OfflineReleaseCache({...options, namespace: 'test', storage: env.storage, fetcher: env.cache.fetcher});
    const status = await restarted.status();
    assert.equal(status.active, point.active, point.name);
    assert.deepEqual(ids(status), point.retained, point.name);
    for (const id of point.retained) await expectServed(restarted, releases[id]);
    // Completed-looking orphan bytes never become executable: the pointer is the only publication step.
    await assert.rejects(restarted.respond(new Request(assetUrl(releases[point.orphan], releases[point.orphan].manifest.assets[1])), entryUrl(releases[point.orphan])), {code: 'OFFLINE_INCOMPLETE'}, point.name);
    assert.equal((await restarted.storage.keys()).length, 4, `${point.name}: state, two retained releases and one orphan`);
    // The next explicit operation reclaims the orphan before staging; nothing is retried automatically.
    const restaged = await restarted.stage(releases[point.restage].manifestText, releases[point.restage].approvalText);
    assert.deepEqual(ids(restaged), point.restaged, point.name);
    assert.equal(restaged.active, point.restage, point.name);
    assert.equal((await restarted.storage.keys()).length, 3, `${point.name}: orphan reclaimed`);
    await expectServed(restarted, releases[point.restage]);
  }
});

test('readers on a second instance see only the published release while an update is staged and complete', async () => {
  let armed = false; let reached; let open;
  const atGate = new Promise(resolve => { reached = resolve; }); const gate = new Promise(resolve => { open = resolve; });
  const env = setup({liveClientUrls: async () => { if (armed) { reached(); await gate; } return []; }});
  const first = env.add('r1'); const second = env.add('r2');
  await env.stage(first);
  const reader = new OfflineReleaseCache({...options, namespace: 'test', storage: env.storage, fetcher: () => { throw new Error('reader must not use the network'); }});
  armed = true;
  const updating = env.stage(second);
  await atGate; // r2 is fully staged and verified, but not published.
  assert.equal((await reader.status()).active, 'r1');
  await expectServed(reader, first);
  await assert.rejects(reader.respond(new Request(assetUrl(second, second.manifest.assets[1])), entryUrl(second)), {code: 'OFFLINE_INCOMPLETE'});
  open();
  assert.equal((await updating).active, 'r2');
  assert.deepEqual(ids(await reader.status()), ['r2', 'r1']);
  await expectServed(reader, second);
  await expectServed(reader, first);
});

test('two clients on different releases never receive each other release bytes during update, rollback or eviction', async () => {
  let clients = []; const env = setup({liveClientUrls: async () => clients});
  const first = env.add('r1'); const second = env.add('r2'); const third = env.add('r3');
  await env.stage(first); await env.stage(second);
  const tabOne = entryUrl(first); const tabTwo = entryUrl(second); clients = [tabOne, tabTwo];
  const asset = (release, index) => new Request(assetUrl(release, release.manifest.assets[index]));
  const matrix = async () => {
    for (const index of [0, 1, 2]) {
      assert.equal((await env.cache.respond(asset(first, index), tabOne)).status, 200);
      assert.equal((await env.cache.respond(asset(second, index), tabTwo)).status, 200);
      await assert.rejects(env.cache.respond(asset(second, index), tabOne), {code: 'OFFLINE_MIXED'});
      await assert.rejects(env.cache.respond(asset(first, index), tabTwo), {code: 'OFFLINE_MIXED'});
    }
  };
  await matrix();
  await env.cache.rollback('r1'); await matrix();
  await env.cache.rollback('r2'); await matrix();
  // Neither live release can be evicted. Each tab keeps its own coherent release.
  await assert.rejects(env.stage(third), {code: 'OFFLINE_BUSY'});
  assert.deepEqual(ids(await env.cache.status()), ['r2', 'r1']); await matrix();
  clients = [tabTwo];
  await env.stage(third);
  assert.deepEqual(ids(await env.cache.status()), ['r3', 'r2']);
  await assert.rejects(env.cache.respond(asset(first, 1), tabOne), {code: 'OFFLINE_INCOMPLETE'});
  assert.equal((await env.cache.respond(asset(second, 1), tabTwo)).status, 200);
});

test('stale concurrent writer cannot overwrite a newer publication or point at a deleted release', async () => {
  let armed = false; let reached; let open;
  const atGate = new Promise(resolve => { reached = resolve; }); const gate = new Promise(resolve => { open = resolve; });
  const env = setup({liveClientUrls: async () => { if (armed) { reached(); await gate; } return []; }});
  const first = env.add('r1'); const second = env.add('r2'); const third = env.add('r3');
  await env.stage(first);
  armed = true;
  const stale = env.stage(second);
  await atGate; // The stale writer has verified r2 and is about to save its pointer.
  const other = new OfflineReleaseCache({...options, namespace: 'test', storage: env.storage, fetcher: env.cache.fetcher});
  assert.equal((await other.stage(third.manifestText, third.approvalText)).active, 'r3');
  open();
  await assert.rejects(stale, {code: 'OFFLINE_CONFLICT'});
  for (const cache of [env.cache, other]) {
    const status = await cache.status();
    assert.equal(status.active, 'r3'); assert.deepEqual(ids(status), ['r3', 'r1']);
    await expectServed(cache, third); await expectServed(cache, first);
  }
  assert.equal((await env.storage.keys()).length, 3, 'stale update leaves no orphan cache');
});

test('a stale writer for the same release never deletes the cache another writer published', async () => {
  let armed = false; let reached; let open;
  const atGate = new Promise(resolve => { reached = resolve; }); const gate = new Promise(resolve => { open = resolve; });
  const env = setup({liveClientUrls: async () => { if (armed) { reached(); await gate; } return []; }});
  const first = env.add('r1'); const second = env.add('r2');
  await env.stage(first);
  armed = true;
  const stale = env.stage(second);
  await atGate;
  const other = new OfflineReleaseCache({...options, namespace: 'test', storage: env.storage, fetcher: env.cache.fetcher});
  assert.equal((await other.stage(second.manifestText, second.approvalText)).active, 'r2');
  open();
  await assert.rejects(stale, {code: 'OFFLINE_CONFLICT'});
  assert.deepEqual(ids(await env.cache.status()), ['r2', 'r1']);
  await expectServed(env.cache, second);
  assert.equal((await env.storage.keys()).length, 3);
});

test('a retained release whose cached bytes were evicted or damaged is repaired by staging it again, without duplicating state', async () => {
  const env = setup(); const first = env.add('r1'); const second = env.add('r2');
  await env.stage(first); await env.stage(second);
  const digest = JSON.parse(second.approvalText).manifest_sha256;
  const url = assetUrl(second, second.manifest.assets[2]);
  for (const damage of ['evicted asset', 'corrupt asset', 'evicted marker', 'evicted whole cache']) {
    const stored = await env.storage.open(env.cache.cacheName(digest));
    if (damage === 'evicted asset') stored.entries.delete(url);
    else if (damage === 'corrupt asset') await stored.put(url, new Response(Buffer.alloc(second.manifest.assets[2].size), {headers: {...headers, 'content-type': 'application/wasm'}}));
    else if (damage === 'evicted marker') stored.entries.delete(env.cache.markerUrl);
    else await env.storage.delete(env.cache.cacheName(digest));
    if (damage === 'corrupt asset') await assert.rejects(env.cache.respond(new Request(url), entryUrl(second)), {code: 'OFFLINE_DIGEST'}, damage);
    else await assert.rejects(env.cache.status(), {code: 'OFFLINE_INCOMPLETE'}, damage);
    const before = env.calls.length;
    const repaired = await env.stage(second);
    assert.equal(repaired.active, 'r2', damage);
    assert.deepEqual(repaired.releases.map(item => item.release_id), ['r2', 'r1'], `${damage}: no duplicate and r1 retained`);
    assert.equal(env.calls.length - before, second.manifest.assets.length, `${damage}: every asset was fetched again and verified`);
    const response = await env.cache.respond(new Request(url), entryUrl(second));
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), second.files.get(second.manifest.assets[2].path).bytes, damage);
  }
  // A failure that is not a repair case (a network timeout while repairing) leaves the damaged release reported incomplete, never active.
  const stored = await env.storage.open(env.cache.cacheName(digest));
  stored.entries.delete(url);
  second.files.delete(second.manifest.assets[2].path);
  await assert.rejects(env.stage(second), {code: 'OFFLINE_RESPONSE'});
  await assert.rejects(env.cache.status(), {code: 'OFFLINE_INCOMPLETE'});
  assert.deepEqual((await env.storage.keys()).filter(name => name.endsWith(digest)).length, 1);
});

// A shared Web Locks model: one exclusive queue per name, shared by every instance created over the same storage.
function lockManager() {
  const tails = new Map(); const holders = []; let active = 0; let maxActive = 0;
  return {holders, get maxActive() { return maxActive; }, request(name, options, callback) {
    assert.deepEqual(options, {mode: 'exclusive'});
    const previous = tails.get(name) ?? Promise.resolve();
    const run = previous.then(async () => { active++; maxActive = Math.max(maxActive, active); holders.push(name); try { return await callback(); } finally { active--; } });
    tails.set(name, run.catch(() => undefined));
    return run;
  }};
}

test('two cache instances over one storage and one lock manager never lose an update or delete each other\'s staging', async () => {
  const locks = lockManager(); const shared = setup(); const storage = shared.storage;
  const first = shared.add('r1'); const second = shared.add('r2');
  const make = () => new OfflineReleaseCache({...options, namespace: 'test', storage, locks, fetcher: async url => {
    await new Promise(resolve => setTimeout(resolve, 2));
    const release = [first, second].find(item => new URL(url).pathname.startsWith(item.manifest.base_path));
    const file = release.files.get(new URL(url).pathname.slice(release.manifest.base_path.length));
    return new Response(file.bytes, {headers: {...headers, 'content-type': file.mediaType}});
  }});
  const [one, two] = [make(), make()];
  const outcomes = await Promise.all([one.stage(first.manifestText, first.approvalText), two.stage(second.manifestText, second.approvalText)]);
  assert.equal(locks.maxActive, 1, 'writers were serialized');
  const state = await one.status();
  assert.deepEqual(new Set(state.releases.map(item => item.release_id)), new Set(['r1', 'r2']), 'both published releases are retained: no lost update');
  assert.deepEqual(outcomes.map(outcome => outcome.releases.length > 0), [true, true]);
  assert.equal((await storage.keys()).length, 3, 'state plus exactly the two retained caches');
  await two.rollback('r1'); await one.rollback('r2');
  assert.ok(locks.holders.length >= 4, 'rollback is a locked writer too');
  // Without a lock manager the instance behaves as before (best-effort re-read check only).
  assert.equal(new OfflineReleaseCache({...options, namespace: 'plain', storage, locks: null, fetcher: async () => { throw new Error('unused'); }}).locks, null);
});
