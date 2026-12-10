#!/usr/bin/env node
// Browser-local source compiler offline matrix runner (P012-T03). For every locally installed engine and delivery form it loads the
// qualification page from a loopback origin, lets the page verify and preload the pinned compiler and CPU VM, removes the network
// (loopback origin replaced by a witness that refuses and records; Chromium additionally gets CDP offline emulation and request
// events), and records the offline corpus results together with externally observed process-tree memory.
// Usage: source-qualification-run.mjs --out <receipt dir> [--only <engine-id>[,..]] [--delivery identity,gzip] [--rounds N] [--list]
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { analyzeMemory, buildPlan, connectCdp, engines, findEngineRoot, hostInfo, khanRoot, launchEngine, MemorySampler, missingLibraries, publicPlan, sleep, startOrigin, versionOf } from './source-qualification-host.mjs';

const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const DEADLINE_MS = 300_000;
// An unref'd timer so a finished run lets the process exit instead of waiting out the deadline.
const deadline = ms => new Promise(resolve => { setTimeout(resolve, ms).unref(); });
const PAGE_FILES = ['source-qualification-page.html', 'source-qualification-page.mjs', 'source-qualification-lib.mjs', 'source-qualification-corpus.json', 'source-qualification-host.mjs', 'source-qualification-run.mjs',
  'source-loader.mjs', 'source-contract.mjs', 'source-worker.mjs', 'source-worker-host.mjs', 'loader.mjs', 'contract.mjs'];
const fileHashes = () => Object.fromEntries(PAGE_FILES.map(f => [`khan/vm/web/${f}`, sha256(readFileSync(join(khanRoot, 'vm/web', f)))]));

async function chromiumSession(launched, origin) {
  const endpoint = await new Promise((ok, fail) => {
    let text = '';
    const timer = setTimeout(() => fail(new Error('Chromium DevTools endpoint timeout')), 30_000);
    launched.child.stderr.on('data', chunk => { text = (text + chunk).slice(-16384); const m = text.match(/DevTools listening on (ws:\/\/127\.0\.0\.1:\d+\/devtools\/browser\/[\w-]+)/); if (m) { clearTimeout(timer); ok(m[1]); } });
    launched.exited.then(info => { clearTimeout(timer); fail(new Error(`Chromium exited before DevTools opened: ${JSON.stringify(info)}`)); });
  });
  const cdp = await connectCdp(endpoint);
  const version = await cdp.send('Browser.getVersion');
  const sessions = new Map(), requests = []; let offline = false;
  const applyOffline = sessionId => cdp.send('Network.emulateNetworkConditions', { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 }, sessionId).catch(() => {});
  cdp.on(message => {
    if (message.method === 'Target.attachedToTarget') {
      const { sessionId, targetInfo } = message.params;
      sessions.set(sessionId, targetInfo.type);
      cdp.send('Network.enable', {}, sessionId).then(() => (offline ? applyOffline(sessionId) : null)).catch(() => {});
    } else if (message.method === 'Network.requestWillBeSent') {
      requests.push({ sessionId: message.sessionId, scope: sessions.get(message.sessionId) ?? 'page', url: message.params.request.url, type: message.params.type, wallTimeMs: Math.round(message.params.wallTime * 1000) });
    }
  });
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  sessions.set(sessionId, 'page');
  await cdp.send('Page.enable', {}, sessionId); await cdp.send('Runtime.enable', {}, sessionId); await cdp.send('Network.enable', {}, sessionId);
  await cdp.send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }, sessionId);
  const evaluate = async expression => {
    const result = await cdp.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }, sessionId);
    if (result.exceptionDetails) throw new Error(`page exception: ${result.exceptionDetails.text}`);
    return result.result.value;
  };
  return { cdp, version, requests, evaluate, navigate: url => cdp.send('Page.navigate', { url }, sessionId),
    async goOffline() { offline = true; await Promise.all([...sessions.keys()].map(applyOffline)); return [...sessions.values()]; } };
}

function summarizeNetwork({ origin, plan, page, session, engine, readyPostEpochMs }) {
  const w = page?.phases;
  const inWindow = t => w && t >= w.windowStartEpochMs - 50 && t <= w.windowEndEpochMs + 50;
  // Everything the harness saw after it answered the page's /__ready POST is "after seal"; control probes are excluded by URL.
  const afterSeal = t => readyPostEpochMs !== null && t > readyPostEpochMs;
  const witness = origin.witness;
  const counts = list => ({ afterSeal: list.filter(e => afterSeal(e.t)).length, duringWindow: list.filter(e => inWindow(e.t)).length, total: list.length });
  const cdpRequests = session?.requests ?? null;
  const notControl = r => !r.url.includes('/__control/');
  return {
    sealMethods: ['loopback listener closed and replaced by a refusing witness after the preload', ...(session ? ['Chromium CDP Network.emulateNetworkConditions offline on the page and every auto-attached worker target'] : [])],
    nonLoopbackTraffic: engine.family === 'webkit' ? 'no dead proxy configured for this engine; only loopback was witnessed' : 'routed to dead proxy 127.0.0.1:9 (nothing listens)',
    controlFetch: page ? page.seal : null,
    witness: { controlProbes: witness.control.length, requestsAfterSealExcludingControl: counts(witness.other), connectionsWithoutRequestAfterSeal: counts(witness.bare), finalReportPosts: witness.reports,
      firstOtherRequests: witness.other.slice(0, 5) },
    cdp: cdpRequests ? { eventsObserved: cdpRequests.length, requestsAfterSealExcludingControl: cdpRequests.filter(r => afterSeal(r.wallTimeMs) && notControl(r)).length,
      requestsDuringWindowExcludingControl: cdpRequests.filter(r => inWindow(r.wallTimeMs) && notControl(r)).length, controlRequests: cdpRequests.filter(r => !notControl(r)).length,
      scopesObserved: [...new Set(cdpRequests.map(r => r.scope))], firstAfterSeal: cdpRequests.filter(r => afterSeal(r.wallTimeMs) && notControl(r)).slice(0, 5) } : null,
    pageResourceEntries: page?.resourceEntries ? { ...page.resourceEntries, newAfterSealExcludingControl: (page.resourceEntries.newAfterSeal ?? []).filter(e => !e.name.includes('/__control/')).length } : null,
    server: { requestsBeforeSeal: origin.log.length, bytesSentBeforeSeal: origin.log.reduce((n, e) => n + e.bytes, 0), perPath: Object.fromEntries([...origin.log.reduce((m, e) => m.set(e.path, (m.get(e.path) ?? 0) + e.bytes), new Map())]), readyPostEpochMs, planned: publicPlan(plan).delivery },
  };
}

async function runEngine(engine, delivery, options) {
  const base = { schema: 'khan-source-qualification-receipt-v1', attempt: options.label || 'primary', engine: { id: engine.id, family: engine.family, source: engine.source, executable: engine.path.replace(process.env.HOME ?? '~', '~') }, delivery };
  if (!existsSync(engine.path)) return { ...base, status: 'unmeasured', reason: `executable absent: ${engine.path}` };
  const missing = missingLibraries(engine);
  if (missing.length) return { ...base, status: 'unmeasured', reason: `engine cannot start: missing shared libraries ${missing.join(', ')}` };
  const plan = buildPlan({ delivery, rounds: options.rounds });
  const readyMarks = {};
  let session = null;
  const origin = await startOrigin(plan, { isolated: true, onReady: async () => {
    readyMarks.readyPostEpochMs = Date.now();
    if (session) await session.goOffline().then(types => { readyMarks.cdpOfflineTargets = types; }).catch(error => { readyMarks.cdpOfflineError = error.message; });
    await origin.seal();
    readyMarks.sealedByHarnessEpochMs = Date.now();
  } });
  const reportMode = engine.family === 'chromium' ? 'poll' : 'post';
  const hostBefore = hostInfo();
  // The page keeps the production Worker deadline unless an investigation run asks for a longer one to observe stall durations.
  const pageQuery = `?report=${reportMode}${options.deadlineMs ? `&deadline=${options.deadlineMs}` : ''}`;
  const launched = launchEngine(engine, `${origin.url}${pageQuery}`, { reportMode });
  let root = launched.headed ? null : launched.child.pid;
  const sampler = new MemorySampler(() => { if (!root && launched.headed) root = findEngineRoot(launched.child.pid, engine.path); return root; }, 100);
  sampler.start();
  const t0 = Date.now(); let page = null, failure = null;
  try {
    if (engine.family === 'chromium') {
      session = await chromiumSession(launched, origin);
      await session.navigate(`${origin.url}${pageQuery}`);
      for (;;) {
        if (Date.now() - t0 > DEADLINE_MS) { failure = 'no completed page report within the deadline'; break; }
        if (session.cdp.closed) { failure = 'DevTools connection closed (browser exited)'; break; }
        let phase; try { phase = await session.evaluate('globalThis.__khanSourceQualification?.phase'); } catch (error) { phase = null; if (!/DevTools connection closed/.test(error.message)) { await sleep(250); continue; } failure = error.message; break; }
        if (phase === 'done' || phase === 'error') { page = await session.evaluate('JSON.stringify(globalThis.__khanSourceQualification.result ?? { error: globalThis.__khanSourceQualification.error })').then(JSON.parse); break; }
        await sleep(250);
      }
    } else {
      const outcome = await Promise.race([origin.reported.then(body => ({ body })), launched.exited.then(info => ({ launchFailure: info })), deadline(DEADLINE_MS).then(() => ({ timeout: true }))]);
      if (outcome.body) page = outcome.body; else failure = outcome.timeout ? 'no report within the deadline' : `engine exited before reporting: ${JSON.stringify(outcome.launchFailure)}`;
    }
  } catch (error) { failure = `driver error: ${error.message}`; }
  await sampler.stop();
  const stderrTail = launched.stderr().slice(-600);
  const version = session ? session.version : null;
  const networkInputs = { origin, plan, page: page?.error ? null : page, session, engine, readyPostEpochMs: readyMarks.readyPostEpochMs ?? null };
  const network = summarizeNetwork(networkInputs);
  const pageStart = origin.log.find(e => e.path === '/vm/web/source-qualification-page.html')?.t ?? t0;
  const treeRoles = [...new Set(sampler.samples.flatMap(s => s.procs.map(p => p.role)))].sort();
  launched.stop(); try { session?.cdp.close(); } catch { /* closed */ }
  await origin.close();
  const hostAfter = hostInfo();
  const receipt = { ...base, engine: { ...base.engine, versionOutput: versionOf(engine), cdpProduct: version?.product ?? null, userAgent: page?.userAgent ?? null, flags: launched.flags, headed: launched.headed },
    host: { before: hostBefore, afterLoadAverage: hostAfter.loadAverage, memAvailableKbAfter: hostAfter.memAvailableKb, display: launched.headed ? 'xvfb (headed)' : 'headless', caution: 'the host runs other agents concurrently: latency and memory carry that load' },
    artifacts: { plan: publicPlan(plan), harnessFileSha256: fileHashes() }, network, harness: { readyMarks, treeRoles, stderrTail, isolatedOrigin: true, reportTransport: reportMode } };
  if (failure || !page || page.error) {
    return { ...receipt, status: 'unmeasured', reason: failure ?? `page error: ${page?.error ?? 'no report'}`, partialMemory: analyzeSafe(sampler, null, pageStart) };
  }
  const { rejectionTable, runTable, ...pageSummary } = page;
  const memory = analyzeMemory(sampler.samples, sampler.errors, page.phases, { pageStartEpochMs: pageStart, readyPostEpochMs: readyMarks.readyPostEpochMs });
  const networkClean = network.witness.requestsAfterSealExcludingControl.afterSeal === 0 && network.witness.connectionsWithoutRequestAfterSeal.duringWindow === 0
    && (network.cdp === null || network.cdp.requestsDuringWindowExcludingControl === 0) && page.seal.sealed && network.pageResourceEntries.newAfterSealExcludingControl === 0;
  return { ...receipt, status: page.passedAllRounds && networkClean ? 'observed-all-passed' : 'observed-with-failures', networkClean, page: pageSummary, rejectionTable, runTable, memory };
}
function analyzeSafe(sampler, phases, pageStart) {
  return { samples: sampler.samples.length, unavailable: [...sampler.errors], firstSampleEpochMs: sampler.samples[0]?.t ?? null, note: 'run did not complete; no phase alignment', pageStartEpochMs: pageStart, totalSeries: sampler.samples.map(s => [s.t, s.rssKb, s.pssKb]), phases };
}

const out = resolve(argument('--out', join(khanRoot, 'evidence/web/source-compiler-offline')));
const only = argument('--only', null)?.split(',');
const deliveries = (argument('--delivery', 'identity,gzip')).split(',');
const options = { rounds: Number(argument('--rounds', '20')), label: argument('--label', ''), deadlineMs: Number(argument('--deadline-ms', '0')) };
const all = engines();
if (process.argv.includes('--list')) { for (const e of all) console.log(e.id, e.family, existsSync(e.path) ? 'present' : 'absent'); process.exit(0); }
mkdirSync(out, { recursive: true });
for (const engine of all) {
  if (only && !only.includes(engine.id)) continue;
  for (const delivery of deliveries) {
    process.stderr.write(`[${new Date().toISOString()}] ${engine.id} ${delivery}\n`);
    const receipt = await runEngine(engine, delivery, options);
    const file = `${engine.id}.${delivery}${options.label ? `.${options.label}` : ''}.json`;
    writeFileSync(join(out, file), `${JSON.stringify(receipt, null, 1)}\n`);
    process.stderr.write(`  recorded ${file}\n`);
    process.stderr.write(`  -> ${receipt.status}${receipt.reason ? `: ${receipt.reason}` : ''}\n`);
  }
}
// The index covers every receipt in the directory, so a re-run of one engine replaces only that engine's receipts.
const receipts = readdirSync(out).filter(f => f.endsWith('.json') && f !== 'index.json').sort().map(file => {
  const receipt = JSON.parse(readFileSync(join(out, file), 'utf8'));
  return { file, engine: receipt.engine.id, delivery: receipt.delivery, attempt: receipt.attempt ?? 'primary', status: receipt.status, reason: receipt.reason ?? null, network_clean: receipt.networkClean ?? null, sha256: sha256(readFileSync(join(out, file))) };
});
const plan = buildPlan({});
writeFileSync(join(out, 'index.json'), `${JSON.stringify({ schema_version: 1, kind: 'khan-source-compiler-offline-index', qualification: 'not-qualified', publication_authorized: false,
  note: 'Local observations of the browser-local source compiler on one Linux host. No engine here is a support-ledger qualified state; the host runs other agents concurrently, so latency and memory carry that load.',
  compiler_sha256: plan.compiler.sha256, producer_sha256: plan.compiler.producerSha256, vm_sha256: plan.vm.sha256, corpus_sha256: plan.corpus.sha256, harness_file_sha256: fileHashes(), receipts }, null, 1)}\n`);
