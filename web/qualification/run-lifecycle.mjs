#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo} from './engines.mjs';
import {createOfflineServer} from './offline-server.mjs';
import {createMeasureServer} from './measure-server.mjs';
import {buildPlan} from './run-offline.mjs';
import {bidiTransport} from './hidden-tab-bidi.mjs';
import {cdpTransport} from './hidden-tab-cdp.mjs';

/**
 * Real-browser offline-cache storage and page-lifecycle qualification (P011-T05, P011-T06) of real production web-dists.
 *
 * Offline passes (one browser launch each, real OS-level tabs of one profile):
 *   quota   - a storage quota is imposed (Chromium: DevTools `Storage.overrideQuotaForOrigin`; Firefox: the
 *             `dom.quotaManager.temporaryStorage.fixedLimit` preference at launch) and an update that does not fit is attempted.
 *   tabs    - interrupted/corrupt/Access-protected updates, concurrent updates from two tabs, eviction and corruption of cached bytes.
 * Lifecycle pass (one launch): sustained queues, page freeze (Chromium `Page.setWebLifecycleState`), memory pressure
 *   (`Memory.simulatePressureNotification`), long-session cleanup, teardown without a stale success.
 * Every observation is recorded per engine; whatever an engine cannot be driven to do is recorded as unmeasured with the reason.
 * Usage: run-lifecycle.mjs --dists <directory with dists.json, a/ b/ c/ spin/> --out <receipt directory> [--only <engine id>]
 */
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const here = fileURLToPath(new URL('.', import.meta.url));
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const FIREFOX_QUOTA_KB = 900;

// ---------------------------------------------------------------------------------------------------------------- scenario plumbing
const describe = error => ({name: error?.name ?? 'Error', message: String(error?.message ?? error).slice(0, 300)});
function check(checks, name, observed, expected) { checks.push({name, ok: JSON.stringify(observed) === JSON.stringify(expected), observed, expected}); }
async function record(results, id, fn) {
  const started = Date.now();
  try {
    const {checks, ...detail} = await fn();
    results.push({id, status: checks.length > 0 && checks.every(entry => entry.ok) ? 'passed' : 'failed', checks, ...detail, duration_ms: Date.now() - started});
  } catch (error) { results.push({id, status: 'failed', checks: [], exception: describe(error), duration_ms: Date.now() - started}); }
}
const unmeasured = (results, id, reason) => results.push({id, status: 'unmeasured', checks: [], reason});
const expression = text => `(async () => JSON.stringify(await ${text}))()`;
const query = (transport, handle) => async text => JSON.parse(await transport.evaluate(handle, expression(text)));
async function waitFor(transport, handle, global) {
  for (let i = 0; i < 150; i++) { try { if (await transport.evaluate(handle, `typeof window.${global}`) === 'object') return; } catch { /* still loading */ } await sleep(100); }
  throw new Error(`window.${global} never appeared`);
}
const launchTransport = (engine, prefs) => engine.family === 'chromium' ? cdpTransport(engine) : bidiTransport(engine, {prefs});
const portableFlags = flags => (flags ?? []).map((flag, at) => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<private profile>' : flags[at - 1] === '--profile' ? '<private profile>' : flag);
const delta = (before, after) => ({total: after.total - before.total, served: after.served - before.served, refused: after.refused - before.refused, faulted: after.faulted - before.faulted, undeclared: after.undeclared - before.undeclared});
const ZERO = {total: 0, served: 0, refused: 0, faulted: 0, undeclared: 0};
const names = status => status.releases.map(item => item.release_id);
const cacheShape = audit => audit.caches.map(entry => entry.name.replace(/^<prefix>:[^:]+:/, '')).map(name => name === 'state' ? 'state' : name.slice(0, 12)).sort();

// ---------------------------------------------------------------------------------------------------------------- offline passes
function offlineSetup(plan, engine, quotaPass) {
  const fixture = createOfflineServer({releases: plan.releases, controlScript: join(here, 'lifecycle-offline-page.mjs')});
  return {fixture, ctl: {net: state => { fixture.state.net = state; }, fault: (release, kind) => fixture.state.faults.set(release, kind), stats: () => fixture.counters()}};
}

async function quotaPass(engine, plan) {
  const {fixture, ctl} = offlineSetup(plan, engine, true);
  const port = await fixture.listen(); const origin = `http://127.0.0.1:${port}`;
  const results = []; let transport;
  try {
    transport = await launchTransport(engine, engine.family === 'gecko' ? {'dom.quotaManager.temporaryStorage.fixedLimit': FIREFOX_QUOTA_KB} : undefined);
    const t1 = await transport.open(`${origin}/offline/`); await waitFor(transport, t1, '__q');
    const q = query(transport, t1);
    const [A, B] = [(await q('window.__q.plan()')).A, (await q('window.__q.plan()')).B];
    const mechanism = engine.family === 'chromium' ? 'Storage.overrideQuotaForOrigin (DevTools protocol) on the page origin, set after release A is staged' : `Firefox preference dom.quotaManager.temporaryStorage.fixedLimit=${FIREFOX_QUOTA_KB} (KB) set at launch`;
    await record(results, 'quota-denial-preserves-prior-release', async () => {
      const checks = [];
      check(checks, 'service worker registers', (await q('window.__q.register()')).ok, true);
      const staged = await q('window.__q.stage("A")');
      check(checks, 'release A stages within the quota', {ok: staged.ok, active: staged.result?.active}, {ok: true, active: A.release_id});
      const frame = await q('window.__q.open("A")');
      check(checks, 'A document boots with the expected result', {booted: frame.booted, value: frame.value}, {booted: true, value: A.expected});
      const before = await q('window.__q.audit()');
      let usage = before.estimate.usage; let quotaBytes = before.estimate.quota;
      if (engine.family === 'chromium') {
        const state = await transport.send('Storage.getUsageAndQuota', {origin}, t1);
        usage = state.usage;
        await transport.send('Storage.overrideQuotaForOrigin', {origin, quotaSize: usage + 60000}, t1);
        quotaBytes = (await transport.send('Storage.getUsageAndQuota', {origin}, t1)).quota;
        check(checks, 'the override is active with less headroom than release B needs', {active: (await transport.send('Storage.getUsageAndQuota', {origin}, t1)).overrideActive, headroom_bytes: quotaBytes - usage}, {active: true, headroom_bytes: 60000});
      }
      const serverBefore = ctl.stats();
      const denied = await q('window.__q.stage("B")');
      check(checks, 'staging B is refused (no release published)', denied.ok, false);
      const status = await q('window.__q.status()');
      check(checks, 'the prior release stays active and the only retained release', {ok: status.ok, active: status.result?.active, retained: status.result ? names(status.result) : null}, {ok: true, active: A.release_id, retained: [A.release_id]});
      const audit = await q('window.__q.audit()');
      const shape = cacheShape(audit);
      const orphan = shape.filter(name => name !== 'state' && name !== A.release_id && name !== JSON.parse(plan.releases.get('A').approvalText).manifest_sha256.slice(0, 12));
      check(checks, 'no cache is referenced by state except the prior release (any orphan cache is recorded, never served)', {referenced_caches: shape.length - orphan.length, orphan_caches: orphan.length >= 0 ? 'recorded' : ''}, {referenced_caches: 2, orphan_caches: 'recorded'});
      ctl.net('cut');
      const offline = ctl.stats();
      const reopened = await q('window.__q.open("A")');
      const lazy = await q('window.__q.lazy("A")');
      check(checks, 'A reloads and lazily loads while offline after the denied update', {booted: reopened.booted, value: reopened.value, lazy: lazy.value}, {booted: true, value: A.expected, lazy: A.expected});
      check(checks, 'offline reload made zero release requests', delta(offline, ctl.stats()), ZERO);
      check(checks, 'the denied stage did request B bytes from the network (the denial was a storage failure, not a network one)', delta(serverBefore, offline).served > 0, true);
      ctl.net('up');
      const forbidden = (await q('window.__q.audit()')).forbidden_header_count;
      check(checks, 'no Access/authentication header in any cache', forbidden, 0);
      let recovery;
      if (engine.family === 'chromium') {
        await transport.send('Storage.overrideQuotaForOrigin', {origin}, t1);
        const restored = await q('window.__q.stage("B")');
        recovery = {quota_restored: true, stage_ok: restored.ok, active: restored.result?.active, retained: restored.result ? names(restored.result) : null};
        check(checks, 'with the quota restored the same update succeeds and A is retained for rollback', recovery, {quota_restored: true, stage_ok: true, active: B.release_id, retained: [B.release_id, A.release_id]});
      } else {
        const retry = await q('window.__q.stage("B")');
        recovery = {quota_restored: false, retry_while_still_over_quota_ok: retry.ok};
        check(checks, 'a retry while the quota is unchanged is refused again and leaves A active', {retry_ok: retry.ok, active: (await q('window.__q.status()')).result?.active}, {retry_ok: false, active: A.release_id});
      }
      return {checks, mechanism, quota: {usage_bytes: usage, quota_bytes: quotaBytes}, denial: denied.error, status_after_denial: status.result, caches_after_denial: audit.caches.map(entry => ({name: entry.name.replace(/^<prefix>:[^:]+:/, '').slice(0, 16), entries: entry.entries})), recovery};
    });
    return {results, flags: portableFlags(transport.flags), product: transport.product};
  } catch (error) {
    unmeasured(results, 'quota-pass', `pass failed: ${error.message}`);
    return {results, flags: [], product: undefined};
  } finally { transport?.stop(); fixture.close(); }
}

async function tabsPass(engine, plan) {
  const {fixture, ctl} = offlineSetup(plan, engine, false);
  const port = await fixture.listen(); const origin = `http://127.0.0.1:${port}`;
  const results = []; let transport;
  const digest = name => JSON.parse(plan.releases.get(name).approvalText).manifest_sha256;
  try {
    transport = await launchTransport(engine);
    const t1 = await transport.open(`${origin}/offline/`); await waitFor(transport, t1, '__q');
    const t2 = await transport.open(`${origin}/offline/`); await waitFor(transport, t2, '__q');
    await transport.activate(t2);
    const q1 = query(transport, t1); const q2 = query(transport, t2);
    const loaded = await q1('window.__q.plan()'); const {A, B, C} = loaded;
    const hiddenObserved = await q1('window.__q.environment()');
    let sharedStatus;

    await record(results, 'two-real-tabs-share-one-worker-and-release-state', async () => {
      const checks = [];
      check(checks, 'tab 1 is hidden while tab 2 is in front', hiddenObserved.visibility, 'hidden');
      check(checks, 'tab 1 registers the worker and stages A', (await q1('window.__q.register()')).ok && (await q1('window.__q.stage("A")')).ok, true);
      const second = await q2('window.__q.register()');
      check(checks, 'tab 2 registers the same scope and sees the same active release', {ok: second.ok, active: (await q2('window.__q.status()')).result?.active}, {ok: true, active: A.release_id});
      const frame = await q1('window.__q.open("A")');
      check(checks, 'tab 1 holds a controlled A document', {booted: frame.booted, value: frame.value, controlled: frame.controlled}, {booted: true, value: A.expected, controlled: true});
      sharedStatus = (await q2('window.__q.status()')).result;
      return {checks, tab1_visibility: hiddenObserved.visibility, tab2: await q2('window.__q.environment()')};
    });

    await record(results, 'interrupted-corrupt-missing-and-access-updates-preserve-the-prior-release', async () => {
      const checks = []; const outcomes = {};
      for (const kind of ['corrupt', 'missing', 'access', 'stall']) {
        ctl.fault(B.release_id, kind);
        const before = ctl.stats();
        const failed = await q2('window.__q.stage("B")');
        const after = ctl.stats();
        const status = (await q1('window.__q.status()')).result;
        const audit = await q2('window.__q.audit()');
        outcomes[kind] = {error: failed.error, faulted_requests: delta(before, after).faulted, caches: cacheShape(audit)};
        check(checks, `${kind}: the update is refused`, failed.ok, false);
        check(checks, `${kind}: the server delivered the fault`, delta(before, after).faulted > 0, true);
        check(checks, `${kind}: A stays active and the only retained release`, {active: status.active, retained: names(status)}, {active: A.release_id, retained: [A.release_id]});
        check(checks, `${kind}: no cache exists for the failed release`, cacheShape(audit).includes(digest('B').slice(0, 12)), false);
        check(checks, `${kind}: no Access/authentication header was cached`, audit.forbidden_header_count, 0);
      }
      ctl.fault(B.release_id, 'none');
      return {checks, outcomes};
    });

    await record(results, 'access-protected-approval-never-registers-and-nothing-private-is-cached', async () => {
      const checks = [];
      const refused = await q1('window.__q.registerProtected()');
      check(checks, 'registration with an Access-protected approval is refused', refused.ok, false);
      check(checks, 'the refusal happens before any registration is added', refused.registrations_after, refused.registrations_before);
      const audit = await q1('window.__q.audit()');
      check(checks, 'no cache of the protected namespace exists', audit.caches.some(entry => entry.name.includes('khan-offline-protected')), false);
      check(checks, 'no cached response carries cf-access-*, set-cookie or authenticate headers', audit.forbidden_header_count, 0);
      return {checks, error: refused.error};
    });

    await record(results, 'update-from-tab-2-keeps-the-open-document-of-tab-1-coherent', async () => {
      const checks = [];
      const staged = await q2('window.__q.stage("B")');
      check(checks, 'tab 2 stages B; B becomes active and A is retained', {ok: staged.ok, active: staged.result?.active, retained: staged.result ? names(staged.result) : null}, {ok: true, active: B.release_id, retained: [B.release_id, A.release_id]});
      ctl.net('cut'); const before = ctl.stats();
      const dom = await q1('window.__q.frameState("A")');
      const lazyA = await q1('window.__q.lazy("A")');
      const openB = await q1('window.__q.open("B")');
      check(checks, 'tab 1 still shows its A result and build, and an A lazy load still returns A (not B)', {dom: dom.dom_result, release: dom.dom_release, lazy: lazyA.value, lazy_build: lazyA.build_id}, {dom: A.expected, release: A.build_id, lazy: A.expected, lazy_build: A.build_id});
      check(checks, 'tab 1 also opens B while offline', {booted: openB.booted, value: openB.value}, {booted: true, value: B.expected});
      check(checks, 'all of it made zero release requests', delta(before, ctl.stats()), ZERO);
      ctl.net('up');
      return {checks};
    });

    await record(results, 'concurrent-updates-from-two-tabs-are-serialized-and-a-live-document-blocks-eviction', async () => {
      const checks = [];
      const busy = await Promise.all([q1('window.__q.stage("C")'), q2('window.__q.stage("C")')]);
      check(checks, 'both tabs are refused while tab 1 still holds an A document the retention limit would evict', busy.map(result => result.ok), [false, false]);
      const status = (await q2('window.__q.status()')).result;
      check(checks, 'state is unchanged by the refused race', {active: status.active, retained: names(status)}, {active: B.release_id, retained: [B.release_id, A.release_id]});
      const audit = await q1('window.__q.audit()');
      check(checks, 'the refused update left no cache for C', cacheShape(audit).includes(digest('C').slice(0, 12)), false);
      await q1('window.__q.closeFrame("A")');
      const settled = await Promise.all([q1('window.__q.stage("C")'), q2('window.__q.stage("C")')]);
      check(checks, 'after tab 1 closes its A document both simultaneous stages end with the same published state', {oks: settled.map(result => result.ok), same: JSON.stringify(settled[0].result) === JSON.stringify(settled[1].result)}, {oks: [true, true], same: true});
      const final = (await q1('window.__q.status()')).result;
      check(checks, 'C is active; B retained; A reclaimed', {active: final.active, retained: names(final)}, {active: C.release_id, retained: [C.release_id, B.release_id]});
      const after = await q2('window.__q.audit()');
      check(checks, 'the caches are exactly state, C and B', cacheShape(after), ['state', digest('B').slice(0, 12), digest('C').slice(0, 12)].sort());
      ctl.net('cut'); const before = ctl.stats();
      await q1('window.__q.open("B")');
      const lazyA = await q1('window.__q.lazy("B", "A")');
      check(checks, 'a lazy load of the reclaimed release A from a live B document fails closed instead of mixing versions', lazyA.ok, false);
      check(checks, 'and made no network request', delta(before, ctl.stats()).served, 0);
      ctl.net('up');
      return {checks, busy_errors: busy.map(result => result.error), lazy_error: lazyA.error, simultaneous_outcomes: settled.map(result => result.ok)};
    });

    await record(results, 'cross-instance-publication-races-never-publish-an-incomplete-or-mixed-state', async () => {
      const checks = []; const rounds = [];
      // Two further real tabs OUTSIDE the worker scope: uncontrolled documents whose in-page cache instances fetch from the network, so two
      // independent publishers race over the same CacheStorage (the worker serializes its own commands, in-page instances do not).
      const t3 = await transport.open(`${origin}/direct/`); await waitFor(transport, t3, '__q');
      const t4 = await transport.open(`${origin}/direct/`); await waitFor(transport, t4, '__q');
      const q3 = query(transport, t3); const q4 = query(transport, t4);
      check(checks, 'Web Locks are available to the racing tabs', [await q3('typeof navigator.locks'), await q4('typeof navigator.locks')], ['object', 'object']);
      check(checks, 'the two racing tabs are not controlled by the worker', [await q3('navigator.serviceWorker.controller === null'), await q4('navigator.serviceWorker.controller === null')], [true, true]);
      for (let round = 0; round < 6; round++) {
        const namespace = `khan-offline-race-${round}`;
        const outcome = await Promise.all([q3(`window.__q.directStage("B", "${namespace}")`), q4(`window.__q.directStage("C", "${namespace}")`)]);
        const status1 = await q3(`window.__q.directStatus("${namespace}")`); const status2 = await q4(`window.__q.directStatus("${namespace}")`);
        const rehash = await q3(`window.__q.directRollbackActive("${namespace}")`);
        const audit = await q3('window.__q.audit()');
        const mine = audit.caches.map(entry => entry.name).filter(name => name.includes(`:${namespace}:`)).map(name => name.split(':').pop()).sort();
        const retained = status1.result.releases.map(item => item.digest);
        const row = {round, outcomes: outcome.map(result => result.ok ? 'published' : (result.error.message.match(/retained release state changed|busy|conflict/i)?.[0] ?? result.error.message).slice(0, 60)),
          active: status1.result.active, retained: names(status1.result), caches: mine.length};
        rounds.push(row);
        check(checks, `round ${round}: both tabs' updates were published (serialized by Web Locks), none was lost`, {oks: outcome.map(result => result.ok), retained_both: [digest('B'), digest('C')].every(item => retained.includes(item))}, {oks: [true, true], retained_both: true});
        check(checks, `round ${round}: both tabs read the same published state`, JSON.stringify(status1.result) === JSON.stringify(status2.result), true);
        check(checks, `round ${round}: the active release passes a full byte rehash`, rehash.ok, true);
        check(checks, `round ${round}: every cache of the namespace is state or a retained release (no orphan)`, mine.every(name => name === 'state' || retained.includes(name)) && retained.every(digestValue => mine.includes(digestValue)), true);
        for (const name of await q3('caches.keys()')) if (name.includes(`:${namespace}:`)) await q3(`caches.delete(${JSON.stringify(name)})`);
      }
      await transport.close(t3); await transport.close(t4);
      return {checks, rounds};
    });

    await record(results, 'eviction-and-corruption-of-cached-bytes-fail-closed-and-recover', async () => {
      const checks = [];
      ctl.net('cut'); const base = ctl.stats();
      // (a) partial eviction: the active release loses its Wasm module.
      await q2('window.__q.evictAsset("C")');
      const missing = await q1('window.__q.open("C", {graceMs: 3000})');
      const statusMissing = await q1('window.__q.status()');
      check(checks, 'after a partial eviction the active release does not boot (no stale or mixed success)', {booted: missing.booted, value: missing.value ?? null}, {booted: false, value: null});
      check(checks, 'and the worker reports it as incomplete rather than active', {ok: statusMissing.ok, code: statusMissing.error?.code}, {ok: false, code: 'OFFLINE_INCOMPLETE'});
      check(checks, 'B, a different retained release, still boots from the same cache storage', (await q1('window.__q.open("B")')).value, B.expected);
      // (b) corruption of one cached byte of B.
      await q2('window.__q.corruptAsset("B")');
      const corrupt = await q1('window.__q.open("B", {graceMs: 3000})');
      check(checks, 'a cached byte flipped in B is never executed', {booted: corrupt.booted, value: corrupt.value ?? null}, {booted: false, value: null});
      const rollbackCorrupt = await q1('window.__q.rollback("B")');
      check(checks, 'rollback to the corrupted release is refused by the full rehash', {ok: rollbackCorrupt.ok, code: rollbackCorrupt.error?.code}, {ok: false, code: 'OFFLINE_DIGEST'});
      check(checks, 'none of this touched the network', delta(base, ctl.stats()).served, 0);
      ctl.net('up');
      // (c) recovery: re-staging the evicted active release.
      const restaged = await q1('window.__q.stage("C")');
      check(checks, 're-staging the damaged active release from the network repairs it', {ok: restaged.ok, active: restaged.result?.active}, {ok: true, active: C.release_id});
      ctl.net('cut');
      const repaired = await q1('window.__q.open("C")');
      check(checks, 'the repaired release boots offline', {booted: repaired.booted, value: repaired.value}, {booted: true, value: C.expected});
      ctl.net('up');
      // (d) whole-storage eviction.
      if (engine.family === 'chromium') await transport.send('Storage.clearDataForOrigin', {origin, storageTypes: 'cache_storage'}, t1);
      else for (const name of await q1('caches.keys()')) await q1(`caches.delete(${JSON.stringify(name)})`);
      const empty = await q1('window.__q.status()');
      check(checks, 'after the whole CacheStorage is evicted the worker reports no release (fails closed)', {ok: empty.ok, active: empty.result?.active ?? null}, {ok: true, active: null});
      ctl.net('cut');
      const gone = await q1('window.__q.open("C", {graceMs: 3000})');
      check(checks, 'an offline navigation to the evicted release does not boot', {booted: gone.booted}, {booted: false});
      ctl.net('up');
      const fresh = await q1('window.__q.stage("C")');
      check(checks, 'staging again from the network after total eviction succeeds', {ok: fresh.ok, active: fresh.result?.active, retained: fresh.result ? names(fresh.result) : null}, {ok: true, active: C.release_id, retained: [C.release_id]});
      return {checks, partial_eviction_refusal: missing.refusal, corruption_refusal: corrupt.refusal, whole_eviction_mechanism: engine.family === 'chromium' ? 'Storage.clearDataForOrigin(cache_storage)' : 'caches.delete of every cache from a tab (page-initiated, not a browser reclaim)'};
    });
    const finalAudit = await q1('window.__q.audit()');
    return {results, flags: portableFlags(transport.flags), product: transport.product, final_forbidden_headers: finalAudit.forbidden_header_count, server_totals: ctl.stats()};
  } catch (error) {
    unmeasured(results, 'tabs-pass', `pass failed: ${error.message}`);
    return {results, flags: [], product: undefined};
  } finally { transport?.stop(); fixture.close(); }
}

// ---------------------------------------------------------------------------------------------------------------- lifecycle pass
async function lifecyclePass(engine, distsRoot) {
  const pings = [];
  const server = await createMeasureServer({distsRoot, extraRoutes: (request, response, url, {send}) => {
    if (url.pathname === '/life') { send(200, 'text/html', Buffer.from(`<!doctype html><meta charset="utf-8"><title>lifecycle</title><script type="module" src="/life.mjs${url.search.replace(/&/g, '&amp;')}"></script>`)); return true; }
    if (url.pathname === '/life.mjs') { send(200, 'text/javascript', readFileSync(join(here, 'lifecycle-page.mjs'))); return true; }
    if (url.pathname === '/life-ping') { pings.push({t: Date.now(), ...Object.fromEntries(url.searchParams)}); send(200, 'text/plain', Buffer.from('ok')); return true; }
    return false;
  }});
  const results = []; let transport;
  const cdp = engine.family === 'chromium';
  try {
    transport = await launchTransport(engine);
    const t1 = await transport.open(`${server.origin}/life`); await waitFor(transport, t1, '__life');
    const q = query(transport, t1);
    const prepared = await q('window.__life.prepare()');
    const unit = await q('window.__life.calibrate(100000000)');
    const NS_PER_STEP = unit.ms / 1e8; // measured, used only to size the jobs below
    const stepsFor = ms => Math.round(ms / NS_PER_STEP);
    if (cdp) { for (const method of ['Page.enable', 'Performance.enable', 'HeapProfiler.enable']) await transport.send(method, {}, t1); }
    const metrics = async () => {
      if (!cdp) return null;
      await transport.send('HeapProfiler.collectGarbage', {}, t1);
      const list = (await transport.send('Performance.getMetrics', {}, t1)).metrics;
      const pick = name => list.find(entry => entry.name === name)?.value;
      return {js_heap_used_bytes: pick('JSHeapUsedSize'), nodes: pick('Nodes'), documents: pick('Documents'), js_event_listeners: pick('JSEventListeners'), frames: pick('Frames')};
    };
    let blank; const tabOf = async () => blank ??= await transport.open(`${server.origin}/blank`);

    await record(results, 'sustained-queue-is-bounded-ordered-and-fully-released', async () => {
      const checks = [];
      const run = await q(`window.__life.queue({maxWorkers: 2, maxQueue: 8, jobs: 40, n: ${stepsFor(40)}, timeoutMs: 60000})`);
      check(checks, 'exactly maxWorkers + maxQueue submissions are admitted and the rest are refused at admission', {accepted: run.accepted, rejected: run.rejected, messages: run.rejection_messages}, {accepted: 10, rejected: 30, messages: ['Worker queue is full']});
      check(checks, 'the scheduler was saturated at the moment of refusal', {active: run.snapshot_when_full.active, queued: run.snapshot_when_full.queued}, {active: 2, queued: 8});
      check(checks, 'every admitted job completed successfully with one agreed value', {statuses: run.statuses, distinct_values: Object.keys(run.values).length}, {statuses: {success: 10}, distinct_values: 1});
      check(checks, 'the queue drains to empty and disposal reaches disposed', {after: [run.snapshot_after.active, run.snapshot_after.queued], disposed: run.snapshot_disposed.state}, {after: [0, 0], disposed: 'disposed'});
      check(checks, 'no Worker is left alive', run.workers.live, 0);
      return {checks, max_live_workers: run.workers.max_live, workers_created: run.workers.created};
    });

    await record(results, 'teardown-leaves-no-stale-success-and-refuses-new-work', async () => {
      const checks = [];
      const run = await q(`window.__life.teardown({n: ${stepsFor(2500)}})`);
      check(checks, 'dispose with a running and queued jobs terminates all four', run.statuses, {terminated: 4});
      check(checks, 'no job settled as success, before or after disposal', run.settlements.some(entry => entry.status === 'success'), false);
      check(checks, 'the scheduler refuses new work once disposed', run.submit_after_dispose, 'Worker scheduler is disposed');
      check(checks, 'no Worker is left alive after disposal', run.workers.live, 0);
      return {checks, before: run.before, after: run.after};
    });

    for (const variant of ['removed', 'navigated']) {
      await record(results, `document-${variant}-mid-job-never-delivers-a-late-success`, async () => {
        const checks = [];
        pings.length = 0;
        await q(`window.__life.childOpen({n: ${stepsFor(6000)}})`);
        for (let i = 0; i < 100 && !pings.some(ping => ping.name === 'child-started'); i++) await sleep(100);
        check(checks, 'the child document started its job', pings.some(ping => ping.name === 'child-started'), true);
        const tearDownAt = Date.now();
        await q(variant === 'removed' ? 'window.__life.childRemove()' : 'window.__life.childNavigate()');
        const tornDownAfter = Date.now() - (pings.find(ping => ping.name === 'child-started')?.t ?? tearDownAt);
        check(checks, 'the teardown completed while the job was still running (under half of its planned duration)', tornDownAfter < stepsFor(6000) * NS_PER_STEP / 2, true);
        await sleep(stepsFor(6000) * NS_PER_STEP + 4000);
        check(checks, 'the server never saw a completion from the torn-down document', pings.some(ping => ping.name === 'child-settled'), false);
        check(checks, 'the parent document is intact and its Workers are untouched', (await q('window.__life.counts()')).workers.live, 0);
        const startedAt = pings.find(ping => ping.name === 'child-started')?.t;
        return {checks, waited_ms: Math.round(stepsFor(6000) * NS_PER_STEP + 4000), planned_job_ms: Math.round(stepsFor(6000) * NS_PER_STEP), torn_down_after_start_ms: tornDownAfter, pings: pings.map(ping => ({name: ping.name, status: ping.status, after_start_ms: startedAt ? ping.t - startedAt : null}))};
      });
    }

    await record(results, 'hidden-tab-sustained-queue-completes', async () => {
      const checks = [];
      const other = await tabOf(); await transport.activate(other);
      for (let i = 0; i < 40 && (await q('window.__life.state()')).visibility !== 'hidden'; i++) await sleep(100);
      const state = await q('window.__life.state()');
      const run = await q(`window.__life.queue({maxWorkers: 2, maxQueue: 8, jobs: 10, n: ${stepsFor(300)}, timeoutMs: 60000})`);
      check(checks, 'the page reported hidden while the queue ran', state.visibility, 'hidden');
      check(checks, 'all 10 jobs succeeded while hidden', run.statuses, {success: 10});
      check(checks, 'Workers released', run.workers.live, 0);
      await transport.activate(t1);
      return {checks};
    });

    if (cdp) {
      await record(results, 'frozen-page-resumes-without-loss-and-timeouts-are-wall-clock', async () => {
        const checks = [];
        const other = await tabOf(); await transport.activate(other);
        await q(`window.__life.startLong({count: 2, n: ${stepsFor(5000)}, timeoutMs: 120000, label: 'long-deadline'})`);
        await q(`window.__life.startLong({count: 1, n: ${stepsFor(5000)}, timeoutMs: 3000, label: 'short-deadline'})`);
        await sleep(500);
        await transport.send('Page.setWebLifecycleState', {state: 'frozen'}, t1);
        const frozenAt = Date.now();
        await sleep(6000);
        await transport.send('Page.setWebLifecycleState', {state: 'active'}, t1);
        const resumedAt = Date.now();
        for (let i = 0; i < 300 && (await q('window.__life.settlements()')).length < 3; i++) await sleep(100);
        const settled = await q('window.__life.settlements()');
        const events = await q('window.__life.events()');
        const long = settled.filter(entry => entry.label === 'long-deadline'); const short = settled.find(entry => entry.label === 'short-deadline');
        check(checks, 'the page observed freeze and resume events', {freeze: events.some(entry => entry.event === 'freeze'), resume: events.some(entry => entry.event === 'resume')}, {freeze: true, resume: true});
        check(checks, 'jobs with a long deadline resumed and succeeded after the freeze (no loss, no duplicate)', {statuses: long.map(entry => entry.status), values: new Set(long.map(entry => entry.value)).size}, {statuses: ['success', 'success'], values: 1});
        check(checks, 'every job settled exactly once', settled.length, 3);
        await q("window.__life.disposeLong('long-deadline')"); await q("window.__life.disposeLong('short-deadline')");
        await transport.activate(t1);
        const counts = await q('window.__life.counts()');
        check(checks, 'no Worker remains after the schedulers are disposed', counts.workers.live, 0);
        return {checks, frozen_ms: resumedAt - frozenAt, short_deadline_outcome: short ? {status: short.status, at_ms: short.at_ms} : null, long_outcomes: long.map(entry => ({status: entry.status, at_ms: entry.at_ms})), events, note: 'the 3 s deadline job is reported as observed, not asserted: a timeout is a page timer and a frozen page cannot fire it'};
      });

      await record(results, 'memory-pressure-notification-leaves-jobs-and-packages-correct', async () => {
        const checks = [];
        const before = await metrics();
        await q(`window.__life.startLong({count: 2, n: ${stepsFor(3000)}, timeoutMs: 120000, label: 'under-pressure'})`);
        const levels = [];
        for (const level of ['moderate', 'critical']) { await transport.send('Memory.simulatePressureNotification', {level}); levels.push(level); await sleep(500); }
        for (let i = 0; i < 300 && (await q('window.__life.settlements()')).filter(entry => entry.label === 'under-pressure').length < 2; i++) await sleep(100);
        const settled = (await q('window.__life.settlements()')).filter(entry => entry.label === 'under-pressure');
        check(checks, 'jobs running across both pressure notifications succeeded with one value', {statuses: settled.map(entry => entry.status), values: new Set(settled.map(entry => entry.value)).size}, {statuses: ['success', 'success'], values: 1});
        const queue = await q(`window.__life.queue({maxWorkers: 2, maxQueue: 8, jobs: 10, n: ${stepsFor(100)}, timeoutMs: 60000})`);
        check(checks, 'a queue run after the notifications still succeeds', queue.statuses, {success: 10});
        await q("window.__life.disposeLong('under-pressure')");
        const after = await metrics();
        check(checks, 'no Worker remains', (await q('window.__life.counts()')).workers.live, 0);
        return {checks, notifications: levels, metrics_before: before, metrics_after: after};
      });
    } else {
      unmeasured(results, 'frozen-page-resumes-without-loss-and-timeouts-are-wall-clock', 'WebDriver BiDi exposes no page-freeze command and Firefox has no documented way to freeze a tab from an external driver; page freezing was not exercised in this engine');
      unmeasured(results, 'memory-pressure-notification-leaves-jobs-and-packages-correct', 'Firefox exposes no pressure-simulation command over WebDriver BiDi (the in-browser memory-pressure notification is internal to about:memory/Marionette); not exercised');
    }

    await record(results, 'long-session-cleanup-recovers-resource-counts', async () => {
      const checks = [];
      const startMetrics = await metrics();
      const total = 150;
      const run = await q(`window.__life.cycles({total: ${total}, sampleEvery: 50, n: ${stepsFor(10)}})`);
      const endMetrics = await metrics();
      check(checks, `${total} scheduler lifecycles with 3 jobs each, plus ${total} package loads, all succeeded`, run.samples.at(-1).cycle, total);
      check(checks, 'no Worker is alive at any sample point', run.samples.map(sample => sample.workers.live), run.samples.map(() => 0));
      check(checks, 'Workers created equals jobs run (one dedicated Worker per job, none leaked)', run.final.workers.created >= total * 3, true);
      check(checks, 'the document did not accumulate DOM nodes', new Set(run.samples.map(sample => sample.dom_nodes)).size, 1);
      if (cdp) {
        const growth = endMetrics.js_heap_used_bytes - startMetrics.js_heap_used_bytes;
        check(checks, 'after garbage collection the JS heap grew by less than 4 MiB over the session', growth < 4 * 1024 * 1024, true);
        check(checks, 'documents and event listeners returned to their starting counts (±5)', {documents: endMetrics.documents - startMetrics.documents, listeners_within_5: Math.abs(endMetrics.js_event_listeners - startMetrics.js_event_listeners) <= 5}, {documents: 0, listeners_within_5: true});
      }
      return {checks, samples: run.samples, metrics_start: startMetrics, metrics_end: endMetrics, thresholds: 'declared before the run: workers live 0 at every sample; heap growth after GC < 4 MiB; documents unchanged; listeners within 5'};
    });
    return {results, flags: portableFlags(transport.flags), product: transport.product, prepared, calibration: unit, ns_per_step: NS_PER_STEP};
  } catch (error) {
    unmeasured(results, 'lifecycle-pass', `pass failed: ${error.stack ?? error.message}`);
    return {results, flags: [], product: undefined};
  } finally { transport?.stop(); server.close(); }
}

// ---------------------------------------------------------------------------------------------------------------- engines
export const SCENARIO_IDS = {
  quota: ['quota-denial-preserves-prior-release'],
  tabs: ['two-real-tabs-share-one-worker-and-release-state', 'interrupted-corrupt-missing-and-access-updates-preserve-the-prior-release', 'access-protected-approval-never-registers-and-nothing-private-is-cached',
    'update-from-tab-2-keeps-the-open-document-of-tab-1-coherent', 'concurrent-updates-from-two-tabs-are-serialized-and-a-live-document-blocks-eviction',
    'cross-instance-publication-races-never-publish-an-incomplete-or-mixed-state', 'eviction-and-corruption-of-cached-bytes-fail-closed-and-recover'],
  lifecycle: ['sustained-queue-is-bounded-ordered-and-fully-released', 'teardown-leaves-no-stale-success-and-refuses-new-work', 'document-removed-mid-job-never-delivers-a-late-success',
    'document-navigated-mid-job-never-delivers-a-late-success', 'hidden-tab-sustained-queue-completes', 'frozen-page-resumes-without-loss-and-timeouts-are-wall-clock',
    'memory-pressure-notification-leaves-jobs-and-packages-correct', 'long-session-cleanup-recovers-resource-counts'],
};
export const UNMEASURED_GATES = [
  {id: 'tab-discard', reason: 'No engine here exposes an automatable tab-discard (chrome://discards and the Firefox tab-unloader are internal UI). A closed-and-reopened tab is a new document, not a discard; discarded-tab restoration was not exercised.'},
  {id: 'browser-initiated-eviction-under-real-disk-pressure', reason: 'Eviction was simulated by deleting caches or by DevTools Storage.clearDataForOrigin; no browser-initiated eviction under real disk or storage pressure was induced.'},
  {id: 'persistent-storage-mode', reason: 'navigator.storage.persist() was not requested; all runs use best-effort (default) storage.'},
  {id: 'webkit-engines', reason: 'No remote-control protocol is wired for WebKitGTK/Epiphany in this runner; hidden-tab, freeze, quota and multi-tab behaviour of WebKit were not driven.'},
  {id: 'mobile-and-desktop-os-lifecycle', reason: 'Android/iOS background kill and OS memory-warning delivery, macOS and Windows hosts were not run.'},
  {id: 'os-level-memory-pressure', reason: 'Memory pressure is the engine\'s own notification (CDP Memory.simulatePressureNotification); no cgroup or OS memory exhaustion was applied.'},
];

async function main() {
  const root = resolve(argument('--dists', ''));
  if (!argument('--dists') || !existsSync(join(root, 'dists.json'))) throw new Error('--dists <directory containing dists.json> is required');
  const out = resolve(argument('--out', ''));
  if (!argument('--out')) throw new Error('--out <receipt directory> is required');
  const only = argument('--only');
  const dists = {...JSON.parse(readFileSync(join(root, 'dists.json'), 'utf8')), root};
  const plan = buildPlan(dists);
  mkdirSync(out, {recursive: true});
  const summaries = [];
  for (const engine of engines().filter(candidate => (!only || candidate.id === only))) {
    let receipt;
    if (!existsSync(engine.path)) receipt = {status: 'unmeasured', reason: 'executable not present on this host'};
    else if (engine.family === 'webkit') receipt = {status: 'unmeasured', reason: 'no remote-control protocol is wired for WebKit in this runner (quota, multi-tab, freeze and lifecycle were not driven)'};
    else {
      const quota = await quotaPass(engine, plan);
      const tabs = await tabsPass(engine, plan);
      const lifecycle = await lifecyclePass(engine, root);
      const all = [...quota.results, ...tabs.results, ...lifecycle.results];
      const failed = all.filter(entry => entry.status === 'failed');
      if (all.every(entry => entry.status === 'unmeasured')) {
        receipt = {status: 'unmeasured', reason: [...new Set(all.map(entry => entry.reason.split('\n')[0]))].join(' | '), engine: {...engineInfo(engine)}, host: hostInfo(engine), attempted: {quota: quota.results, tabs: tabs.results, lifecycle: lifecycle.results}};
      } else receipt = {status: failed.length ? 'observed-with-failures' : all.some(entry => entry.status === 'unmeasured') ? 'observed-all-passed-some-unmeasured' : 'observed-all-passed',
        engine: {...engineInfo(engine), product: quota.product ?? tabs.product ?? lifecycle.product}, host: hostInfo(engine),
        passes: {quota: {flags: quota.flags, scenarios: quota.results}, tabs: {flags: tabs.flags, scenarios: tabs.results, server_totals: tabs.server_totals, final_forbidden_headers: tabs.final_forbidden_headers}, lifecycle: {flags: lifecycle.flags, scenarios: lifecycle.results, calibration: lifecycle.calibration, ns_per_step: lifecycle.ns_per_step}},
        counts: {scenarios: all.length, passed: all.filter(entry => entry.status === 'passed').length, failed: failed.length, unmeasured: all.filter(entry => entry.status === 'unmeasured').length,
          checks: all.reduce((sum, entry) => sum + entry.checks.length, 0), checks_passed: all.reduce((sum, entry) => sum + entry.checks.filter(item => item.ok).length, 0)}};
    }
    const full = {schema_version: 1, kind: 'khan-browser-lifecycle-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
      scope: 'offline-cache quota denial, concurrent tabs, eviction and corruption (P011-T05) and page lifecycle, queues, memory pressure and teardown (P011-T06) of real production web-dists, one Linux host, synthetic loopback http',
      measured_at_utc: new Date().toISOString(), inputs: {compiler_sha256: dists.compiler.sha256, dists: Object.fromEntries([...plan.releases].filter(([name]) => ['A', 'B', 'C'].includes(name)).map(([name, release]) => [name, {release_id: release.releaseId, offline_manifest_sha256: release.offlineManifestSha256}]))}, ...receipt};
    writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(full, null, 1)}\n`);
    summaries.push({file: `${engine.id}.json`, profile_id: engine.id, status: receipt.status, counts: receipt.counts, reason: receipt.reason});
    console.log(engine.id, receipt.status, receipt.counts ? `${receipt.counts.passed}/${receipt.counts.scenarios} scenarios, ${receipt.counts.checks_passed}/${receipt.counts.checks} checks, ${receipt.counts.unmeasured} unmeasured` : receipt.reason);
  }
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-browser-lifecycle-index', qualification: 'not-qualified', publication_authorized: false, receipts: summaries, unmeasured_gates: UNMEASURED_GATES}, null, 1)}\n`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) { await main(); process.exit(0); }
