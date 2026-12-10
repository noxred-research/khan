#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {buildOfflineRelease, hybridDist, readDist} from '../web-dist-offline.mjs';
import {engineInfo, engines, hostInfo, launchEngine, unmeasuredReason} from './engines.mjs';
import {createOfflineServer} from './offline-server.mjs';

/**
 * Offline update / rollback / mixed-version qualification (K028-AC02, P011-T05, P013-T05) of real production web-dists
 * in every locally installed browser engine. One browser launch per pass; the control page (offline-page.mjs) registers
 * the existing offline service worker and drives every scenario through same-origin iframes. An engine whose mode has no
 * usable service worker is `unmeasured` with the observed reason; nothing is inferred for it.
 * Usage: run-offline.mjs --dists <directory with a/ b/ c/ and dists.json> --out <receipt directory> [--only <profile-id>] [--timeout <seconds>]
 */
function argument(name, fallback) {
  const at = process.argv.indexOf(name);
  return at >= 0 ? process.argv[at + 1] : fallback;
}

export const SCENARIO_IDS = [
  'register-and-stage-release-a', 'offline-reload-release-a-zero-release-requests', 'update-to-release-b-with-open-a-document', 'rollback-to-release-a',
  'mixed-version-refused-at-offline-layer', 'two-documents-spanning-update-coherent', 'corrupt-and-partial-updates-keep-active-release', 'bounded-retention-eviction-and-busy',
  'private-or-access-approval-refuses-registration', 'service-worker-script-update-keeps-stale-control-coherent', 'wasm-bytes-under-base-paths-refused-at-offline-staging', 'mixed-version-refused-at-loader-layer',
];

export const UNMEASURED_GATES = [
  {id: 'quota-denial', reason: 'no storage quota was exhausted in any engine; QuotaExceededError handling is covered only by the Node test with a synthetic denying CacheStorage'},
  {id: 'os-level-multi-tab', reason: 'documents were same-origin iframes of one control page in one browsing context group; no separate OS-level tabs or windows were driven'},
  {id: 'persistent-storage-eviction-under-pressure', reason: 'no browser-initiated CacheStorage eviction, storage-pressure or clear-site-data event was induced; only the explicit bounded retention policy was exercised'},
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK builds are not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator; every iOS browser uses WebKit and was not run'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'mobile-firefox-and-other-mobile-browsers', reason: 'no mobile device was driven'},
  {id: 'windows-hosts', reason: 'no Windows host; Chrome, Edge and Firefox on Windows were not run'},
  {id: 'macos-hosts-chrome-firefox-edge', reason: 'no macOS host'},
  {id: 'older-and-beta-channels', reason: 'only the single installed build of each channel was run; no minimum-version claim follows'},
  {id: 'production-access-protected-origin', reason: 'no production origin behind a Cloudflare Access or other authenticating gateway was exercised; the Access-protected cases are synthetic cf-access-* headers and approval flags'},
  {id: 'https-origin', reason: 'only http://127.0.0.1 (a secure context by exception) was served; no HTTPS origin, certificate or CDN/HTTP-cache layering was exercised'},
  {id: 'real-deployment-headers-and-cdn', reason: 'only the fixture server headers were used; no production CSP, cache-control, compression or CDN behaviour was measured'},
];

/** Real dists to releases. `A` and `B` are different builds; `C` is a third build; hybrids mix B's manifest with A's bytes. */
export function buildPlan(dists) {
  const load = name => {
    const entry = dists.dists.find(item => item.name === name);
    return {entry, dist: readDist(join(dists.root, entry.directory))};
  };
  const [a, b, c] = ['a', 'b', 'c'].map(load);
  const release = ({dist, entry}, options = {}) => buildOfflineRelease(dist, {call: entry.call, ...options});
  const hybrid = (kind, options = {}) => {
    const mixed = hybridDist(b.dist, a.dist, kind);
    return buildOfflineRelease(mixed, {call: b.entry.call, releaseId: `mix-${kind.replaceAll(/[^a-z]/g, '').slice(0, 24)}-${b.dist.buildId.slice(0, 12)}`, ...options});
  };
  const releases = new Map([
    ['A', release(a)], ['B', release(b)], ['C', release(c)],
    ['MIX_WRONG_PATH', hybrid('wasm-bytes-under-base-paths')],
    ['MIX_FORGED', hybrid('prefix-forged-digest')],
    ['MIX_SELFC', hybrid('self-consistent-rewrite', {verifyAll: true})],
    ['MIX_FOREIGN', hybrid('manifest-over-foreign-files')],
  ]);
  return {releases, dists: {a: a.entry, b: b.entry, c: c.entry}};
}

function releaseSummary(plan) {
  return Object.fromEntries([...plan.releases].map(([name, release]) => [name, {
    release_id: release.releaseId, claimed_build_id: release.buildId, offline_manifest_sha256: release.offlineManifestSha256,
    assets: release.manifest.assets.length, bytes: release.manifest.assets.reduce((total, asset) => total + asset.size, 0),
  }]));
}

/** Receipts name no scratch profile directory: the flag stays, its temporary path does not. */
const portableFlags = flags => flags.map((flag, at) => flag.startsWith('--user-data-dir=') ? '--user-data-dir=<private profile>' : flags[at - 1] === '--profile' ? '<private profile>' : flag);

async function runPass(engine, plan, {headed, timeoutMs}) {
  const fixture = createOfflineServer({releases: plan.releases});
  const port = await fixture.listen();
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/offline/`, {headed});
  const outcome = await Promise.race([
    fixture.report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolve => setTimeout(() => resolve({timeout: true}), timeoutMs)),
  ]);
  const stderr = launched.stderr();
  const flags = portableFlags(launched.flags);
  const counters = fixture.counters();
  launched.stop();
  fixture.close();
  return {...outcome, stderr, flags, counters};
}

function summarize(result) {
  const {body, counters} = result;
  const rows = body.report.results;
  const checks = rows.flatMap(row => row.checks);
  return {
    status: body.report.counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures',
    cross_origin_isolated: body.environment.cross_origin_isolated, secure_context: body.environment.secure_context,
    service_worker: body.service_worker, unregistered_at_end: body.unregistered,
    counts: {...body.report.counts, checks: checks.length, checks_passed: checks.filter(entry => entry.ok).length, checks_failed: checks.filter(entry => !entry.ok).length},
    scenarios: rows,
    failures: rows.filter(row => row.status === 'failed').map(row => ({id: row.id, exception: row.exception, failed_checks: row.checks.filter(entry => !entry.ok)})),
    // Totals the fixture server observed over the whole pass; per-scenario deltas are inside each scenario's checks.
    server_requests: {release_requests_total: counters.total, served: counters.served, refused_by_network_cut: counters.refused, faulted: counters.faulted, undeclared: counters.undeclared, by_release: counters.by_release, non_release_requests: counters.other_requests},
  };
}

async function measureEngine(engine, plan, timeoutMs) {
  const modes = engine.family === 'webkit' ? [['xvfb-headed', true]] : [['headless', false], ['xvfb-headed', true]];
  const passes = {};
  for (const [name, headed] of modes) {
    const result = await runPass(engine, plan, {headed, timeoutMs});
    if (result.body?.ok && result.body.report) {
      passes[name] = {flags: result.flags, ...summarize(result)};
      passes[name].user_agent = result.body.environment.user_agent;
      break;
    }
    const unmeasured = result.body?.ok ? result.body.unmeasured : null;
    const reason = unmeasured ? `${unmeasured.phase}: ${unmeasured.reason}` : unmeasuredReason(result);
    passes[name] = {status: 'unmeasured', flags: result.flags, reason, environment: result.body?.environment, stderr_tail: result.stderr, server_requests: {release_requests_total: result.counters.total}};
  }
  return passes;
}

function receiptFor(engine, plan, dists, passes, userAgent) {
  const states = Object.values(passes).map(pass => pass.status);
  const measured = states.filter(status => status !== 'unmeasured');
  const status = measured.length === 0 ? 'unmeasured' : states.some(state => state === 'observed-with-failures') ? 'observed-with-failures' : 'observed-all-passed';
  return {
    schema_version: 1, kind: 'khan-browser-offline-update-receipt', profile_id: engine.id,
    qualification: 'not-qualified', publication_authorized: false,
    scope: 'offline start from a coherent cached release, update to a new build_id, rollback, mixed-version refusal at the offline and loader layers, corrupt/partial/Access-protected/stalled updates, bounded retention/eviction/busy and stale service-worker control, driven through the existing OfflineReleaseCache and service worker over real production web-dists on one local engine; loopback http only; no quota, OS-level tab, storage-pressure, HTTPS or production-origin measurement',
    measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: {...engineInfo(engine), ...(userAgent ? {user_agent: userAgent} : {})},
    inputs: {compiler_sha256: dists.compiler.sha256, dists: Object.fromEntries(Object.entries(plan.dists).map(([key, entry]) => [key, {name: entry.name, build_id: entry.build_id, manifest_sha256: entry.manifest_sha256, source_sha256: entry.source_sha256}])),
      releases: releaseSummary(plan), required_scenarios: SCENARIO_IDS},
    passes, status,
    ...(status === 'unmeasured' ? {reason: Object.values(passes).map(pass => pass.reason).join(' | ')} : {}),
  };
}

function writeIndex(outDirectory, dists, plan) {
  const receipts = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => {
    const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8'));
    return {file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, receipt};
  });
  const blocked = receipts.filter(entry => entry.status === 'unmeasured').map(entry => ({id: entry.profile_id, kind: 'installed-but-not-runnable', reason: entry.receipt.reason, missing_shared_libraries: entry.receipt.engine.missing_shared_libraries}));
  const index = {
    schema_version: 1, kind: 'khan-browser-offline-update-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of offline update/rollback/mixed-version scenarios on one headless-or-xvfb Linux host over synthetic loopback http. No environment here is a support-ledger qualified state.',
    compiler_sha256: dists.compiler.sha256,
    dists: Object.fromEntries(Object.entries(plan.dists).map(([key, entry]) => [key, {build_id: entry.build_id, manifest_sha256: entry.manifest_sha256}])),
    required_scenarios: SCENARIO_IDS,
    receipts: receipts.map(({receipt, ...entry}) => entry),
    unmeasured_gates: [...blocked, ...UNMEASURED_GATES],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

async function main() {
  const root = resolve(argument('--dists', ''));
  if (!argument('--dists') || !existsSync(join(root, 'dists.json'))) throw new Error('--dists <directory containing dists.json> is required');
  const outDirectory = resolve(argument('--out', ''));
  if (!argument('--out')) throw new Error('--out <receipt directory> is required');
  const only = argument('--only');
  const timeoutMs = Number(argument('--timeout', '300')) * 1000;
  const dists = {...JSON.parse(readFileSync(join(root, 'dists.json'), 'utf8')), root};
  const plan = buildPlan(dists);
  mkdirSync(outDirectory, {recursive: true});
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    let passes; let userAgent;
    if (!existsSync(engine.path)) {
      passes = {none: {status: 'unmeasured', reason: 'executable not present on this host'}};
    } else {
      passes = await measureEngine(engine, plan, timeoutMs);
      userAgent = Object.values(passes).find(pass => pass.user_agent)?.user_agent;
    }
    const receipt = receiptFor(engine, plan, dists, passes, userAgent);
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    console.log(engine.id, receipt.status, Object.entries(passes).map(([name, pass]) => `${name}:${pass.status}${pass.counts ? ` ${pass.counts.passed}/${pass.counts.cells} scenarios ${pass.counts.checks_passed}/${pass.counts.checks} checks` : ''}${pass.reason ? ` (${pass.reason.slice(0, 120)})` : ''}`).join(' '));
  }
  writeIndex(outDirectory, dists, plan);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  await main();
  process.exit(0);
}
