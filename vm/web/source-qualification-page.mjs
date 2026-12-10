// In-engine page for the browser-local source compiler offline matrix (P012-T03). It preloads and pin-verifies the compiler and
// the separate CPU VM, signals the harness, waits until the harness has taken the network away (a control fetch must fail),
// then compiles and runs the whole corpus through the production source Worker with zero network. Nothing is inferred here:
// unavailable observations are reported as unavailable with the engine's own error.
import { createSourceWorker } from './source-worker-host.mjs';
import { SOURCE_PROFILE } from './source-contract.mjs';
import { latencyStats, runCorpusRound, summarizeRows, timerResolutionMs, validateCorpus } from './source-qualification-lib.mjs';

const status = document.getElementById('status');
const state = globalThis.__khanSourceQualification = { phase: 'loading', result: null };
const query = new URLSearchParams(location.search);
const transport = query.get('report') === 'post' ? 'post' : 'poll';
const epoch = () => performance.timeOrigin + performance.now();
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const hex = buffer => [...new Uint8Array(buffer)].map(b => b.toString(16).padStart(2, '0')).join('');
const sha256 = async bytes => hex(await crypto.subtle.digest('SHA-256', bytes));
const setPhase = phase => { state.phase = phase; status.textContent = phase; };
const errorText = error => `${error?.name ?? 'Error'}: ${error?.message ?? error}`;

async function fetchArtifact(url, expectedSha256) {
  const start = performance.now();
  const response = await fetch(url, { cache: 'no-store' });
  if (!response.ok) throw new Error(`artifact fetch ${url} -> ${response.status}`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  const fetchMs = performance.now() - start;
  const wanted = new URL(url, location.href).href;
  const timing = performance.getEntriesByType('resource').filter(e => e.name === wanted).at(-1);
  const sha = await sha256(bytes);
  if (sha !== expectedSha256) throw new Error(`artifact ${url} SHA-256 ${sha} != pinned ${expectedSha256}`);
  return { bytes, fetchMs, contentEncoding: response.headers.get('content-encoding'),
    decodedBytes: bytes.length, transferBytes: timing?.transferSize || null, encodedBodyBytes: timing?.encodedBodySize || null, sha256: sha };
}

async function controlRefused(plan) {
  // After the harness removes the network every control fetch must fail; any answer means the network is still there.
  const attempts = [];
  for (let i = 0; i < 600; i++) {
    try {
      const response = await fetch(`/__control/${plan.nonce}/${i}`, { cache: 'no-store' });
      attempts.push({ answered: response.status });
    } catch (error) {
      attempts.push({ failed: errorText(error) });
      if (attempts.slice(-3).length === 3 && attempts.slice(-3).every(a => a.failed)) return { sealed: true, attempts: attempts.length, lastFailures: attempts.slice(-3).map(a => a.failed) };
    }
    await sleep(50);
  }
  return { sealed: false, attempts: attempts.length, last: attempts.at(-1) };
}

async function userAgentMemory(label) {
  if (typeof performance.measureUserAgentSpecificMemory !== 'function') return { label, unavailable: 'performance.measureUserAgentSpecificMemory is not implemented' };
  if (!globalThis.crossOriginIsolated) return { label, unavailable: 'page is not cross-origin isolated' };
  try {
    const result = await Promise.race([performance.measureUserAgentSpecificMemory(), sleep(60_000).then(() => { throw new Error('no answer within 60 s'); })]);
    return { label, bytes: result.bytes, breakdown: result.breakdown.map(b => ({ bytes: b.bytes, types: b.types, attributionUrls: b.attribution.map(a => a.url), scopes: b.attribution.map(a => a.scope) })) };
  } catch (error) { return { label, unavailable: errorText(error) }; }
}

function makeOptions(compiler, vm) {
  return { compiler: { moduleBytes: compiler.bytes.slice(), moduleSha256: compiler.sha256, producerSha256: compiler.producerSha256 },
    vm: { moduleBytes: vm.bytes.slice(), moduleSha256: vm.sha256 } };
}

async function loaderNegatives(compiler, vm) {
  const outcomes = [];
  const attempt = async (name, mutate, pattern) => {
    const options = makeOptions(compiler, vm); mutate(options);
    const worker = createSourceWorker(options);
    try { await worker.ready; outcomes.push({ name, status: 'failed', reason: 'worker became ready with a bad pin' }); }
    catch (error) { outcomes.push({ name, status: pattern.test(error.message) ? 'passed' : 'failed', message: error.message.slice(0, 160) }); }
    finally { worker.dispose(); }
  };
  await attempt('compiler-module-pin-mismatch', o => { o.compiler.moduleSha256 = '0'.repeat(64); }, /source Worker initialization failed|pin mismatch/);
  await attempt('compiler-producer-identity-mismatch', o => { o.compiler.producerSha256 = '0'.repeat(64); }, /source Worker initialization failed|producer identity/);
  await attempt('vm-module-pin-mismatch', o => { o.vm.moduleSha256 = '0'.repeat(64); }, /source Worker initialization failed|pin mismatch/);
  return outcomes;
}

async function main() {
  const plan = await (await fetch('/__plan.json', { cache: 'no-store' })).json();
  const phases = { pageStartEpochMs: epoch() };
  const visibilityAtStart = document.visibilityState;
  setPhase('preloading');
  const timerMs = timerResolutionMs();
  const corpus = await (await fetch(plan.corpus.url, { cache: 'no-store' })).json();
  const corpusShape = validateCorpus(corpus);
  const [compiler, vm] = await Promise.all([fetchArtifact(plan.compiler.url, plan.compiler.sha256), fetchArtifact(plan.vm.url, plan.vm.sha256)]);
  compiler.producerSha256 = plan.compiler.producerSha256;
  phases.fetchedEpochMs = epoch();
  const workerDeadlineMs = Number(query.get('deadline')) || undefined;
  const worker = createSourceWorker(makeOptions(compiler, vm), workerDeadlineMs);
  const ready = await worker.ready;
  phases.preloadedEpochMs = epoch();
  const preload = { compiler: { url: plan.compiler.url, decodedBytes: compiler.decodedBytes, transferBytes: compiler.transferBytes, encodedBodyBytes: compiler.encodedBodyBytes,
      contentEncoding: compiler.contentEncoding, fetchMs: compiler.fetchMs, sha256: compiler.sha256, pinned: plan.compiler.sha256 },
    vm: { url: plan.vm.url, decodedBytes: vm.decodedBytes, transferBytes: vm.transferBytes, encodedBodyBytes: vm.encodedBodyBytes, contentEncoding: vm.contentEncoding,
      fetchMs: vm.fetchMs, sha256: vm.sha256, pinned: plan.vm.sha256 },
    workerReadyMs: ready.initializationMs, compilerMemoryMaximumBytes: ready.compiler.memoryMaximumBytes,
    compilerPeakLinearMemoryBytesAtReady: ready.compiler.peakLinearMemoryBytes, preloadTotalMs: phases.preloadedEpochMs - phases.pageStartEpochMs };
  setPhase('loader-negatives');
  // New Workers must fetch their script, so the refusal cases run while the network is still present, before the seal.
  phases.negativesStartEpochMs = epoch();
  const negatives = await loaderNegatives(compiler, vm);
  phases.negativesEndEpochMs = epoch();
  compiler.bytes = null; vm.bytes = null;
  await sleep(plan.preSealSettleMs);
  setPhase('preloaded');
  const resourcesBeforeSeal = performance.getEntriesByType('resource').length;
  // The harness removes the network on seeing this request; it is the last network use before the offline window.
  await fetch('/__ready', { method: 'POST', body: JSON.stringify({ preloadedEpochMs: phases.preloadedEpochMs, nonce: plan.nonce }) });
  const seal = await controlRefused(plan);
  phases.sealedEpochMs = epoch();
  if (!seal.sealed) throw new Error('network was not removed by the harness');
  setPhase('sealed-idle');
  const resourcesAtSeal = performance.getEntriesByType('resource').length;
  // Any resource timing entry that appears after the seal is recorded by name, so a late entry can be told from a new request.
  const lateResources = [];
  const resourceObserver = new PerformanceObserver(list => { for (const e of list.getEntries()) lateResources.push({ name: e.name, initiatorType: e.initiatorType, startEpochMs: performance.timeOrigin + e.startTime, durationMs: e.duration, transferSize: e.transferSize }); });
  resourceObserver.observe({ type: 'resource' });
  // measureUserAgentSpecificMemory forces a collection, so it runs first and the idle control starts from a collected heap.
  const memoryBefore = await userAgentMemory('before-window');
  phases.idleStartEpochMs = epoch();
  await sleep(plan.idleMs);
  phases.idleEndEpochMs = epoch();
  setPhase('window');
  phases.windowStartEpochMs = epoch();
  const rounds = [], latencyRows = [];
  let firstRows = null;
  for (let round = 0; round < plan.rounds; round++) {
    const rows = await runCorpusRound(worker, corpus);
    if (round === 0) firstRows = rows;
    latencyRows.push(...rows);
    rounds.push(summarizeRows(rows));
  }
  phases.windowEndEpochMs = epoch();
  const visibilityAtWindowEnd = document.visibilityState;
  const memoryAfter = await userAgentMemory('after-window');
  const resourcesAfterWindow = performance.getEntriesByType('resource').length;
  resourceObserver.disconnect();
  worker.dispose();
  setPhase('disposed-settling');
  phases.disposedEpochMs = epoch();
  await sleep(plan.settleMs);
  phases.settledEpochMs = epoch();
  const runLatency = ids => latencyStats(latencyRows.filter(r => r.kind === 'run' && ids(r.id)).map(r => r.runWallMs));
  const compileLatency = ids => latencyStats(latencyRows.filter(r => r.kind === 'run' && ids(r.id)).map(r => r.compileWallMs));
  const heavy = id => ({ compileWallMs: compileLatency(x => x.startsWith(id)), runWallMs: runLatency(x => x.startsWith(id)),
    compileEngineMs: latencyStats(latencyRows.filter(r => r.id.startsWith(id)).map(r => r.compileMs)), imageBytes: firstRows.find(r => r.id.startsWith(id))?.imageBytes ?? null });
  const failures = rounds.flatMap((r, i) => r.failed.map(f => ({ round: i, ...f })));
  const result = {
    schema: 'khan-source-qualification-page-report-v1', transport,
    userAgent: navigator.userAgent, platform: navigator.platform, hardwareConcurrency: navigator.hardwareConcurrency, deviceMemoryGb: navigator.deviceMemory ?? null,
    crossOriginIsolated: !!globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext, sharedArrayBuffer: typeof SharedArrayBuffer === 'function',
    timerResolutionMs: timerMs, corpusShape, profile: SOURCE_PROFILE, plan: { rounds: plan.rounds, idleMs: plan.idleMs, settleMs: plan.settleMs, preSealSettleMs: plan.preSealSettleMs, delivery: plan.delivery, workerDeadlineMs: workerDeadlineMs ?? 'production default (10000)' },
    preload, seal, phases, resourceEntries: { beforeSeal: resourcesBeforeSeal, atSeal: resourcesAtSeal, afterWindow: resourcesAfterWindow, newAfterSeal: lateResources.slice(0, 20), scope: 'main-thread PerformanceResourceTiming only' },
    // Failure detail is bounded (a dead Worker fails every later case); counts stay exact.
    rounds: rounds.map(({ failed, ...counts }) => ({ ...counts, failedCount: failed.length })), failures: failures.slice(0, 40), failureCount: failures.length,
    passedAllRounds: failures.length === 0 && rounds.every(r => r.runPassed === r.runCases && r.rejectionsPassed === r.rejections),
    latency: { windowMs: phases.windowEndEpochMs - phases.windowStartEpochMs,
      compileWallMs: compileLatency(id => !id.startsWith('source-65536') && !id.startsWith('loop-')),
      runWallMs: runLatency(id => !id.startsWith('source-65536') && !id.startsWith('loop-')),
      sourceLargest: heavy('source-65536-bytes'), chainAdd31: heavy('chain-add-31'), affine: heavy('affine'), loop100000Resume: heavy('loop-100000-resume'), loop100000Resumes: firstRows.find(r => r.id.startsWith('loop-100000'))?.resumes ?? null,
      compilerPeakLinearMemoryBytesMax: Math.max(...latencyRows.map(r => r.peakLinearMemoryBytes ?? 0)) },
    rejectionTable: firstRows.filter(r => r.kind === 'reject').map(r => ({ id: r.id, status: r.status, expected: r.expected, actual: r.actual, staleRun: r.staleRun })),
    runTable: firstRows.filter(r => r.kind === 'run').map(r => ({ id: r.id, status: r.status, expected: r.expected, actual: r.actual ? { status: r.actual.status, fault: r.actual.fault, outputs: r.actual.outputs } : undefined, resumes: r.resumes, executed: r.executed, imageBytes: r.imageBytes })),
    loaderNegatives: negatives, userAgentMemory: [memoryBefore, memoryAfter], onLine: navigator.onLine, visibility: { atStart: visibilityAtStart, atWindowEnd: visibilityAtWindowEnd },
  };
  state.result = result; state.phase = 'done';
  status.textContent = `done passedAllRounds=${result.passedAllRounds}`;
  document.body.dataset.result = result.passedAllRounds ? 'passed' : 'failed';
  if (transport === 'post') await fetch('/__report', { method: 'POST', body: JSON.stringify(result) });
}

main().catch(async error => {
  state.error = errorText(error) + (error?.stack ? `\n${error.stack}` : ''); state.phase = 'error';
  status.textContent = state.error; document.body.dataset.result = 'failed';
  if (transport === 'post') { try { await fetch('/__report', { method: 'POST', body: JSON.stringify({ schema: 'khan-source-qualification-page-report-v1', error: state.error }) }); } catch { /* network sealed: harness times out and records the page state */ } }
});
