import {spawn} from 'node:child_process';
import {mkdtemp, mkdir, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createOfflineFixtureServer} from './offline-fixture-server.mjs';

// Drives an actual Chrome (headed by default) over CDP against the synthetic loopback offline fixture only.
// It uses a fresh private profile, never an installed signed-in profile, and registers the service worker only
// on this 127.0.0.1 public-approved fixture origin. It qualifies nothing beyond what the recorded steps observed.
const SCOPE = '/offline/';
const LIMIT = 1024 * 1024;

class Cdp {
  constructor(socket) {
    this.socket = socket; this.next = 1; this.pending = new Map(); this.listeners = new Set();
    socket.addEventListener('message', event => {
      if (typeof event.data !== 'string' || event.data.length > 16 * LIMIT) { this.fail(new Error('CDP message budget exceeded')); socket.close(); return; }
      const message = JSON.parse(event.data);
      if (message.id) {
        const pending = this.pending.get(message.id); if (!pending) return;
        this.pending.delete(message.id); clearTimeout(pending.timer);
        message.error ? pending.reject(new Error(`${pending.method}: ${message.error.message}`)) : pending.resolve(message.result);
      } else for (const listener of this.listeners) listener(message);
    });
    socket.addEventListener('close', () => this.fail(new Error('browser connection ended')));
  }
  fail(error) { for (const pending of this.pending.values()) { clearTimeout(pending.timer); pending.reject(error); } this.pending.clear(); }
  send(method, params = {}, sessionId, timeoutMs = 20000) {
    return new Promise((resolve, reject) => {
      const id = this.next++;
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`CDP timeout: ${method}`)); }, timeoutMs);
      this.pending.set(id, {resolve, reject, timer, method});
      this.socket.send(JSON.stringify({id, method, params, ...(sessionId ? {sessionId} : {})}));
    });
  }
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

async function launch({browser, headed, noSandbox}) {
  if (headed && !process.env.DISPLAY && !process.env.WAYLAND_DISPLAY) {
    throw new Error('OFFLINE_BROWSER_NO_DISPLAY: headed browser requested but no DISPLAY/WAYLAND_DISPLAY exists; run under a display server or xvfb-run, never silently fall back to headless');
  }
  const profile = await mkdtemp(join(tmpdir(), 'khan-offline-browser-'));
  const flags = [...(headed ? [] : ['--headless=new']), '--disable-background-networking', '--disable-component-update', '--disable-sync',
    '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--metrics-recording-only', '--disable-popup-blocking',
    '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
    // Non-loopback traffic fails closed at a dead proxy; the synthetic fixture needs only loopback.
    '--proxy-server=http://127.0.0.1:9', '--proxy-bypass-list=<-loopback>;127.0.0.1;[::1]',
    `--user-data-dir=${profile}`, ...(noSandbox ? ['--no-sandbox'] : []), 'about:blank'];
  const child = spawn(browser, flags, {stdio: ['ignore', 'pipe', 'pipe']});
  const closed = new Promise(resolve => { child.once('close', resolve); child.once('error', resolve); });
  let bytes = 0;
  const endpoint = await new Promise((resolve, reject) => {
    let stderr = '';
    child.stdout.on('data', chunk => { bytes += chunk.length; });
    child.stderr.on('data', chunk => {
      bytes += chunk.length; if (bytes > 8 * LIMIT) { child.kill('SIGKILL'); reject(new Error('browser output budget exceeded')); return; }
      stderr = (stderr + chunk).slice(-8192);
      const match = stderr.match(/DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[\w-]+)/);
      if (match) resolve(match[1]);
    });
    child.once('error', error => reject(new Error(`browser could not start: ${error.code ?? error.message}`)));
    child.once('close', () => reject(new Error('browser exited before DevTools opened')));
  });
  const socket = new WebSocket(endpoint);
  await new Promise((resolve, reject) => { socket.addEventListener('open', resolve, {once: true}); socket.addEventListener('error', () => reject(new Error('DevTools unavailable')), {once: true}); });
  const cdp = new Cdp(socket);
  return {cdp, child, flags, profile, version: await cdp.send('Browser.getVersion'),
    async close() {
      socket.close();
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      await closed;
      await rm(profile, {recursive: true, force: true, maxRetries: 3});
    }};
}

async function openPage(cdp, url) {
  const {targetId} = await cdp.send('Target.createTarget', {url: 'about:blank'});
  const {sessionId} = await cdp.send('Target.attachToTarget', {targetId, flatten: true});
  const events = [];
  cdp.listeners.add(message => { if (message.sessionId === sessionId && events.length < 4000) events.push(message); });
  for (const domain of ['Page', 'Runtime', 'Network']) await cdp.send(`${domain}.enable`, {}, sessionId);
  const page = {targetId, sessionId, events, url: null,
    async evaluate(expression, {awaitPromise = true} = {}) {
      const result = await cdp.send('Runtime.evaluate', {expression, awaitPromise, returnByValue: true, userGesture: true}, sessionId, 90000);
      if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
      return result.result.value;
    },
    // Run an operation that may reject with an OfflineCacheError and return its stable code.
    command: expression => page.evaluate(`(async () => { try { return {ok: true, value: await (${expression})}; } catch (error) { return {ok: false, code: error.code ?? error.name, message: error.message}; } })()`),
    async waitFor(expression, description, timeoutMs = 20000) {
      const until = Date.now() + timeoutMs; let last;
      while (Date.now() < until) {
        try { last = await page.evaluate(expression, {awaitPromise: false}); if (last) return last; } catch (error) { last = error.message; }
        await sleep(50);
      }
      throw new Error(`timed out waiting for ${description}; last observation: ${JSON.stringify(last)}`);
    },
    async navigate(target) {
      const navigation = await cdp.send('Page.navigate', {url: target}, sessionId);
      if (navigation.errorText) throw new Error(`navigation to ${target} failed: ${navigation.errorText}`);
      page.url = target;
    },
    // Plain reload (a hard reload bypasses the service worker by design). The marker proves a new document loaded,
    // not that the previous document's DOM satisfied the wait.
    async reload() {
      await page.evaluate('window.__khanPreReload = true', {awaitPromise: false});
      await cdp.send('Page.reload', {ignoreCache: false}, sessionId);
      await page.waitFor('window.__khanPreReload === undefined && document.readyState !== "loading"', 'a fresh document after reload');
    },
    async activate() { await cdp.send('Target.activateTarget', {targetId}); },
    async close() { await cdp.send('Target.closeTarget', {targetId}).catch(() => {}); },
    mark() { return events.length; },
    // Real network observations since `mark`, taken from the browser's Network domain.
    responses(since = 0) {
      return events.slice(since).filter(message => message.method === 'Network.responseReceived').map(message => ({
        url: message.params.response.url, type: message.params.type, status: message.params.response.status,
        fromServiceWorker: message.params.response.fromServiceWorker === true}));
    },
    failures(since = 0) {
      const urls = new Map(events.filter(message => message.method === 'Network.requestWillBeSent').map(message => [message.params.requestId, message.params.request.url]));
      return events.slice(since).filter(message => message.method === 'Network.loadingFailed').map(message => ({url: urls.get(message.params.requestId) ?? null, type: message.params.type, error: message.params.errorText}));
    },
    requests(since = 0) { return events.slice(since).filter(message => message.method === 'Network.requestWillBeSent').map(message => message.params.request.url); },
  };
  if (url) await page.navigate(url);
  return page;
}

/**
 * Qualification run: install, offline reload, two-tab coherence, interrupted update and recovery.
 * Throws on the first violated expectation. `evidence` always records every completed step.
 */
export async function runOfflineBrowserQualification({browser, headed = true, noSandbox = false, evidenceDir, displayNote = 'unspecified'}) {
  if (typeof browser !== 'string' || !browser.startsWith('/')) throw new Error('an absolute browser executable path is required');
  if (Number(process.versions.node.split('.')[0]) < 24) throw new Error('Node 24 or newer is required');
  const server = createOfflineFixtureServer();
  let stalledRequests = 0;
  server.on('request', request => { if (/^\/offline\/releases\/stall\/.*\.wasm$/.test(request.url)) stalledRequests++; });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  const evidence = {schema: 'khan-offline-browser-evidence-v1', qualification: 'experimental-local-synthetic-fixture', origin,
    browser: null, headed, display: headed ? displayNote : 'none (headless)', generatedAt: new Date().toISOString(), steps: [], result: 'running',
    limitations: ['Single browser build and profile; not a browser/device matrix.',
      'Synthetic public fixture on loopback HTTP; no deployed, private or Access-protected origin was used.',
      'Service-worker process death is induced with the DevTools ServiceWorker domain; it is not OS-level power loss or storage-quota exhaustion.']};
  const assert = (condition, message) => { if (!condition) throw new Error(message); };
  const step = async (name, operation) => {
    const detail = await operation();
    evidence.steps.push({name, result: 'passed', detail: detail ?? null});
    return detail;
  };
  let launched; const pages = [];
  try {
    launched = await launch({browser, headed, noSandbox});
    const {cdp} = launched;
    evidence.browser = {product: launched.version.product, revision: launched.version.revision, protocolVersion: launched.version.protocolVersion,
      flags: launched.flags.filter(flag => !flag.startsWith('--user-data-dir=')), profile: 'fresh temporary profile, removed after the run'};
    const open = async url => { const page = await openPage(cdp, url); pages.push(page); return page; };
    const entryUrl = status => origin + status.entrypoint;

    const control = await open(`${origin}${SCOPE}`);
    await control.activate();
    await control.waitFor('Boolean(window.offlineFixture)', 'fixture bootstrap');
    await step('actual CacheStorage checks execute in the browser', async () => {
      const checks = await control.evaluate(`import('/offline/browser-checks.mjs').then(module => module.runBrowserOfflineChecks())`);
      assert(checks.result === 'passed' && checks.executed === 6 && checks.cases.length === 6, `browser checks did not execute six cases: ${JSON.stringify(checks)}`);
      return {executed: checks.executed, cases: checks.cases};
    });

    const installed = await step('stage r1 through the actual service-worker message path', async () => {
      const status = await control.evaluate(`offlineFixture.install('r1')`);
      assert(status.active === 'r1' && status.releases.length === 1, `unexpected install status ${JSON.stringify(status)}`);
      return {active: status.active, entrypoint: status.entrypoint};
    });
    const r1Entry = origin + installed.entrypoint;

    const tabR1 = await open(r1Entry);
    const loadedRelease = async (page, release) => page.waitFor(`document.querySelector('#result')?.textContent === '42' && document.body.dataset.release === ${JSON.stringify(release)}`, `${release} result 42`);
    await loadedRelease(tabR1, 'r1');
    await step('r1 application tab is service-worker controlled', async () => {
      const controller = await tabR1.waitFor(`navigator.serviceWorker.controller?.scriptURL ?? null`, 'service-worker controller');
      assert(controller.startsWith(`${origin}${SCOPE}offline-service-worker.mjs`), `unexpected controller ${controller}`);
      return {controller};
    });
    const offline = async page => {
      await cdp.send('Network.setCacheDisabled', {cacheDisabled: true}, page.sessionId);
      await cdp.send('Network.emulateNetworkConditions', {offline: true, latency: 0, downloadThroughput: 0, uploadThroughput: 0}, page.sessionId);
    };
    const assertServedByWorker = (page, since, release) => {
      const served = page.responses(since).filter(item => item.url.startsWith(`${origin}${SCOPE}releases/${release}/`));
      for (const kind of ['html', 'mjs', 'wasm']) {
        const found = served.find(item => item.url.endsWith(`.${kind}`));
        assert(found && found.fromServiceWorker && found.status === 200, `${release} ${kind} was not served by the service worker: ${JSON.stringify(served)}`);
      }
      assert(page.failures(since).length === 0, `network failures while offline: ${JSON.stringify(page.failures(since))}`);
      return served.map(({url, type, status, fromServiceWorker}) => ({url: url.slice(origin.length), type, status, fromServiceWorker}));
    };
    await step('r1 reloads with networking disabled from service-worker responses', async () => {
      await offline(tabR1);
      const since = tabR1.mark();
      await tabR1.reload(); await loadedRelease(tabR1, 'r1');
      return {served: assertServedByWorker(tabR1, since, 'r1')};
    });

    await step('stage r2 from the control tab while the r1 tab stays open', async () => {
      const status = await control.evaluate(`offlineFixture.stage('r2')`);
      assert(status.active === 'r2' && status.releases.map(item => item.release_id).join() === 'r2,r1', `unexpected status ${JSON.stringify(status)}`);
      return {active: status.active, retained: status.releases.map(item => item.release_id)};
    });
    const r2Status = await control.evaluate(`offlineController.status()`);
    const tabR2 = await open(entryUrl(r2Status));
    await loadedRelease(tabR2, 'r2');
    await offline(tabR2);

    await step('two tabs run different releases and each only receives its own bytes', async () => {
      const first = JSON.parse((await control.evaluate(`offlineFixture.descriptor('r1')`)).manifestText);
      const second = JSON.parse((await control.evaluate(`offlineFixture.descriptor('r2')`)).manifestText);
      const asset = (manifest, kind) => origin + manifest.base_path + manifest.assets.find(item => item.path.endsWith(kind)).path;
      const probe = (page, url) => page.evaluate(`fetch(${JSON.stringify(url)}).then(async response => ({status: response.status, text: (await response.text()).slice(0, 80)}))`);
      const own1 = await probe(tabR1, asset(first, '.wasm')); const own2 = await probe(tabR2, asset(second, '.wasm'));
      const cross1 = await probe(tabR1, asset(second, '.wasm')); const cross2 = await probe(tabR2, asset(first, '.wasm'));
      assert(own1.status === 200 && own2.status === 200, `own-release fetch failed ${JSON.stringify({own1, own2})}`);
      for (const denied of [cross1, cross2]) assert(denied.status === 503 && denied.text.startsWith('OFFLINE_MIXED:'), `cross-release fetch was not denied: ${JSON.stringify(denied)}`);
      const releases = [await tabR1.evaluate('document.body.dataset.release'), await tabR2.evaluate('document.body.dataset.release')];
      assert(releases.join() === 'r1,r2', `tabs showed ${releases}`);
      return {tabs: releases, crossReleaseDenied: [cross1.text.split(':')[0], cross2.text.split(':')[0]]};
    });

    await step('explicit rollback and a retention-bound update leave both live tabs coherent', async () => {
      await control.evaluate(`offlineController.rollback('r1')`); await control.evaluate(`offlineController.rollback('r2')`);
      const busy = await control.command(`offlineFixture.stage('r3')`);
      assert(!busy.ok && busy.code === 'OFFLINE_BUSY', `r3 must not evict a live release: ${JSON.stringify(busy)}`);
      const status = await control.evaluate(`offlineController.status()`);
      assert(status.active === 'r2' && status.releases.map(item => item.release_id).join() === 'r2,r1', `busy update changed state ${JSON.stringify(status)}`);
      const since = tabR1.mark();
      await tabR1.reload(); await loadedRelease(tabR1, 'r1');
      return {busy: busy.code, active: status.active, r1TabServed: assertServedByWorker(tabR1, since, 'r1').length};
    });

    await step('service-worker death during staging leaves published state intact and an inspectable orphan', async () => {
      await control.evaluate(`window.interrupted = offlineFixture.stage('stall').then(value => ({ok: true, value}), error => ({ok: false, code: error.code}));0`);
      const until = Date.now() + 15000;
      while (stalledRequests === 0 && Date.now() < until) await sleep(50);
      assert(stalledRequests > 0, 'staging never reached the stalled Wasm request');
      await cdp.send('ServiceWorker.enable', {}, control.sessionId);
      await cdp.send('ServiceWorker.stopAllWorkers', {}, control.sessionId);
      const orphan = await control.evaluate(`(async () => {
        const descriptor = await offlineFixture.descriptor('stall');
        const name = 'khan-offline-v1:' + location.origin + '/offline/:synthetic-demo:' + JSON.parse(descriptor.approvalText).manifest_sha256;
        if (!await caches.has(name)) return {exists: false};
        const cache = await caches.open(name);
        return {exists: true, entries: (await cache.keys()).length, marker: Boolean(await cache.match(location.origin + '/offline/__khan_offline_complete__')), name};
      })()`);
      assert(orphan.exists && orphan.entries >= 1 && orphan.marker === false, `expected unpublished partial cache without marker: ${JSON.stringify(orphan)}`);
      const status = await control.evaluate(`offlineController.status()`);
      assert(status.active === 'r2' && status.releases.map(item => item.release_id).join() === 'r2,r1', `interrupted update changed state ${JSON.stringify(status)}`);
      const since = tabR1.mark();
      await tabR1.reload(); await loadedRelease(tabR1, 'r1');
      const since2 = tabR2.mark();
      await tabR2.reload(); await loadedRelease(tabR2, 'r2');
      const served = {r1: assertServedByWorker(tabR1, since, 'r1').length, r2: assertServedByWorker(tabR2, since2, 'r2').length};
      return {stalledWasmRequests: stalledRequests, orphanEntries: orphan.entries, orphanHasMarker: orphan.marker, active: status.active, tabsReloadedOffline: served};
    });

    await step('closing the old tab then explicitly re-staging reclaims the orphan and restores bounded retention', async () => {
      await tabR1.close();
      let status; let attempts = 0;
      for (;;) {
        attempts++;
        const outcome = await control.command(`offlineFixture.stage('r3')`);
        if (outcome.ok) { status = outcome.value; break; }
        assert(outcome.code === 'OFFLINE_BUSY' && attempts < 8, `r3 update failed: ${JSON.stringify(outcome)}`);
        await sleep(300); // The browser may take a moment to drop the closed client from Clients.matchAll().
      }
      assert(status.active === 'r3' && status.releases.map(item => item.release_id).join() === 'r3,r2', `unexpected status ${JSON.stringify(status)}`);
      const names = await control.evaluate(`caches.keys().then(names => names.filter(name => name.includes(':synthetic-demo:')).length)`);
      assert(names === 3, `expected state plus two retained releases, found ${names} caches`);
      const evicted = await control.command(`offlineController.rollback('r1')`);
      assert(!evicted.ok && evicted.code === 'OFFLINE_INCOMPLETE', `evicted r1 must not roll back: ${JSON.stringify(evicted)}`);
      const rolled = await control.evaluate(`offlineController.rollback('r2')`);
      assert(rolled.active === 'r2', `rollback to r2 failed ${JSON.stringify(rolled)}`);
      const since = tabR2.mark();
      await tabR2.reload(); await loadedRelease(tabR2, 'r2');
      return {attempts, retained: status.releases.map(item => item.release_id), orphanReclaimed: names === 3, evictedRollback: evicted.code, r2TabServed: assertServedByWorker(tabR2, since, 'r2').length};
    });

    await step('every observed request in every tab was synthetic loopback', async () => {
      const external = pages.flatMap(page => page.requests()).filter(url => /^https?:/.test(url) && new URL(url).hostname !== '127.0.0.1');
      assert(external.length === 0, `non-loopback requests observed: ${external.join()}`);
      return {tabs: pages.length};
    });
    await control.evaluate(`offlineController.unregister()`);
    for (const name of await control.evaluate(`caches.keys()`)) if (name.includes(':synthetic-demo:')) await control.evaluate(`caches.delete(${JSON.stringify(name)})`);
    evidence.steps.push({name: 'synthetic service-worker registration and caches removed', result: 'passed', detail: null});
    evidence.result = 'passed';
  } catch (error) {
    evidence.result = 'failed'; evidence.error = error.message;
    throw Object.assign(error, {evidence});
  } finally {
    for (const page of pages) await page.close();
    await launched?.close();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
    if (evidenceDir) {
      await mkdir(evidenceDir, {recursive: true});
      await writeFile(join(evidenceDir, 'offline-browser-evidence.json'), JSON.stringify(evidence, null, 2) + '\n');
    }
  }
  return evidence;
}

if (process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href) {
  const browser = process.env.KHAN_OFFLINE_BROWSER;
  if (!browser) throw new Error('KHAN_OFFLINE_BROWSER must name an absolute Chrome/Chromium executable');
  const evidence = await runOfflineBrowserQualification({browser, headed: process.env.KHAN_OFFLINE_HEADLESS !== '1', noSandbox: process.env.KHAN_OFFLINE_NO_SANDBOX === '1',
    evidenceDir: process.env.KHAN_OFFLINE_EVIDENCE_DIR, displayNote: process.env.KHAN_OFFLINE_DISPLAY_NOTE});
  process.stdout.write(JSON.stringify({result: evidence.result, steps: evidence.steps.length, browser: evidence.browser.product}) + '\n');
}
