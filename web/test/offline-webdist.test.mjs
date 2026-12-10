import test from 'node:test';
import assert from 'node:assert/strict';
import {existsSync, readFileSync, readdirSync} from 'node:fs';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {createHash} from 'node:crypto';
import {OfflineReleaseCache, validateOfflineRelease} from '../offline-cache.mjs';
import {buildOfflineRelease, hybridDist, offlineReleaseId, readDist} from '../web-dist-offline.mjs';
import {createOfflineServer} from '../qualification/offline-server.mjs';
import {SCENARIO_IDS, UNMEASURED_GATES, buildPlan} from '../qualification/run-offline.mjs';
import {qualificationDists} from './support.mjs';

const origin = 'http://127.0.0.1:8766';
const options = {origin, basePath: '/offline/'};
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
// Real web-dists built by the production CLI (support.mjs builds them unless KHAN_WEBQUAL_DISTS names an existing output).
const DISTS = qualificationDists();
const needDists = {};
const dists = {...JSON.parse(readFileSync(join(DISTS, 'dists.json'), 'utf8')), root: DISTS};
const CALL = {name: 'add', args: ['40', '2']};

/** Re-sign a release after a mutation of its offline manifest so only the intended defect is under test. */
function resign(release, mutate) {
  const manifest = structuredClone(release.manifest);
  mutate(manifest);
  const manifestText = JSON.stringify(manifest);
  const approval = {...JSON.parse(release.approvalText), manifest_sha256: sha256(Buffer.from(manifestText))};
  return {manifestText, approvalText: JSON.stringify(approval)};
}
const admits = release => validateOfflineRelease(release.manifestText, release.approvalText, options);

// --- pure logic: the khan.web.json exemption -----------------------------------------------------------------------------------
function syntheticDist(name = 'khan.web.json', mediaType = 'application/json') {
  const bytes = Buffer.from('{"synthetic":true}');
  const files = new Map([[name, {bytes, mediaType}]]);
  const loader = Buffer.from('export {};');
  const dist = {files, buildId: 'a'.repeat(64), loaderPath: `js/loader.${sha256(loader).slice(0, 12)}.mjs`, webManifestPath: undefined};
  files.set(dist.loaderPath, {bytes: loader, mediaType: 'text/javascript'});
  return dist;
}
test('only the exact khan.web.json inside a directory is exempt from the content-hash name rule', async () => {
  const exempt = buildOfflineRelease(syntheticDist(), {call: CALL});
  assert.ok(exempt.manifest.assets.some(asset => asset.path === 'dist/khan.web.json'));
  await admits(exempt); // control: the exemption admits the real name
  for (const [name, why] of [['evil.web.json', 'other name'], ['khan.web.json.bak', 'suffix'], ['xkhan.web.json', 'prefix'], ['Khan.web.json', 'case']]) {
    const release = buildOfflineRelease(syntheticDist(name), {call: CALL});
    await assert.rejects(admits(release), {code: 'OFFLINE_SCHEMA', message: /content hash|unsafe/}, why);
  }
  // Not extended to a top-level file, to a non-JSON media type, or to a renamed final segment.
  const rename = patch => resign(exempt, manifest => patch(manifest.assets.find(asset => asset.path === 'dist/khan.web.json')));
  await assert.rejects(admits(rename(asset => { asset.path = 'khan.web.json'; })), {code: 'OFFLINE_SCHEMA', message: /content hash/});
  await assert.rejects(admits(rename(asset => { asset.media_type = 'text/plain'; })), {code: 'OFFLINE_SCHEMA', message: /content hash/});
  await assert.rejects(admits(rename(asset => { asset.path = 'dist/khan.web.json.bak'; })), {code: 'OFFLINE_SCHEMA', message: /content hash/});
  // Every other rule still applies to a release that contains the exempt name.
  await assert.rejects(admits(resign(exempt, manifest => { manifest.assets.push({...manifest.assets[0]}); })), {message: /duplicate asset path/});
});
test('release ids are per build and a build id must be a digest', () => {
  assert.equal(offlineReleaseId('9df2dceced664938d708d8c1208a96519cae7ac5622861e6a7d058a148a9a50b'), 'r-9df2dceced66');
  assert.notEqual(offlineReleaseId('a'.repeat(64)), offlineReleaseId('b'.repeat(64)));
  assert.throws(() => offlineReleaseId('9df2dcec'), /64-hex/);
  assert.throws(() => offlineReleaseId('../../etc/passwd'), /64-hex/);
});

// --- adapter over real dists ---------------------------------------------------------------------------------------------------
test('real web-dist becomes a valid offline release; mutants are refused', needDists, async () => {
  const plan = buildPlan(dists);
  const a = plan.releases.get('A'); const b = plan.releases.get('B');
  const parsedA = await admits(a);
  assert.equal(a.releaseId, offlineReleaseId(a.buildId));
  assert.notEqual(a.releaseId, b.releaseId);
  assert.equal(parsedA.manifest.base_path, `/offline/releases/${a.releaseId}/`);
  // Every dist file plus khan.web.json plus entry page plus boot module, nothing else.
  const dist = readDist(join(DISTS, 'a'));
  assert.equal(a.manifest.assets.length, dist.manifest.files.length + 3);
  const listed = new Set(a.manifest.assets.map(asset => asset.path));
  for (const entry of dist.manifest.files) assert.ok(listed.has(`dist/${entry.path}`));
  assert.ok(listed.has('dist/khan.web.json') && listed.has(a.entry) && listed.has(a.bootPath));
  assert.equal(a.manifest.assets.find(asset => asset.path === 'dist/khan.web.json').sha256, dist.manifestSha256);
  assert.match(a.files.get(a.bootPath).bytes.toString('utf8'), /loadWebPackage/);
  assert.ok(a.files.get(a.bootPath).bytes.toString('utf8').includes(`const RELEASE = ${JSON.stringify(a.releaseId)}`));
  const wasm = a.manifest.assets.find(asset => asset.path.endsWith('.threads.0a834c31196f.wasm') || asset.media_type === 'application/wasm');
  const indexOf = release => release.manifest.assets.findIndex(asset => asset.path === wasm.path);

  // mutant: tampered digest of one asset (control above: the unmodified release is admitted)
  const tamperedDigest = resign(a, manifest => { manifest.assets[indexOf(a)].sha256 = 'f'.repeat(64); });
  await assert.rejects(validateOfflineRelease(tamperedDigest.manifestText, tamperedDigest.approvalText, options), {code: 'OFFLINE_SCHEMA', message: /content hash/});
  // mutant: approval pins different manifest bytes
  await assert.rejects(validateOfflineRelease(a.manifestText + ' ', a.approvalText, options), {code: 'OFFLINE_DIGEST'});
  // mutant: unlisted entrypoint
  const unlisted = resign(a, manifest => { manifest.entrypoint = 'index.000000000000.html'; });
  await assert.rejects(validateOfflineRelease(unlisted.manifestText, unlisted.approvalText, options), {message: /entrypoint must be an exact listed HTML asset/});
  // mutant: wrong media type for the entry page
  const wrongMedia = resign(a, manifest => { manifest.assets.find(asset => asset.path === a.entry).media_type = 'text/plain'; });
  await assert.rejects(validateOfflineRelease(wrongMedia.manifestText, wrongMedia.approvalText, options), {message: /entrypoint must be an exact listed HTML asset/});
  const wrongWasmMedia = resign(a, manifest => { manifest.assets[indexOf(a)].media_type = 'text/x-evil'; });
  await assert.rejects(validateOfflineRelease(wrongWasmMedia.manifestText, wrongWasmMedia.approvalText, options), {message: /invalid asset size or media type/});
  // mutant: duplicate path
  const duplicate = resign(a, manifest => { manifest.assets.push({...manifest.assets[indexOf(a)]}); });
  await assert.rejects(validateOfflineRelease(duplicate.manifestText, duplicate.approvalText, options), {message: /duplicate asset path/});
  // mutant: path traversal and unsafe name
  const traversal = resign(a, manifest => { manifest.assets[indexOf(a)].path = '../' + manifest.assets[indexOf(a)].path; });
  await assert.rejects(validateOfflineRelease(traversal.manifestText, traversal.approvalText, options), {message: /unsafe asset path/});
  // mutant: release id and base path disagree
  const wrongBase = resign(a, manifest => { manifest.base_path = `/offline/releases/${b.releaseId}/`; });
  await assert.rejects(validateOfflineRelease(wrongBase.manifestText, wrongBase.approvalText, options), {message: /disjoint deployment-relative base path/});
  // mutant: approval says private / Access-protected
  for (const patch of [{audience: 'private-review', confidential: true}, {access_protected: true}]) {
    await assert.rejects(validateOfflineRelease(a.manifestText, JSON.stringify({...JSON.parse(a.approvalText), ...patch}), options), {code: 'OFFLINE_POLICY'});
  }
  // mutant: release id reuse for changed assets is refused by the cache (see the cache test below); building the same dist twice is deterministic
  const again = buildOfflineRelease(readDist(join(DISTS, 'a')), {call: dists.dists[0].call});
  assert.equal(again.manifestText, a.manifestText);
  assert.equal(again.approvalText, a.approvalText);
});
test('hybrid builders: offline-layer admission differs by construction', needDists, async () => {
  const plan = buildPlan(dists);
  const wrongPath = plan.releases.get('MIX_WRONG_PATH');
  await assert.rejects(admits(wrongPath), {code: 'OFFLINE_SCHEMA', message: /content hash/}); // Wasm bytes under another build's path
  for (const id of ['MIX_FORGED', 'MIX_SELFC', 'MIX_FOREIGN']) await admits(plan.releases.get(id)); // admitted offline; the loader decides
  const ids = [...plan.releases.values()].map(release => release.releaseId);
  assert.equal(new Set(ids).size, ids.length);
  const a = readDist(join(DISTS, 'a')); const b = readDist(join(DISTS, 'b'));
  assert.throws(() => hybridDist(b, a, 'unknown'), /unknown hybrid kind/);
  // the forged manifest keeps the donor's name prefix but not the donor's digest
  const forged = hybridDist(b, a, 'prefix-forged-digest');
  const donorEntry = a.manifest.files.find(entry => entry.path === a.wasmByFeature.mvp);
  const forgedEntry = forged.manifest.files.find(entry => entry.path === a.wasmByFeature.mvp);
  assert.equal(forgedEntry.sha256.slice(0, 12), donorEntry.sha256.slice(0, 12));
  assert.notEqual(forgedEntry.sha256, donorEntry.sha256);
});

// --- OfflineReleaseCache in Node over real dist bytes --------------------------------------------------------------------------------
class MemoryCache {
  constructor() { this.entries = new Map(); }
  async match(url) { return this.entries.get(typeof url === 'string' ? url : url.url)?.clone(); }
  async put(url, response) { this.entries.set(url, response.clone()); }
}
class MemoryStorage {
  constructor() { this.entries = new Map(); }
  async open(name) { if (!this.entries.has(name)) this.entries.set(name, new MemoryCache()); return this.entries.get(name); }
  async keys() { return [...this.entries.keys()]; }
  async delete(name) { return this.entries.delete(name); }
}
const publicHeaders = {'x-khan-distribution': 'public', 'x-khan-offline': 'approved'};
function environment(plan, {maxReleases = 2, live = () => []} = {}) {
  const calls = [];
  const byBase = [...plan.releases.values()];
  const fetcher = async url => {
    calls.push(url);
    const path = new URL(url).pathname;
    for (const release of byBase) {
      if (path.startsWith(release.manifest.base_path)) {
        const file = release.files.get(path.slice(release.manifest.base_path.length));
        if (file) return new Response(file.bytes, {headers: {...publicHeaders, 'content-type': file.mediaType}});
      }
    }
    return new Response('missing', {status: 404});
  };
  const storage = new MemoryStorage();
  const cache = new OfflineReleaseCache({...options, namespace: 'webdist', storage, fetcher, maxReleases, liveClientUrls: async () => live()});
  return {cache, calls, storage, stage: release => cache.stage(release.manifestText, release.approvalText)};
}
const entryOf = release => origin + release.manifest.base_path + release.manifest.entrypoint;
const baseOf = release => `${origin}${release.manifest.base_path}dist/`;
async function loadThroughCache(env, release, clientRelease) {
  const loaderPath = release.manifest.assets.find(asset => /\/js\/loader\.[a-f0-9]{12}\.mjs$/.test('/' + asset.path)).path;
  const {loadWebPackage} = await import(pathToFileURL(join(DISTS, 'a', loaderPath.slice('dist/'.length))).href);
  let output = '';
  const loaded = await loadWebPackage({baseUrl: baseOf(release), output: chunk => { output += chunk; },
    fetch: async url => env.cache.respond(new Request(url), entryOf(clientRelease))});
  return {loaded, output, value: String(loaded.instance.call(release.call.name, release.call.args.map(BigInt)))};
}

test('update, rollback and mixed refusal on real dist bytes through OfflineReleaseCache', needDists, async () => {
  const plan = buildPlan(dists); const a = plan.releases.get('A'); const b = plan.releases.get('B'); const c = plan.releases.get('C');
  const env = environment(plan);
  assert.equal((await env.stage(a)).active, a.releaseId);
  assert.equal(env.calls.length, a.manifest.assets.length);
  const staged = env.calls.length;
  // offline start of A: loader over the cache, no further fetch
  const first = await loadThroughCache(env, a, a);
  assert.equal(first.value, '42'); assert.equal(first.loaded.package.build_id, a.buildId);
  // update to B: A stays retained and loadable
  const status = await env.stage(b);
  assert.deepEqual([status.active, status.releases.map(item => item.release_id)], [b.releaseId, [b.releaseId, a.releaseId]]);
  const afterB = env.calls.length;
  assert.equal(afterB - staged, b.manifest.assets.length);
  const second = await loadThroughCache(env, b, b);
  assert.equal(second.value, '43'); assert.equal(second.loaded.package.build_id, b.buildId);
  assert.equal((await loadThroughCache(env, a, a)).value, '42');
  // rollback to A and back
  assert.equal((await env.cache.rollback(a.releaseId)).active, a.releaseId);
  assert.equal((await env.cache.status()).entrypoint, entryOf(a).slice(origin.length));
  assert.equal((await loadThroughCache(env, a, a)).value, '42');
  assert.equal(env.calls.length, afterB, 'no release asset request after staging');
  // mixed refusal: an A client may not read B's Wasm; control: it can read A's
  const bWasm = b.manifest.assets.find(asset => asset.media_type === 'application/wasm');
  const aWasm = a.manifest.assets.find(asset => asset.media_type === 'application/wasm');
  assert.equal((await env.cache.respond(new Request(origin + a.manifest.base_path + aWasm.path), entryOf(a))).status, 200);
  await assert.rejects(env.cache.respond(new Request(origin + b.manifest.base_path + bWasm.path), entryOf(a)), {code: 'OFFLINE_MIXED'});
  await assert.rejects(loadThroughCache(env, b, a), {code: 'OFFLINE_MIXED'});
  await assert.rejects(env.cache.respond(new Request(origin + a.manifest.base_path + 'dist/js/unlisted.js'), entryOf(a)), {code: 'OFFLINE_REQUEST'});
  await assert.rejects(env.cache.respond(new Request(origin + c.manifest.base_path + c.manifest.entrypoint), entryOf(a)), {code: 'OFFLINE_INCOMPLETE'});
  // retention bound 2: staging C evicts the oldest, rollback to it is denied
  const before = await env.cache.status(); assert.deepEqual(before.releases.map(item => item.release_id), [a.releaseId, b.releaseId]);
  const staged3 = await env.stage(c);
  assert.deepEqual(staged3.releases.map(item => item.release_id), [c.releaseId, a.releaseId]);
  await assert.rejects(env.cache.rollback(b.releaseId), {code: 'OFFLINE_INCOMPLETE'});
  assert.equal((await loadThroughCache(env, c, c)).value, '44');
  // release id reuse for changed bytes is refused (identity is per build)
  const reused = resign(a, manifest => { manifest.assets = manifest.assets.filter(asset => asset.path !== a.bootPath); });
  await assert.rejects(env.cache.stage(reused.manifestText, reused.approvalText), {message: /release identity cannot be reused for changed assets/});
});
test('open document on the oldest release blocks eviction (OFFLINE_BUSY) and a stage mutant retains the last good release', needDists, async () => {
  const plan = buildPlan(dists); const a = plan.releases.get('A'); const b = plan.releases.get('B'); const c = plan.releases.get('C');
  const env = environment(plan, {live: () => [entryOf(a)]});
  await env.stage(a); await env.stage(b);
  await assert.rejects(env.stage(c), {code: 'OFFLINE_BUSY'});
  const status = await env.cache.status();
  assert.deepEqual([status.active, status.releases.map(item => item.release_id)], [b.releaseId, [b.releaseId, a.releaseId]]);
  assert.equal((await env.storage.keys()).length, 3, 'no staging cache of the refused update remains');
  // corrupt served Wasm: digest mismatch refuses and keeps the active release (control: the same release stages once the bytes are right)
  const bad = environment(plan); await bad.stage(a);
  const originalFetcher = bad.cache.fetcher;
  bad.cache.fetcher = async (url, init) => {
    const response = await originalFetcher(url, init);
    if (!url.endsWith('.wasm') || !url.includes(b.releaseId)) return response;
    const bytes = new Uint8Array(await response.arrayBuffer()); bytes[bytes.length - 1] ^= 1;
    return new Response(bytes, {headers: response.headers});
  };
  await assert.rejects(bad.stage(b), {code: 'OFFLINE_DIGEST'});
  assert.equal((await bad.cache.status()).active, a.releaseId);
  bad.cache.fetcher = originalFetcher;
  assert.equal((await bad.stage(b)).active, b.releaseId);
});
test('loader layer refuses what the offline layer admits (forged digest V004, self-consistent rewrite V010, foreign files OFFLINE_REQUEST/V011)', needDists, async () => {
  const plan = buildPlan(dists);
  const forged = plan.releases.get('MIX_FORGED'); const foreign = plan.releases.get('MIX_FOREIGN'); const selfConsistent = plan.releases.get('MIX_SELFC');
  const env = environment(plan);
  for (const release of [forged, selfConsistent, foreign]) await env.stage(release);
  // The retention bound keeps only the newest two, so stage and load one at a time.
  const one = async release => { const solo = environment(plan); await solo.stage(release); return loadThroughCache(solo, release, release); };
  await assert.rejects(one(forged), {code: 'V004'});
  // The offline layer answers the missing B Wasm path with OFFLINE_REQUEST (HTTP 503 in the service worker), which the loader reports as V011.
  await assert.rejects(one(foreign), {code: 'OFFLINE_REQUEST'});
  // The self-consistent rewrite passes per-asset checks (the loader runs it) and is refused by whole-dist verification.
  const solo = environment(plan); await solo.stage(selfConsistent);
  assert.equal((await loadThroughCache(solo, selfConsistent, selfConsistent)).value, '43', 'control: the loader alone admits this rewrite');
  const {validateWebManifest, verifyWebAssets} = await import(pathToFileURL(join(DISTS, 'a', readDist(join(DISTS, 'a')).webManifestPath)).href);
  const manifest = validateWebManifest(JSON.parse(selfConsistent.files.get('dist/khan.web.json').bytes.toString('utf8')));
  await assert.rejects(verifyWebAssets(manifest, async path => new Uint8Array(selfConsistent.files.get(`dist/${path}`).bytes)), {code: 'V010'});
  const honest = validateWebManifest(JSON.parse(plan.releases.get('B').files.get('dist/khan.web.json').bytes.toString('utf8')));
  await verifyWebAssets(honest, async path => new Uint8Array(plan.releases.get('B').files.get(`dist/${path}`).bytes)); // control: a real dist verifies
});

// --- fixture server logic --------------------------------------------------------------------------------------------------------
test('fixture server counts release requests, cuts the network and injects faults; a control proves each counter can move', needDists, async () => {
  const plan = buildPlan(dists); const a = plan.releases.get('A');
  const fixture = createOfflineServer({releases: plan.releases}); const port = await fixture.listen();
  const base = `http://127.0.0.1:${port}`;
  try {
    const wasm = a.manifest.assets.find(asset => asset.media_type === 'application/wasm');
    const url = `${base}${a.manifest.base_path}${wasm.path}`;
    const ok = await fetch(url);
    assert.equal(ok.status, 200); assert.equal(ok.headers.get('x-khan-distribution'), 'public'); assert.equal(ok.headers.get('content-type'), 'application/wasm');
    assert.equal(sha256(Buffer.from(await ok.arrayBuffer())), wasm.sha256);
    assert.equal(fixture.counters().served, 1);
    await fetch(`${base}/__ctl/net?state=cut`, {method: 'POST'});
    assert.equal((await fetch(url)).status, 503);
    assert.equal((await fetch(`${base}${a.manifest.base_path}nothing.js`)).status, 503); // cut first, even for undeclared paths
    assert.deepEqual([fixture.counters().refused, fixture.counters().served, fixture.counters().undeclared], [2, 1, 1]);
    await fetch(`${base}/__ctl/net?state=up`, {method: 'POST'});
    assert.equal((await fetch(`${base}${a.manifest.base_path}nothing.js`)).status, 404);
    assert.equal(fixture.counters().undeclared, 2);
    await fetch(`${base}/__ctl/fault?release=${a.releaseId}&kind=corrupt`, {method: 'POST'});
    const corrupt = Buffer.from(await (await fetch(url)).arrayBuffer());
    assert.notEqual(sha256(corrupt), wasm.sha256); assert.equal(fixture.counters().faulted, 1);
    await fetch(`${base}/__ctl/fault?release=${a.releaseId}&kind=access`, {method: 'POST'});
    assert.ok((await fetch(url)).headers.has('cf-access-authenticated-user-email'));
    await fetch(`${base}/__ctl/fault?release=${a.releaseId}&kind=missing`, {method: 'POST'});
    assert.equal((await fetch(url)).status, 404);
    assert.equal((await fetch(`${base}${a.manifest.base_path}${a.entry}`)).status, 200); // faults only hit Wasm
    assert.equal((await fetch(`${base}/__ctl/fault?release=${a.releaseId}&kind=bogus`, {method: 'POST'})).status, 400);
    assert.equal((await fetch(`${base}/__ctl/net?state=sideways`, {method: 'POST'})).status, 400);
    assert.equal((await fetch(`${base}/offline/releases/unknown/x`, {method: 'POST'})).status, 405);
  } finally { fixture.close(); }
});

// --- retained receipts -----------------------------------------------------------------------------------------------------------
test('retained offline update/rollback receipts are consistent and claim nothing', () => {
  const directory = new URL('../../evidence/web/offline-update/', import.meta.url);
  const index = JSON.parse(readFileSync(new URL('index.json', directory), 'utf8'));
  assert.equal(index.kind, 'khan-browser-offline-update-index');
  assert.equal(index.qualification, 'not-qualified');
  assert.equal(index.publication_authorized, false);
  assert.deepEqual(index.required_scenarios, SCENARIO_IDS);
  const files = readdirSync(directory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  assert.deepEqual(index.receipts.map(entry => entry.file).sort(), files);
  const gateIds = new Set(index.unmeasured_gates.map(gate => gate.id));
  for (const gate of UNMEASURED_GATES) assert.ok(gateIds.has(gate.id), `gate ${gate.id}`);
  for (const id of ['quota-denial', 'os-level-multi-tab', 'persistent-storage-eviction-under-pressure', 'safari-macos', 'safari-ios-and-other-ios-browsers', 'chrome-android', 'windows-hosts', 'production-access-protected-origin', 'https-origin']) assert.ok(gateIds.has(id), id);
  let measured = 0; let unmeasured = 0;
  for (const entry of index.receipts) {
    const receipt = JSON.parse(readFileSync(new URL(entry.file, directory), 'utf8'));
    assert.equal(receipt.kind, 'khan-browser-offline-update-receipt');
    assert.equal(receipt.qualification, 'not-qualified'); assert.equal(receipt.publication_authorized, false);
    assert.equal(receipt.status, entry.status); assert.equal(receipt.profile_id, entry.profile_id);
    assert.equal(receipt.inputs.compiler_sha256, index.compiler_sha256);
    assert.deepEqual(receipt.inputs.required_scenarios, SCENARIO_IDS);
    for (const key of ['a', 'b', 'c']) {
      assert.match(receipt.inputs.dists[key].build_id, /^[a-f0-9]{64}$/); assert.match(receipt.inputs.dists[key].manifest_sha256, /^[a-f0-9]{64}$/);
      assert.deepEqual(receipt.inputs.dists[key], {...receipt.inputs.dists[key], ...index.dists[key]});
    }
    assert.notEqual(receipt.inputs.dists.a.build_id, receipt.inputs.dists.b.build_id);
    assert.notEqual(receipt.inputs.releases.A.release_id, receipt.inputs.releases.B.release_id);
    assert.equal(receipt.inputs.releases.A.release_id, `r-${receipt.inputs.dists.a.build_id.slice(0, 12)}`);
    assert.ok(receipt.measured_at_utc && receipt.host && receipt.engine);
    if (receipt.status === 'unmeasured') {
      unmeasured++;
      assert.ok(receipt.reason, `${entry.file} lacks an observed reason`);
      for (const pass of Object.values(receipt.passes)) { assert.equal(pass.status, 'unmeasured'); assert.ok(pass.reason); assert.equal(pass.counts, undefined, 'an unmeasured pass must not carry counts'); assert.equal(pass.scenarios, undefined); }
      assert.ok(index.unmeasured_gates.some(gate => gate.id === receipt.profile_id && gate.kind === 'installed-but-not-runnable'), `${entry.file} is not listed as an unmeasured gate`);
      continue;
    }
    measured++;
    assert.ok(!index.unmeasured_gates.some(gate => gate.id === receipt.profile_id), `${entry.file} is measured yet listed as an unmeasured gate`);
    const passes = Object.entries(receipt.passes).filter(([, pass]) => pass.status !== 'unmeasured');
    assert.ok(passes.length >= 1, `${entry.file} claims a measurement without a measured pass`);
    for (const [name, pass] of passes) {
      const label = `${entry.file}/${name}`;
      assert.deepEqual(pass.scenarios.map(scenario => scenario.id), SCENARIO_IDS, label);
      assert.equal(pass.counts.passed + pass.counts.failed, pass.counts.cells, label);
      assert.equal(pass.counts.cells, SCENARIO_IDS.length, label);
      assert.equal(pass.counts.passed, pass.scenarios.filter(scenario => scenario.status === 'passed').length, label);
      assert.equal(pass.counts.failed, pass.failures.length, label);
      const checks = pass.scenarios.flatMap(scenario => scenario.checks);
      assert.equal(pass.counts.checks, checks.length, label);
      assert.equal(pass.counts.checks_passed, checks.filter(check => check.ok).length, label);
      assert.equal(pass.counts.checks_failed, checks.filter(check => !check.ok).length, label);
      for (const scenario of pass.scenarios) assert.equal(scenario.status === 'passed', scenario.checks.length > 0 && scenario.checks.every(check => check.ok), `${label}/${scenario.id} status disagrees with its checks`);
      assert.equal(pass.status, pass.counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures', label);
      assert.equal(pass.service_worker.scope, '/offline/'); assert.equal(pass.service_worker.module_worker_registered, true);
      // Zero release-asset requests after every network cut: every scenario's "server saw zero release requests" checks pass.
      const zero = checks.filter(check => /server saw zero release requests/.test(check.name));
      assert.equal(zero.length, 14, `${label} recorded ${zero.length} zero-request checks`);
      if (pass.status === 'observed-all-passed') assert.ok(zero.every(check => check.ok), label);
      assert.equal(pass.server_requests.undeclared, 0, `${label} requested an undeclared release path from the server`);
      assert.ok(pass.server_requests.refused_by_network_cut >= 1, `${label}: the network cut was never exercised`);
      assert.equal(pass.server_requests.release_requests_total, pass.server_requests.served + pass.server_requests.refused_by_network_cut + pass.server_requests.faulted + pass.server_requests.undeclared);
      const required = {update: 'update-to-release-b-with-open-a-document', rollback: 'rollback-to-release-a', mixed: 'mixed-version-refused-at-offline-layer'};
      for (const id of Object.values(required)) assert.ok(pass.scenarios.some(scenario => scenario.id === id), `${label} lacks ${id}`);
    }
    assert.equal(receipt.status, passes.every(([, pass]) => pass.status === 'observed-all-passed') ? 'observed-all-passed' : 'observed-with-failures');
  }
  assert.ok(measured >= 1);
  assert.ok(measured + unmeasured === index.receipts.length);
});
test('a receipt that counts a pass for an engine it never ran is rejected by the same rules', () => {
  const unmeasuredReceipt = {status: 'unmeasured', passes: {headless: {status: 'unmeasured', reason: 'x', counts: {passed: 12}}}};
  // control: the legitimate shape has no counts; the mutant has counts and so must be flagged by the receipt rule.
  const legitimate = {status: 'unmeasured', passes: {headless: {status: 'unmeasured', reason: 'x'}}};
  const flagged = receipt => Object.values(receipt.passes).some(pass => pass.counts !== undefined);
  assert.equal(flagged(legitimate), false);
  assert.equal(flagged(unmeasuredReceipt), true);
});
