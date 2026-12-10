import {registerOfflineRelease} from './offline-client.mjs';

// Runs inside a real browser page served by run-offline.mjs and posts one report back. The page registers the existing
// offline service worker once (scope /offline/, explicit approval), then drives every scenario by embedding each release
// entry in a same-origin iframe controlled by that worker and collecting the boot module's postMessage result. The server
// counts every request to /offline/releases/, so "offline" means the server observed zero release requests.
const SCOPE = '/offline/';
const NAMESPACE = 'khan-offline-update';
const MAX_RELEASES = 2;
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const describe = error => ({code: error?.code ?? null, name: error?.name ?? 'Error', message: String(error?.message ?? error).slice(0, 300), cleanup_errors: error?.cleanupErrors?.length ? error.cleanupErrors : undefined});
const ctl = {
  stats: async () => (await fetch('/__ctl/stats')).json(),
  net: async state => (await fetch(`/__ctl/net?state=${state}`, {method: 'POST'})).json(),
  fault: async (release, kind) => (await fetch(`/__ctl/fault?release=${release}&kind=${kind}`, {method: 'POST'})).json(),
  sw: async version => (await fetch(`/__ctl/sw?version=${version}`, {method: 'POST'})).json(),
};
const delta = (before, after) => ({total: after.total - before.total, served: after.served - before.served, refused: after.refused - before.refused, faulted: after.faulted - before.faulted, undeclared: after.undeclared - before.undeclared});
const results = [];
const check = (checks, name, observed, expected) => { checks.push({name, ok: JSON.stringify(observed) === JSON.stringify(expected), observed, expected}); };
const record = async (id, fn) => {
  const started = performance.now();
  try {
    const {checks, ...detail} = await fn();
    results.push({id, status: checks.length > 0 && checks.every(entry => entry.ok) ? 'passed' : 'failed', checks, ...detail, duration_ms: Math.round(performance.now() - started)});
  } catch (error) {
    results.push({id, status: 'failed', checks: [], exception: describe(error), duration_ms: Math.round(performance.now() - started)});
  }
};
const failure = async operation => {
  try { await operation(); return {code: 'none'}; } catch (error) { return {code: error?.code ?? error?.name ?? 'Error', message: String(error?.message ?? error).slice(0, 200)}; }
};

// --- frames: one same-origin iframe per release entry, results come back through postMessage ---------------------------------
const frames = new Set();
function waitMessage(frame, accept, timeoutMs) {
  return new Promise(resolve => {
    const done = value => { clearTimeout(timer); window.removeEventListener('message', listener); resolve(value); };
    const listener = event => { if (event.source === frame.contentWindow && event.origin === location.origin && accept(event.data)) done(event.data); };
    const timer = setTimeout(() => done({timeout: true}), timeoutMs);
    window.addEventListener('message', listener);
  });
}
/** `graceMs` is how long after the iframe `load` event a boot message may still arrive (a refused entry never sends one). */
async function openFrame(url, {graceMs = 8000} = {}) {
  const frame = document.createElement('iframe');
  document.querySelector('#frames').append(frame);
  frames.add(frame);
  const message = waitMessage(frame, data => data?.source === 'khan-offline-boot' && data.type === 'result', 30000);
  const refused = new Promise(resolve => frame.addEventListener('load', () => setTimeout(() => resolve({noBoot: true}), graceMs), {once: true}));
  frame.src = url;
  const outcome = await Promise.race([message, refused]);
  const document_ = frame.contentDocument;
  const entry = outcome.type === 'result' ? outcome : {boot_message: false};
  return {frame, result: entry, dom: {result_text: document_?.querySelector('#result')?.textContent ?? null, release_dataset: document_?.body?.dataset?.release ?? null, body_text: outcome.type === 'result' ? undefined : (document_?.body?.textContent ?? '').slice(0, 200)}, controlled: Boolean(frame.contentWindow?.navigator?.serviceWorker?.controller)};
}
let commandId = 0;
function command(entry, message, timeoutMs = 30000) {
  const id = ++commandId;
  const reply = waitMessage(entry.frame, data => data?.source === 'khan-offline-boot' && data.type === 'reply' && data.id === id, timeoutMs);
  entry.frame.contentWindow.postMessage({source: 'khan-offline-control', id, ...message}, location.origin);
  return reply;
}
async function closeFrames(except = []) {
  for (const frame of [...frames]) if (!except.includes(frame)) { frame.remove(); frames.delete(frame); }
  await sleep(400);
}

try {
  const environment = {
    user_agent: navigator.userAgent, secure_context: window.isSecureContext, cross_origin_isolated: window.crossOriginIsolated,
    service_worker_api: 'serviceWorker' in navigator, cache_storage_api: 'caches' in window,
  };
  if (!environment.service_worker_api) {
    await post({ok: true, environment, unmeasured: {phase: 'feature-detect', reason: 'navigator.serviceWorker is undefined in this engine/mode'}});
    throw new Error('stop');
  }
  const plan = await (await fetch('/offline/plan')).json();
  const {A, B, C} = plan;
  const entryUrl = release => location.origin + release.entry_path;
  const ids = status => status.releases.map(item => item.release_id);
  const cachePrefix = `khan-offline-v1:${location.origin}${SCOPE}:${NAMESPACE}:`;
  const cacheNames = async () => (await caches.keys()).filter(name => name.startsWith(cachePrefix)).sort();
  const registration = {manifestText: A.manifestText, approvalText: A.approvalText, basePath: SCOPE, namespace: NAMESPACE, workerUrl: '/offline/offline-service-worker.mjs', maxReleases: MAX_RELEASES};
  // Run result of a booted entry, checked against the release it was built from.
  const expectRun = (checks, label, entry, release) => {
    check(checks, `${label}: boot reported success with the expected value`, {ok: entry.result.ok, value: entry.result.value, build_id: entry.result.build_id}, {ok: true, value: release.expected, build_id: release.build_id});
    check(checks, `${label}: document shows the result and its build_id`, {result_text: entry.dom.result_text, release_dataset: entry.dom.release_dataset}, {result_text: release.expected, release_dataset: release.build_id});
    check(checks, `${label}: the loader fetched only khan.web.json and one listed Wasm module`, {count: entry.result.requested?.length, manifest: entry.result.requested?.[0]?.endsWith('/dist/khan.web.json'), wasm: release.wasm_paths.includes(entry.result.requested?.[1])}, {count: 2, manifest: true, wasm: true});
  };
  const zero = (checks, label, d) => check(checks, `${label}: server saw zero release requests`, d, {total: 0, served: 0, refused: 0, faulted: 0, undeclared: 0});

  // Register explicitly (public approval, module worker, scope /offline/). Failure here means the engine/mode cannot run the scenarios.
  let controller; let swInfo;
  try {
    controller = await registerOfflineRelease(registration);
    const reg = await navigator.serviceWorker.getRegistration(SCOPE);
    swInfo = {scope: new URL(reg.scope).pathname, script: new URL(reg.active.scriptURL).pathname, state: reg.active.state, module_worker_registered: true};
    for (let attempt = 0; attempt < 50 && !navigator.serviceWorker.controller; attempt++) await sleep(100);
    swInfo.page_controlled = Boolean(navigator.serviceWorker.controller);
  } catch (error) {
    await post({ok: true, environment, unmeasured: {phase: 'register', reason: `${error?.code ?? error?.name}: ${error?.message}`, error: describe(error)}});
    throw new Error('stop');
  }

  let frameA1; let frameB1;
  await record('register-and-stage-release-a', async () => {
    const checks = []; const before = await ctl.stats();
    const status = await controller.stage();
    const staged = await ctl.stats();
    check(checks, 'active release after staging', status.active, A.release_id);
    check(checks, 'retained releases', ids(status), [A.release_id]);
    check(checks, 'entrypoint', status.entrypoint, A.entry_path);
    check(checks, 'staging fetched each declared asset exactly once and nothing else', {served: delta(before, staged).served, refused: delta(before, staged).refused, undeclared: delta(before, staged).undeclared}, {served: A.asset_paths.length, refused: 0, undeclared: 0});
    frameA1 = await openFrame(entryUrl(A));
    expectRun(checks, 'release A entry in an iframe', frameA1, A);
    check(checks, 'iframe document is controlled by the service worker', frameA1.controlled, true);
    zero(checks, 'loading A after staging', delta(staged, await ctl.stats()));
    return {checks, service_worker: swInfo, release_id: A.release_id, build_id: A.build_id, assets: A.asset_paths.length, requested: frameA1.result.requested};
  });

  await record('offline-reload-release-a-zero-release-requests', async () => {
    const checks = []; await ctl.net('cut');
    // Control: the cut is effective, so a staging attempt of B now reaches the server and is refused.
    const beforeControl = await ctl.stats();
    const control = await failure(() => controller.stageRelease(B.manifestText, B.approvalText));
    const afterControl = await ctl.stats();
    check(checks, 'control: staging B while the network is cut fails', control.code, 'OFFLINE_RESPONSE');
    check(checks, 'control: the server refused exactly that one request', {served: delta(beforeControl, afterControl).served, refused: delta(beforeControl, afterControl).refused}, {served: 0, refused: 1});
    check(checks, 'control: failed staging left A active', (await controller.status()).active, A.release_id);
    const before = await ctl.stats();
    const reloaded = await openFrame(entryUrl(A));
    expectRun(checks, 'A entry reloaded offline', reloaded, A);
    const lazy = await command(reloaded, {cmd: 'load', release: A.release_id});
    check(checks, 'a lazy loadWebPackage on A base offline succeeds', {ok: lazy.ok, value: lazy.result?.value, build_id: lazy.result?.build_id}, {ok: true, value: A.expected, build_id: A.build_id});
    const d = delta(before, await ctl.stats());
    zero(checks, 'offline reload and lazy load of A', d);
    return {checks, server_delta_offline_load: d, control_refused_message: control.message};
  });

  await record('update-to-release-b-with-open-a-document', async () => {
    const checks = []; await ctl.net('up');
    const beforeStage = await ctl.stats();
    const status = await controller.stageRelease(B.manifestText, B.approvalText);
    const staged = await ctl.stats();
    check(checks, 'active release after update', status.active, B.release_id);
    check(checks, 'retained releases (new first)', ids(status), [B.release_id, A.release_id]);
    check(checks, 'staging B fetched each declared B asset exactly once and nothing for A', {served: delta(beforeStage, staged).served, a_requests: (staged.by_release[A.release_id]?.served ?? 0) - (beforeStage.by_release[A.release_id]?.served ?? 0), undeclared: delta(beforeStage, staged).undeclared}, {served: B.asset_paths.length, a_requests: 0, undeclared: 0});
    await ctl.net('cut');
    const before = await ctl.stats();
    frameB1 = await openFrame(entryUrl(B));
    expectRun(checks, 'B entry offline', frameB1, B);
    check(checks, 'still-open A document keeps its result and build_id', {result_text: frameA1.frame.contentDocument.querySelector('#result').textContent, release_dataset: frameA1.frame.contentDocument.body.dataset.release}, {result_text: A.expected, release_dataset: A.build_id});
    const lazyA = await command(frameA1, {cmd: 'load', release: A.release_id});
    check(checks, 'fresh lazy loadWebPackage on A base from the old A document succeeds offline (A retained)', {ok: lazyA.ok, value: lazyA.result?.value, build_id: lazyA.result?.build_id}, {ok: true, value: A.expected, build_id: A.build_id});
    zero(checks, 'B entry load and A lazy load', delta(before, await ctl.stats()));
    return {checks, release_id: B.release_id, build_id: B.build_id, assets: B.asset_paths.length, status_after: status};
  });

  await record('rollback-to-release-a', async () => {
    const checks = []; const before = await ctl.stats();
    const status = await controller.rollback(A.release_id);
    check(checks, 'active release after rollback', status.active, A.release_id);
    check(checks, 'retained releases (rolled-back first, B retained)', ids(status), [A.release_id, B.release_id]);
    check(checks, 'entrypoint', status.entrypoint, A.entry_path);
    const entryA = await openFrame(entryUrl(A));
    expectRun(checks, 'A entry offline after rollback', entryA, A);
    const entryB = await openFrame(entryUrl(B));
    expectRun(checks, 'B entry still loads offline (retained)', entryB, B);
    zero(checks, 'rollback, A reload and B reload', delta(before, await ctl.stats()));
    return {checks, status_after: status};
  });

  await record('mixed-version-refused-at-offline-layer', async () => {
    const checks = []; const before = await ctl.stats();
    const sample = async (entry, url) => { const reply = await command(entry, {cmd: 'fetch', url}); return reply.ok ? {status: reply.result.status, code: reply.result.text.split(':')[0]} : {error: reply.error ?? reply}; };
    const aWasm = A.wasm_paths[0]; const bWasm = B.wasm_paths[0];
    check(checks, 'control: A client fetches A wasm', (await sample(frameA1, location.origin + aWasm)).status, 200);
    check(checks, 'control: B client fetches B wasm', (await sample(frameB1, location.origin + bWasm)).status, 200);
    check(checks, 'A client fetching a B wasm asset', await sample(frameA1, location.origin + bWasm), {status: 503, code: 'OFFLINE_MIXED'});
    check(checks, 'B client fetching an A wasm asset', await sample(frameB1, location.origin + aWasm), {status: 503, code: 'OFFLINE_MIXED'});
    check(checks, 'A client fetching an unlisted path of A', await sample(frameA1, `${location.origin}${A.base_path}dist/js/unlisted.js`), {status: 503, code: 'OFFLINE_REQUEST'});
    check(checks, 'A client fetching an asset of a release that is not retained', await sample(frameA1, `${location.origin}${SCOPE}releases/r-ffffffffffff/index.ffffffffffff.html`), {status: 503, code: 'OFFLINE_INCOMPLETE'});
    check(checks, 'A client fetching an undeclared dependency outside the release', await sample(frameA1, `${location.origin}${SCOPE}descriptor/undeclared`), {status: 503, code: 'OFFLINE_REQUEST'});
    zero(checks, 'offline-layer mixed requests', delta(before, await ctl.stats()));
    return {checks};
  });

  await record('two-documents-spanning-update-coherent', async () => {
    const checks = []; const before = await ctl.stats();
    check(checks, 'both documents are open, on different releases, controlled by the same worker', {a: frameA1.controlled, b: frameB1.controlled, a_url: frameA1.frame.contentWindow.location.pathname, b_url: frameB1.frame.contentWindow.location.pathname}, {a: true, b: true, a_url: A.entry_path, b_url: B.entry_path});
    for (let round = 0; round < 2; round++) {
      const a = await command(frameA1, {cmd: 'load', release: A.release_id});
      const b = await command(frameB1, {cmd: 'load', release: B.release_id});
      check(checks, `round ${round}: A document loads only A`, {value: a.result?.value, build_id: a.result?.build_id}, {value: A.expected, build_id: A.build_id});
      check(checks, `round ${round}: B document loads only B`, {value: b.result?.value, build_id: b.result?.build_id}, {value: B.expected, build_id: B.build_id});
    }
    const aLoadsB = await command(frameA1, {cmd: 'load', release: B.release_id});
    const bLoadsA = await command(frameB1, {cmd: 'load', release: A.release_id});
    check(checks, 'A document loading B base is refused by the loader (HTTP 503 from the offline layer)', {ok: aLoadsB.ok, code: aLoadsB.error?.code}, {ok: false, code: 'V011'});
    check(checks, 'B document loading A base is refused by the loader (HTTP 503 from the offline layer)', {ok: bLoadsA.ok, code: bLoadsA.error?.code}, {ok: false, code: 'V011'});
    zero(checks, 'interleaved loads', delta(before, await ctl.stats()));
    return {checks, loader_refusal_messages: {a_loads_b: aLoadsB.error?.message, b_loads_a: bLoadsA.error?.message}};
  });
  await closeFrames();

  await record('corrupt-and-partial-updates-keep-active-release', async () => {
    const checks = []; const detail = {};
    const namesBefore = await cacheNames(); const stateBefore = await controller.status();
    const expectations = {corrupt: 'OFFLINE_DIGEST', missing: 'OFFLINE_RESPONSE', access: 'OFFLINE_POLICY', stall: 'OFFLINE_TIMEOUT'};
    await ctl.net('up');
    for (const [kind, expected] of Object.entries(expectations)) {
      await ctl.fault(C.release_id, kind);
      const before = await ctl.stats(); const started = performance.now();
      const error = await failure(() => controller.stageRelease(C.manifestText, C.approvalText));
      const d = delta(before, await ctl.stats());
      const status = await controller.status();
      check(checks, `${kind}: staging C fails with the expected code`, error.code, expected);
      check(checks, `${kind}: the server injected the fault`, d.faulted >= 1, true);
      check(checks, `${kind}: active release and retained list unchanged`, {active: status.active, retained: ids(status)}, {active: stateBefore.active, retained: ids(stateBefore)});
      check(checks, `${kind}: no partial staging cache remains`, await cacheNames(), namesBefore);
      detail[kind] = {code: error.code, message: error.message, duration_ms: Math.round(performance.now() - started), server_delta: d};
    }
    await ctl.fault(C.release_id, 'none'); await ctl.net('cut');
    const before = await ctl.stats();
    const entry = await openFrame(entryUrl(A));
    expectRun(checks, 'A entry still loads offline after the failed updates', entry, A);
    zero(checks, 'A reload after failed updates', delta(before, await ctl.stats()));
    return {checks, failures: detail};
  });

  await record('bounded-retention-eviction-and-busy', async () => {
    const checks = []; const detail = {};
    await closeFrames();
    const stateBefore = await controller.status();
    check(checks, 'precondition: A active, B retained, retention bound 2', {active: stateBefore.active, retained: ids(stateBefore), max: MAX_RELEASES}, {active: A.release_id, retained: [A.release_id, B.release_id], max: 2});
    await ctl.net('up');
    const liveB = await openFrame(entryUrl(B));
    expectRun(checks, 'an iframe on B (the release that would be evicted) is open', liveB, B);
    const namesBefore = await cacheNames();
    const busy = await failure(() => controller.stageRelease(C.manifestText, C.approvalText));
    const afterBusy = await controller.status();
    check(checks, 'staging C is blocked by the open B document', busy.code, 'OFFLINE_BUSY');
    check(checks, 'blocked update changed nothing and left no staging cache', {active: afterBusy.active, retained: ids(afterBusy), caches: (await cacheNames()).length}, {active: A.release_id, retained: [A.release_id, B.release_id], caches: namesBefore.length});
    await closeFrames();
    let status; let attempts = 0;
    // The worker sees a closed iframe only after the browser drops the client; wait for that, never retry a failure other than BUSY.
    for (;;) {
      attempts++;
      try { status = await controller.stageRelease(C.manifestText, C.approvalText); break; }
      catch (error) { if (error.code !== 'OFFLINE_BUSY' || attempts >= 15) throw error; await sleep(300); }
    }
    detail.stage_attempts_after_close = attempts;
    check(checks, 'staging C after B closed: C active, oldest (B) evicted', {active: status.active, retained: ids(status)}, {active: C.release_id, retained: [C.release_id, A.release_id]});
    check(checks, 'CacheStorage holds the state entry plus exactly the two retained releases', (await cacheNames()).length, 3);
    await ctl.net('cut');
    const before = await ctl.stats();
    check(checks, 'rollback to the evicted release is denied', (await failure(() => controller.rollback(B.release_id))).code, 'OFFLINE_INCOMPLETE');
    const entryA = await openFrame(entryUrl(A));
    const aFetchB = await command(entryA, {cmd: 'fetch', url: location.origin + B.wasm_paths[0]});
    check(checks, 'a B asset request after eviction answers OFFLINE_INCOMPLETE', {status: aFetchB.result?.status, code: aFetchB.result?.text?.split(':')[0]}, {status: 503, code: 'OFFLINE_INCOMPLETE'});
    const evicted = await openFrame(entryUrl(B), {graceMs: 2500});
    check(checks, 'navigating to the evicted B entry shows OFFLINE_INCOMPLETE and boots nothing', {boot: evicted.result.boot_message, text: evicted.dom.body_text?.split(':')[0]}, {boot: false, text: 'OFFLINE_INCOMPLETE'});
    const rolled = await controller.rollback(A.release_id);
    check(checks, 'rollback to A (retained) succeeds', {active: rolled.active, retained: ids(rolled)}, {active: A.release_id, retained: [A.release_id, C.release_id]});
    await closeFrames();
    const reloaded = await openFrame(entryUrl(A));
    expectRun(checks, 'A entry offline after eviction and rollback', reloaded, A);
    zero(checks, 'eviction-era offline requests', delta(before, await ctl.stats()));
    return {checks, ...detail};
  });

  await record('private-or-access-approval-refuses-registration', async () => {
    const checks = []; const countBefore = (await navigator.serviceWorker.getRegistrations()).length; const before = await ctl.stats();
    const mutate = patch => JSON.stringify({...JSON.parse(A.approvalText), ...patch});
    const control = await failure(async () => { await registerOfflineRelease(registration); });
    check(checks, 'control: the public approval registers (idempotently, same scope)', control.code, 'none');
    const countControl = (await navigator.serviceWorker.getRegistrations()).length;
    for (const [label, patch, code] of [['private audience + confidential', {audience: 'private-review', confidential: true}, 'OFFLINE_POLICY'], ['Access-protected', {access_protected: true}, 'OFFLINE_POLICY'], ['offline distribution not approved', {offline_distribution: false}, 'OFFLINE_POLICY'], ['manifest digest changed', {manifest_sha256: 'f'.repeat(64)}, 'OFFLINE_DIGEST']]) {
      check(checks, `${label}: registration refused`, (await failure(() => registerOfflineRelease({...registration, approvalText: mutate(patch)}))).code, code);
    }
    check(checks, 'refusals did not touch worker registrations', (await navigator.serviceWorker.getRegistrations()).length, countControl);
    zero(checks, 'policy refusals', delta(before, await ctl.stats()));
    return {checks, registrations_before: countBefore};
  });

  await record('service-worker-script-update-keeps-stale-control-coherent', async () => {
    const checks = []; const reg = await navigator.serviceWorker.getRegistration(SCOPE);
    const activeBefore = {script: new URL(reg.active.scriptURL).pathname, state: reg.active.state};
    const openDocument = await openFrame(entryUrl(A));
    await ctl.sw(2);
    const updateError = await failure(() => reg.update());
    for (let attempt = 0; attempt < 100 && !reg.waiting; attempt++) await sleep(100);
    check(checks, 'registration.update() fetched a changed worker script without error', updateError.code, 'none');
    check(checks, 'new worker waits (no skipWaiting takeover) while the old one stays active', {waiting: reg.waiting?.state ?? null, active: reg.active?.state}, {waiting: 'installed', active: 'activated'});
    check(checks, 'the page and the open document stay controlled by the old worker', {page: new URL(navigator.serviceWorker.controller.scriptURL).pathname, doc: openDocument.controlled}, {page: activeBefore.script, doc: true});
    const before = await ctl.stats();
    const stale = await openFrame(entryUrl(A));
    expectRun(checks, 'A entry offline under the stale control', stale, A);
    check(checks, 'offline commands still reach the old worker', (await controller.status()).active, A.release_id);
    zero(checks, 'offline load under stale control', delta(before, await ctl.stats()));
    await ctl.sw(1);
    return {checks, active_before: activeBefore};
  });
  await closeFrames();

  await record('wasm-bytes-under-base-paths-refused-at-offline-staging', async () => {
    const checks = []; const wrong = plan.MIX_WRONG_PATH; await ctl.net('up');
    const stateBefore = await controller.status(); const namesBefore = await cacheNames(); const before = await ctl.stats();
    const error = await failure(() => controller.stageRelease(wrong.manifestText, wrong.approvalText));
    check(checks, 'staging a release whose Wasm path does not carry the digest of its bytes is refused before any request', error.code, 'OFFLINE_SCHEMA');
    zero(checks, 'refused hybrid staging', delta(before, await ctl.stats()));
    check(checks, 'state and caches unchanged', {active: (await controller.status()).active, retained: ids(await controller.status()), caches: await cacheNames()}, {active: stateBefore.active, retained: ids(stateBefore), caches: namesBefore});
    return {checks, message: error.message};
  });

  await record('mixed-version-refused-at-loader-layer', async () => {
    const checks = []; const detail = {};
    // Stage with the network up (the only request phase), then cut it and load the entry: loading must add zero release requests.
    const stage = async release => {
      await closeFrames(); await ctl.net('up');
      let status; let attempts = 0;
      for (;;) {
        attempts++;
        try { status = await controller.stageRelease(release.manifestText, release.approvalText); break; }
        catch (error) { if (error.code !== 'OFFLINE_BUSY' || attempts >= 15) throw error; await sleep(300); }
      }
      await ctl.net('cut');
      return {status, before: await ctl.stats()};
    };
    // 1. Offline layer admits (path and bytes consistent), loader refuses the manifest digest.
    const forged = plan.MIX_FORGED;
    const forgedStage = await stage(forged);
    check(checks, 'forged-digest hybrid is admitted by the offline layer', {active: forgedStage.status.active}, {active: forged.release_id});
    const forgedEntry = await openFrame(entryUrl(forged));
    check(checks, 'forged-digest hybrid: loader refuses with V004 and the entry point never runs', {ok: forgedEntry.result.ok, executed: forgedEntry.result.executed, code: forgedEntry.result.error?.code, result_text: forgedEntry.dom.result_text, release_dataset: forgedEntry.dom.release_dataset}, {ok: false, executed: false, code: 'V004', result_text: 'refused', release_dataset: null});
    zero(checks, 'forged-digest hybrid load', delta(forgedStage.before, await ctl.stats()));
    detail.forged = {release_id: forged.release_id, claimed_build_id: forged.build_id, message: forgedEntry.result.error?.message};
    // 2. A self-consistent rewrite passes the loader's per-asset checks; whole-dist verification refuses it (V010).
    const selfConsistent = plan.MIX_SELFC;
    const selfStage = await stage(selfConsistent);
    const selfEntry = await openFrame(entryUrl(selfConsistent));
    check(checks, 'self-consistent rewrite: whole-dist verification refuses with V010', {ok: selfEntry.result.ok, executed: selfEntry.result.executed, verify_admitted: selfEntry.result.verify?.admitted, code: selfEntry.result.verify?.error?.code}, {ok: false, executed: false, verify_admitted: false, code: 'V010'});
    check(checks, 'self-consistent rewrite: the entry point never ran', {result_text: selfEntry.dom.result_text, release_dataset: selfEntry.dom.release_dataset}, {result_text: 'refused', release_dataset: null});
    zero(checks, 'self-consistent rewrite load', delta(selfStage.before, await ctl.stats()));
    detail.self_consistent = {release_id: selfConsistent.release_id, loader_alone: selfEntry.result.loader, verify: selfEntry.result.verify};
    // 3. B's manifest over A's files: B's Wasm paths are not in the release.
    const foreign = plan.MIX_FOREIGN;
    const foreignStage = await stage(foreign);
    const foreignEntry = await openFrame(entryUrl(foreign));
    check(checks, 'manifest-over-foreign-files: loader refuses with V011 and the entry point never runs', {ok: foreignEntry.result.ok, executed: foreignEntry.result.executed, code: foreignEntry.result.error?.code}, {ok: false, executed: false, code: 'V011'});
    const bWasmNames = B.asset_paths.filter(path => path.endsWith('.wasm'));
    const probes = [];
    for (const path of bWasmNames) probes.push((await command(foreignEntry, {cmd: 'fetch', url: `${location.origin}${foreign.base_path}${path}`})).result?.text?.split(':')[0]);
    check(checks, 'the offline layer answered each B Wasm path missing from the release with OFFLINE_REQUEST', probes, bWasmNames.map(() => 'OFFLINE_REQUEST'));
    zero(checks, 'manifest-over-foreign-files load', delta(foreignStage.before, await ctl.stats()));
    detail.foreign = {release_id: foreign.release_id, message: foreignEntry.result.error?.message};
    return {checks, ...detail};
  });

  // Release the page's registration and caches: nothing persists in a profile this run owns anyway.
  await closeFrames();
  const unregistered = await controller.unregister();
  for (const name of await cacheNames()) await caches.delete(name);
  const counts = {passed: results.filter(entry => entry.status === 'passed').length, failed: results.filter(entry => entry.status === 'failed').length, cells: results.length};
  const checkCount = results.reduce((total, entry) => total + entry.checks.length, 0);
  document.querySelector('#status').textContent = `done ${counts.passed}/${counts.cells}`;
  await post({ok: true, environment, service_worker: swInfo, unregistered, report: {results, counts, checks: checkCount}});
} catch (error) {
  if (error?.message !== 'stop') await post({ok: false, error: String(error?.stack ?? error)});
}
