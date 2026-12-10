#!/usr/bin/env node
import {existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo} from './engines.mjs';
import {createOfflineServer} from './offline-server.mjs';
import {createMeasureServer} from './measure-server.mjs';
import {buildPlan} from './run-offline.mjs';
import {cdpTransport} from './hidden-tab-cdp.mjs';
import {bidiTransport} from './hidden-tab-bidi.mjs';

/**
 * Real tab discard (P011-T06, P013-T05): the browser itself unloads a background tab, and the tab is later reloaded.
 * Chromium exposes discard to extensions only (`chrome.tabs.discard`), so a minimal unpacked extension with the `tabs`
 * permission is loaded with `--load-extension` and driven through its service worker over the DevTools protocol. The pages
 * under test are the production lifecycle page and offline-cache page already used by run-lifecycle.mjs.
 * Firefox has no extension route; its tab unloader is reached through Marionette in the browser's chrome scope (started with
 * `MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1`): `gBrowser.discardBrowser(tab, true)` discards, `gBrowser.selectedTab` reactivates, and the
 * `memory-pressure` observer topic (the notification the OS memory monitor sends) is delivered. An engine that cannot be driven
 * (branded Chrome ignores `--load-extension`) is recorded as unmeasured with the observed reason; WebKit has no protocol here.
 * Usage: run-discard.mjs --dists <directory with dists.json> --out <receipt directory> [--only <engine id>]
 */
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const here = fileURLToPath(new URL('.', import.meta.url));
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const describe = error => ({name: error?.name ?? 'Error', message: String(error?.message ?? error).slice(0, 300)});
function check(checks, name, observed, expected) { checks.push({name, ok: JSON.stringify(observed) === JSON.stringify(expected), observed, expected}); }
async function record(results, id, fn) {
  const started = Date.now();
  try {
    const {checks, ...detail} = await fn();
    results.push({id, status: checks.length > 0 && checks.every(entry => entry.ok) ? 'passed' : 'failed', checks, ...detail, duration_ms: Date.now() - started});
  } catch (error) { results.push({id, status: 'failed', checks: [], exception: describe(error), duration_ms: Date.now() - started}); }
}
const expression = text => `(async () => JSON.stringify(await ${text}))()`;
const query = (transport, handle) => async text => JSON.parse(await transport.evaluate(handle, expression(text)));
async function waitFor(transport, handle, global) {
  for (let i = 0; i < 150; i++) { try { if (await transport.evaluate(handle, `typeof window.${global}`) === 'object') return; } catch { /* still loading */ } await sleep(100); }
  throw new Error(`window.${global} never appeared`);
}
let launchedFlags = [];
const portableFlags = flags => (flags ?? []).map(flag => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<private profile>' : flag.startsWith('--load-extension=') ? '--load-extension=<probe extension>' : flag);

/** The probe extension: no page access, only the `tabs` permission; it does nothing until the harness evaluates in its worker. */
function writeExtension() {
  const directory = mkdtempSync(join(tmpdir(), 'khan-discard-extension-'));
  writeFileSync(join(directory, 'manifest.json'), JSON.stringify({manifest_version: 3, name: 'khan-discard-probe', version: '1', permissions: ['tabs'], background: {service_worker: 'khan-discard-probe.js'}}));
  writeFileSync(join(directory, 'khan-discard-probe.js'), '// intentionally empty: the harness evaluates chrome.tabs calls in this worker over the DevTools protocol\n');
  return directory;
}

async function extensionWorker(transport) {
  for (let i = 0; i < 100; i++) {
    const {targetInfos} = await transport.send('Target.getTargets');
    const worker = targetInfos.find(info => info.type === 'service_worker' && info.url.endsWith('/khan-discard-probe.js'));
    if (worker) { await transport.adopt(worker.targetId); return worker.targetId; }
    await sleep(100);
  }
  throw new Error('the probe extension service worker never appeared (the browser did not load the extension)');
}
const pageTargets = async (transport, prefix) => (await transport.send('Target.getTargets')).targetInfos.filter(info => info.type === 'page' && info.url.startsWith(prefix));

/** chrome.tabs helpers, evaluated in the extension worker. */
function tabs(transport, worker) {
  const run = async code => JSON.parse(await transport.evaluate(worker, `(async () => JSON.stringify(await (${code})))()`));
  return {
    find: urlPrefix => run(`chrome.tabs.query({}).then(all => all.filter(tab => (tab.url || tab.pendingUrl || '').startsWith(${JSON.stringify(urlPrefix)})).map(tab => ({id: tab.id, active: tab.active, discarded: tab.discarded, status: tab.status, url: tab.url})))`),
    discard: id => run(`chrome.tabs.discard(${id}).then(tab => tab ? {id: tab.id, discarded: tab.discarded} : null)`),
    activate: id => run(`chrome.tabs.update(${id}, {active: true}).then(tab => ({id: tab.id, active: tab.active, discarded: tab.discarded}))`),
  };
}

/** Firefox: tabs and discard through the chrome scope (Marionette), pages through WebDriver BiDi. */
function geckoTabs(transport) {
  const tabsOf = `Array.from(gBrowser.tabs).map((tab, id) => ({id, url: tab.linkedBrowser.currentURI.spec, active: tab === gBrowser.selectedTab, discarded: tab.hasAttribute('pending')}))`;
  return {
    find: prefix => transport.chromeScript(`return ${tabsOf}.filter(tab => tab.url.startsWith(arguments[0]));`, [prefix]),
    discard: id => transport.chromeScript('const tab = gBrowser.tabs[arguments[0]]; const returned = gBrowser.discardBrowser(tab, true); return {id: arguments[0], discarded: tab.hasAttribute("pending"), returned};', [id]),
    activate: id => transport.chromeScript('gBrowser.selectedTab = gBrowser.tabs[arguments[0]]; const tab = gBrowser.tabs[arguments[0]]; return {id: arguments[0], active: tab === gBrowser.selectedTab, discarded: tab.hasAttribute("pending")};', [id]),
  };
}

/** One launch of `engine` with whatever it needs to discard tabs: a probe extension (Chromium) or Marionette system access (Firefox). */
async function launchDriver(engine) {
  if (engine.family === 'gecko') {
    const transport = await bidiTransport(engine, {systemAccess: true});
    launchedFlags = transport.flags;
    const roots = async prefix => {
      const {contexts} = await transport.send('browsingContext.getTree', {});
      return contexts.filter(context => context.url.startsWith(prefix)).map(context => ({handle: context.context, url: context.url}));
    };
    return {transport, api: geckoTabs(transport), pages: roots, adopt: async () => {}, cleanup() {}};
  }
  const extension = writeExtension();
  let transport;
  try {
    transport = await cdpTransport(engine, {extra: [`--load-extension=${extension}`, '--disable-features=DisableLoadExtensionCommandLineSwitch']});
    launchedFlags = transport.flags;
    const worker = await extensionWorker(transport);
    return {transport, api: tabs(transport, worker), pages: async prefix => (await pageTargets(transport, prefix)).map(info => ({handle: info.targetId, url: info.url})), adopt: handle => transport.adopt(handle), cleanup() { rmSync(extension, {recursive: true, force: true}); }};
  } catch (error) { transport?.stop(); rmSync(extension, {recursive: true, force: true}); throw error; }
}

// ---------------------------------------------------------------------------------------------------------------- scenarios
async function lifecycleScenario(engine, distsRoot, results) {
  const pings = [];
  const server = await createMeasureServer({distsRoot, extraRoutes: (request, response, url, {send}) => {
    if (url.pathname === '/life') { send(200, 'text/html', Buffer.from(`<!doctype html><meta charset="utf-8"><title>lifecycle</title><script type="module" src="/life.mjs${url.search.replace(/&/g, '&amp;')}"></script>`)); return true; }
    if (url.pathname === '/life.mjs') { send(200, 'text/javascript', readFileSync(join(here, 'lifecycle-page.mjs'))); return true; }
    if (url.pathname === '/life-ping') { pings.push({t: Date.now(), ...Object.fromEntries(url.searchParams)}); send(200, 'text/plain', Buffer.from('ok')); return true; }
    return false;
  }});
  let driver;
  try {
    driver = await launchDriver(engine);
    const {transport, api} = driver;
    const t1 = await transport.open(`${server.origin}/life`); await waitFor(transport, t1, '__life');
    const q = query(transport, t1);
    await q('window.__life.prepare()');
    const unit = await q('window.__life.calibrate(100000000)');
    const NS_PER_STEP = unit.ms / 1e8;
    const planned = Math.round(6000 / NS_PER_STEP);
    await record(results, 'discarded-tab-delivers-no-late-success-and-restores-a-clean-document', async () => {
      const checks = [];
      const originBefore = await transport.evaluate(t1, 'performance.timeOrigin');
      // Control: the completion ping is observable. An undisturbed short child job reports its completion to the server.
      await q(`window.__life.childOpen({n: ${Math.round(300 / NS_PER_STEP)}})`);
      for (let i = 0; i < 100 && !pings.some(ping => ping.name === 'child-settled'); i++) await sleep(100);
      check(checks, 'control: an undisturbed child job reports its completion (the detector can fire)', pings.some(ping => ping.name === 'child-settled'), true);
      pings.length = 0;
      await q('window.__life.childRemove()').catch(() => {});
      await q(`window.__life.childOpen({n: ${planned}})`);
      for (let i = 0; i < 100 && !pings.some(ping => ping.name === 'child-started'); i++) await sleep(100);
      check(checks, 'the child document started a 6 s job', pings.some(ping => ping.name === 'child-started'), true);
      const t2 = await transport.open(`${server.origin}/blank`);
      await transport.activate(t2);
      const [mine] = await api.find(`${server.origin}/life`);
      check(checks, 'the lifecycle tab is in the background and not yet discarded', {active: mine.active, discarded: mine.discarded}, {active: false, discarded: false});
      const startedAt = pings.find(ping => ping.name === 'child-started').t;
      const discarded = await api.discard(mine.id);
      const [after] = await api.find(`${server.origin}/life`);
      check(checks, 'chrome.tabs.discard unloads the tab (the browser reports it discarded)', {returned: discarded?.discarded, queried: after?.discarded}, {returned: true, queried: true});
      const livePages = await driver.pages(`${server.origin}/life`);
      const discardedAfterStart = Date.now() - startedAt;
      check(checks, 'the discard happened while the job was still running (under half of its planned duration)', discardedAfterStart < 3000, true);
      await sleep(6000 + 4000);
      check(checks, 'the server never saw a completion from the discarded document', pings.some(ping => ping.name === 'child-settled'), false);
      const restoredTab = await api.activate(discarded.id);   // the tab id may change across a discard; the returned tab names the one to reactivate
      let reloaded;
      for (let i = 0; i < 100 && !reloaded; i++) { reloaded = (await driver.pages(`${server.origin}/life`))[0]; if (!reloaded) await sleep(100); }
      check(checks, 'activating the discarded tab reloads it into a page target', Boolean(reloaded), true);
      await driver.adopt(reloaded.handle);
      await waitFor(transport, reloaded.handle, '__life');
      const q2 = query(transport, reloaded.handle);
      const originAfter = await transport.evaluate(reloaded.handle, 'performance.timeOrigin');
      check(checks, 'the restored tab is a new document, not the old one resumed', originAfter > originBefore, true);
      const counts = await q2('window.__life.counts()');
      check(checks, 'the restored document starts with no Worker and no inherited job', counts.workers.live, 0);
      await q2('window.__life.prepare()');
      const run = await q2(`window.__life.queue({maxWorkers: 2, maxQueue: 4, jobs: 6, n: ${Math.round(40 / NS_PER_STEP)}, timeoutMs: 60000})`);
      check(checks, 'a fresh queue in the restored document completes with one agreed value', {statuses: run.statuses, distinct_values: Object.keys(run.values).length}, {statuses: {success: 6}, distinct_values: 1});
      check(checks, 'still no completion from the discarded document after the restore', pings.some(ping => ping.name === 'child-settled'), false);
      return {checks, tab_id_changed_by_discard: discarded.id !== mine.id, discarded_after_start_ms: discardedAfterStart, live_page_targets_while_discarded: livePages.length, restore: restoredTab, pings: pings.map(ping => ({name: ping.name, after_start_ms: ping.t - startedAt}))};
    });
    if (engine.family === 'gecko') {
      await record(results, GECKO_PRESSURE, async () => {
        const checks = [];
        const t3 = await transport.open(`${server.origin}/life`); await waitFor(transport, t3, '__life');
        const q3 = query(transport, t3);
        await q3('window.__life.prepare()');
        await q3(`window.__life.startLong({count: 2, n: ${Math.round(3000 / NS_PER_STEP)}, timeoutMs: 120000, label: 'under-pressure'})`);
        await sleep(300);
        const delivered = await transport.chromeScript(`let seen = []; const observer = {observe(subject, topic, data) { seen.push(data); }};
          Services.obs.addObserver(observer, 'memory-pressure');
          try { for (const data of ['low-memory', 'heap-minimize']) Services.obs.notifyObservers(null, 'memory-pressure', data); } finally { Services.obs.removeObserver(observer, 'memory-pressure'); }
          return seen;`);
        check(checks, 'the browser delivered both memory-pressure notifications to its observers', delivered, ['low-memory', 'heap-minimize']);
        for (let i = 0; i < 300 && (await q3('window.__life.settlements()')).filter(entry => entry.label === 'under-pressure').length < 2; i++) await sleep(100);
        const settled = (await q3('window.__life.settlements()')).filter(entry => entry.label === 'under-pressure');
        check(checks, 'jobs running across both notifications succeeded with one value', {statuses: settled.map(entry => entry.status), values: new Set(settled.map(entry => entry.value)).size}, {statuses: ['success', 'success'], values: 1});
        const queue = await q3(`window.__life.queue({maxWorkers: 2, maxQueue: 8, jobs: 10, n: ${Math.round(100 / NS_PER_STEP)}, timeoutMs: 60000})`);
        check(checks, 'a queue run after the notifications still succeeds', queue.statuses, {success: 10});
        await q3("window.__life.disposeLong('under-pressure')");
        check(checks, 'no Worker remains', (await q3('window.__life.counts()')).workers.live, 0);
        return {checks, notifications: delivered};
      });
    }
  } catch (error) {
    for (const id of SCENARIO_IDS[engine.family === 'gecko' ? 'gecko' : 'chromium'].filter(name => name !== OFFLINE_ID)) results.push({id, status: 'unmeasured', checks: [], reason: `pass failed: ${error.message}`});
  } finally { driver?.transport.stop(); driver?.cleanup(); server.close(); }
}

async function offlineScenario(engine, plan, results) {
  const fixture = createOfflineServer({releases: plan.releases, controlScript: join(here, 'lifecycle-offline-page.mjs')});
  const port = await fixture.listen(); const origin = `http://127.0.0.1:${port}`;
  const id = 'discarded-tab-reloads-the-retained-release-offline-without-network';
  let driver;
  try {
    driver = await launchDriver(engine);
    const {transport, api} = driver;
    const t1 = await transport.open(`${origin}/offline/`); await waitFor(transport, t1, '__q');
    const q = query(transport, t1);
    const {A} = await q('window.__q.plan()');
    await record(results, id, async () => {
      const checks = [];
      check(checks, 'the service worker registers and release A stages', (await q('window.__q.register()')).ok && (await q('window.__q.stage("A")')).ok, true);
      const before = await q('window.__q.open("A")');
      check(checks, 'an A document boots under the worker before the discard', {booted: before.booted, value: before.value, controlled: before.controlled}, {booted: true, value: A.expected, controlled: true});
      const t2 = await transport.open(`${origin}/offline/`); await waitFor(transport, t2, '__q');
      await transport.activate(t2);
      const tabsAtOrigin = await api.find(`${origin}/offline/`);
      const mine = tabsAtOrigin.find(tab => !tab.active);
      check(checks, 'exactly one background tab at the origin to discard', {count: tabsAtOrigin.length, background: Boolean(mine)}, {count: 2, background: true});
      const discarded = await api.discard(mine.id);
      check(checks, 'chrome.tabs.discard unloads the tab holding the A document', discarded?.discarded, true);
      fixture.state.net = 'cut';
      const counters = fixture.counters();
      await api.activate(discarded.id);
      let reloaded;
      for (let i = 0; i < 100 && !reloaded; i++) { reloaded = (await driver.pages(`${origin}/offline/`)).find(info => info.handle !== t2); if (!reloaded) await sleep(100); }
      check(checks, 'the discarded tab reloaded with the network cut (the page itself came from the worker or the cache)', Boolean(reloaded), true);
      await driver.adopt(reloaded.handle);
      await waitFor(transport, reloaded.handle, '__q');
      const q2 = query(transport, reloaded.handle);
      check(checks, 'the reloaded page finds the existing registration (no second install is needed)', (await q2('window.__q.register()')).ok, true);
      const status = (await q2('window.__q.status()')).result;
      check(checks, 'release A is still the active release after the discard', status?.active, A.release_id);
      const frame = await q2('window.__q.open("A")');
      check(checks, 'an A document boots again with the network cut', {booted: frame.booted, value: frame.value, controlled: frame.controlled}, {booted: true, value: A.expected, controlled: true});
      const afterCounters = fixture.counters();
      check(checks, 'no release byte was served by the network after the discard', afterCounters.served - counters.served, 0);
      const audit = await q2('window.__q.audit()');
      check(checks, 'no Access or authentication header is in any cache', audit.forbidden_header_count, 0);
      fixture.state.net = 'up';
      return {checks, tab_id_changed_by_discard: discarded.id !== mine.id, release: A.release_id, caches: audit.caches.map(entry => entry.entries), requests_after_discard: {total: afterCounters.total - counters.total, served: afterCounters.served - counters.served, refused: afterCounters.refused - counters.refused}};
    });
  } catch (error) {
    results.push({id, status: 'unmeasured', checks: [], reason: `pass failed: ${error.message}`});
  } finally { driver?.transport.stop(); driver?.cleanup(); fixture.close(); }
}

// ---------------------------------------------------------------------------------------------------------------- engines
const GECKO_PRESSURE = 'memory-pressure-observer-notification-leaves-jobs-correct';
const OFFLINE_ID = 'discarded-tab-reloads-the-retained-release-offline-without-network';
const BASE_SCENARIOS = ['discarded-tab-delivers-no-late-success-and-restores-a-clean-document', 'discarded-tab-reloads-the-retained-release-offline-without-network'];
export const SCENARIO_IDS = {chromium: BASE_SCENARIOS, gecko: [...BASE_SCENARIOS, GECKO_PRESSURE]};
export const UNMEASURED_GATES = [
  {id: 'discard-by-memory-pressure-heuristics', reason: 'The discard is requested through chrome.tabs.discard; Chromium\'s own automatic discard policy under memory pressure was not induced.'},
  {id: 'firefox-page-freeze', reason: 'Firefox has no page-freeze concept to drive (no freeze/resume events, no WebDriver BiDi or Marionette command); freeze stays unmeasured there.'},
  {id: 'webkit-discard', reason: 'No remote-control protocol is wired for WebKitGTK/Epiphany in this runner.'},
  {id: 'firefox-automatic-unload', reason: 'The discard is requested explicitly through the chrome scope; Firefox\'s own unload-on-low-memory policy was not induced.'},
  {id: 'branded-chrome-and-edge', reason: 'Branded Chrome and Edge builds ignore --load-extension, so the discard API cannot be reached; recorded per engine when observed.'},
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
  for (const engine of engines().filter(candidate => (candidate.family === 'chromium' || candidate.family === 'gecko') && (!only || candidate.id === only))) {
    let receipt;
    if (!existsSync(engine.path)) receipt = {status: 'unmeasured', reason: 'executable not present on this host'};
    else {
      const results = [];
      await lifecycleScenario(engine, root, results);
      await offlineScenario(engine, plan, results);
      const failed = results.filter(entry => entry.status === 'failed');
      receipt = {status: results.every(entry => entry.status === 'unmeasured') ? 'unmeasured' : failed.length ? 'observed-with-failures' : results.some(entry => entry.status === 'unmeasured') ? 'observed-all-passed-some-unmeasured' : 'observed-all-passed',
        engine: engineInfo(engine), host: hostInfo(engine), scenarios: results,
        counts: {scenarios: results.length, passed: results.filter(entry => entry.status === 'passed').length, failed: failed.length, unmeasured: results.filter(entry => entry.status === 'unmeasured').length,
          checks: results.reduce((sum, entry) => sum + entry.checks.length, 0), checks_passed: results.reduce((sum, entry) => sum + entry.checks.filter(item => item.ok).length, 0)}};
      if (receipt.status === 'unmeasured') receipt.reason = [...new Set(results.map(entry => entry.reason))].join(' | ');
    }
    const full = {schema_version: 1, kind: 'khan-browser-discard-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
      scope: 'real browser tab discard (chrome.tabs.discard from a probe extension) of the production lifecycle and offline-cache pages; one Linux host, synthetic loopback http',
      measured_at_utc: new Date().toISOString(), flags: portableFlags(launchedFlags), ...receipt};
    writeFileSync(join(out, `${engine.id}.json`), `${JSON.stringify(full, null, 1)}\n`);
    summaries.push({file: `${engine.id}.json`, profile_id: engine.id, status: receipt.status, counts: receipt.counts, reason: receipt.reason});
    console.log(engine.id, receipt.status, receipt.counts ? `${receipt.counts.passed}/${receipt.counts.scenarios} scenarios, ${receipt.counts.checks_passed}/${receipt.counts.checks} checks` : receipt.reason);
  }
  writeFileSync(join(out, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-browser-discard-index', qualification: 'not-qualified', publication_authorized: false, receipts: summaries, unmeasured_gates: UNMEASURED_GATES}, null, 1)}\n`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) { await main(); process.exit(0); }
