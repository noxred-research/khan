#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, runPage, unmeasuredReason} from './engines.mjs';
import {canonicalJson, compareHeaders, normalizeHeaders, policyHash, sha256Hex} from '../web-policy.mjs';

/**
 * K025-AC01/AC02/AC03/AC04 in real browsers. The REAL `tasks` web-dist (built by `khan build --wasm-feature-sets`, see
 * build-dists.mjs) is served under five deployments; in each, scheduler-page.mjs asks the dist's own structured-task scheduler
 * to run the same tasks in every declared mode and reports what actually ran. A mode that cannot start must fall back
 * along the manifest's declared equivalent entries or fail with the typed W010 error; values must equal an independent
 * JavaScript reference in every mode that ran. The receipt binds each deployment's served policy hash to the response
 * heads the server actually serialised, and states per engine where the engine's behaviour differs from the expectation.
 * One browser launch per (engine, deployment). Usage: run-scheduler.mjs --dists <dists dir> --out <receipt dir> [--only <engine id>] [--variants id,id]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };

const DOCUMENT_CSP = workerSource => `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src ${workerSource}; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'`;
const WORKER_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; object-src 'none'; base-uri 'none'";
const ISOLATION = {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'};
const headers = ({isolated, workerSource = "'self'"}) => ({
  assets: {'x-content-type-options': 'nosniff'},
  document: {'content-security-policy': DOCUMENT_CSP(workerSource), ...(isolated ? ISOLATION : {}), 'x-content-type-options': 'nosniff'},
  worker: {'content-security-policy': WORKER_CSP, ...(isolated ? {'cross-origin-embedder-policy': 'require-corp'} : {}), 'x-content-type-options': 'nosniff'},
});

/**
 * Expected landing mode per requested mode, derived from the deployment alone (not from any browser's behaviour):
 * `shared`/`dedicated`/`main`/`default` are the requested modes of equivalent tasks; `reasons` is the first unavailable
 * reason the scheduler should report for a shared-memory request (`exact` names the classification expected when the
 * Worker constructor itself is denied).
 */
export const VARIANTS = [
  {id: 'isolated', description: 'COOP same-origin + COEP require-corp; worker-src self: every mode can run',
    headers: headers({isolated: true}), induce_worker_failure: false,
    expect: {shared: 'shared-memory-workers', dedicated: 'dedicated-worker', main: 'main-realm', default: 'dedicated-worker', shared_map: 'success', shared_reason: null, worker_reason: null}},
  {id: 'non-isolated', description: 'no COOP/COEP; worker-src self: shared memory is unavailable, message passing runs',
    headers: headers({isolated: false}), induce_worker_failure: false,
    expect: {shared: 'dedicated-worker', dedicated: 'dedicated-worker', main: 'main-realm', default: 'dedicated-worker', shared_map: 'W010', shared_reason: 'not-cross-origin-isolated', worker_reason: null}},
  {id: 'isolated-worker-src-none', description: "isolated, but worker-src 'none': Worker creation is denied by CSP; only single-thread can run",
    headers: headers({isolated: true, workerSource: "'none'"}), induce_worker_failure: false,
    expect: {shared: 'main-realm', dedicated: 'main-realm', main: 'main-realm', default: 'main-realm', shared_map: 'W010', shared_reason: 'worker-csp-denied', worker_reason: 'worker-csp-denied'}},
  {id: 'non-isolated-worker-src-none', description: "not isolated and worker-src 'none': two fallbacks in a row, ending in single-thread",
    headers: headers({isolated: false, workerSource: "'none'"}), induce_worker_failure: false,
    expect: {shared: 'main-realm', dedicated: 'main-realm', main: 'main-realm', default: 'main-realm', shared_map: 'W010', shared_reason: 'not-cross-origin-isolated', worker_reason: 'worker-csp-denied'}},
  {id: 'isolated-worker-constructor-fails', description: 'isolated and CSP-clean, but the Worker constructor is made to throw in the page (induced creation failure)',
    headers: headers({isolated: true}), induce_worker_failure: true,
    expect: {shared: 'main-realm', dedicated: 'main-realm', main: 'main-realm', default: 'main-realm', shared_map: 'W010', shared_reason: 'worker-create-failed', worker_reason: 'worker-create-failed'}},
].map(variant => ({...variant, scenario: 'scheduler', serving: {dist_origin: 'same', induce_worker_failure: variant.induce_worker_failure}, served_hash: policyHash({scenario: 'scheduler', serving: {dist_origin: 'same', induce_worker_failure: variant.induce_worker_failure}, headers: variant.headers})}));

export const BUDGETS = Object.freeze({max_event_loop_gap_ms: 250, note: 'declared before measurement; a loopback headless page is not a user-device budget'});
const PORT_SCRUB = text => String(text).replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT').replace(/\/tmp\/khan-qual-[A-Za-z0-9]+/g, '<temp-profile>');
const sortKeys = value => JSON.parse(canonicalJson(value));

function sentHead(response) {
  const raw = response._header;
  if (typeof raw !== 'string') throw new Error('response head was not serialised');
  const lines = raw.split('\r\n').filter(Boolean);
  const head = {};
  for (const line of lines.slice(1)) {
    const at = line.indexOf(':'); const name = line.slice(0, at).toLowerCase(); const value = line.slice(at + 1).trim();
    head[name] = name in head ? `${head[name]}, ${value}` : value;
  }
  return {status: Number(/^HTTP\/1\.1 (\d+)/.exec(lines[0])?.[1]), headers: head};
}

export async function startServer(distRoot, distFiles, paths, variants, onReport, pageFile = 'scheduler-page.mjs') {
  const byId = new Map(variants.map(variant => [variant.id, variant]));
  const records = [];
  let origin;
  const classify = relative => (relative === 'khan.web.json' ? 'manifest' : distFiles.get(relative)?.role ?? 'unknown');
  const respond = (response, variant, cls, status, head, body) => {
    for (const [name, value] of Object.entries({'cache-control': 'no-store', ...head})) if (value !== null && value !== undefined) response.setHeader(name, value);
    response.writeHead(status); response.end(body);
    records.push({variant: variant?.id, cls, ...sentHead(response)});
  };
  const server = http.createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    if (url.pathname === '/report' && request.method === 'POST') {
      const chunks = []; request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { onReport(JSON.parse(Buffer.concat(chunks))); respond(response, undefined, 'report', 200, {'content-type': 'application/json'}, '{}'); });
      return;
    }
    const parts = /^\/v\/([a-z0-9-]+)\/(.*)$/.exec(url.pathname);
    const variant = parts && byId.get(parts[1]);
    if (!variant) { respond(response, undefined, 'not-found', 404, {}); return; }
    const rest = parts[2];
    if (rest === '') {
      const config = {variant: variant.id, dist_base: `${origin}/v/${variant.id}/dist/`, paths, report_url: `${origin}/report`, induce_worker_failure: variant.induce_worker_failure};
      const html = `<!doctype html><meta charset="utf-8"><title>khan scheduler ${variant.id}</title><pre id="status">running</pre><script id="variant" type="application/json">${JSON.stringify(config).replace(/</g, '\\u003c')}</script><script type="module" src="page.mjs"></script>`;
      respond(response, variant, 'document', 200, {'content-type': 'text/html', ...variant.headers.document}, html);
      return;
    }
    if (rest === 'page.mjs') { respond(response, variant, 'page-script', 200, {'content-type': 'text/javascript', ...variant.headers.assets}, readFileSync(join(here, pageFile))); return; }
    const dist = /^dist\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(rest);
    if (dist) {
      const file = resolve(distRoot, dist[1]);
      if (!file.startsWith(`${distRoot}/`) || !existsSync(file)) { respond(response, variant, 'not-found', 404, {}); return; }
      const cls = classify(dist[1]);
      const media = cls === 'manifest' ? 'application/json' : distFiles.get(dist[1]).media_type;
      respond(response, variant, cls, 200, {'content-type': media, ...(cls === 'worker' ? variant.headers.worker : variant.headers.assets)}, readFileSync(file));
      return;
    }
    respond(response, variant, 'not-found', 404, {});
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  origin = `http://127.0.0.1:${server.address().port}`;
  return {records, origin, close() { server.closeAllConnections(); server.close(); }};
}

/** Per-class observed response heads and whether they equal the deployment's declared header sets. */
function servedSummary(variant, records) {
  const mine = records.filter(record => record.variant === variant.id && record.cls !== 'not-found');
  const declaredFor = cls => (cls === 'document' ? variant.headers.document : cls === 'worker' ? variant.headers.worker : ['page-script', 'wasm', 'loader', 'module', 'data', 'manifest'].includes(cls) ? variant.headers.assets : undefined);
  const summary = {}; const mismatches = [];
  for (const cls of [...new Set(mine.map(record => record.cls))].sort()) {
    const sets = new Map();
    for (const record of mine.filter(item => item.cls === cls)) { const normalized = normalizeHeaders(record.headers); sets.set(canonicalJson(normalized), normalized); }
    const declared = declaredFor(cls);
    const differences = declared === undefined ? [] : [...sets.values()].flatMap(set => compareHeaders(declared, set));
    if (differences.length || sets.size > 1) mismatches.push({class: cls, differences, distinct_header_sets: sets.size});
    summary[cls] = {count: mine.filter(item => item.cls === cls).length, headers: sets.size === 1 ? [...sets.values()][0] : [...sets.values()], equals_policy: declared === undefined ? 'no-declared-set' : !differences.length && sets.size === 1};
  }
  return {summary, mismatches};
}

/** Judge one page report. `invariants` can fail a variant (a wrong value is a bug in any mode); `divergences` are observed differences from the deployment's expectation. */
function judge(variant, report, records) {
  const invariants = []; const divergences = [];
  const fail = (what, detail) => invariants.push({what, detail});
  const diverge = (key, expected, observed) => divergences.push({key, expected, observed});
  const served = servedSummary(variant, records);
  if (served.mismatches.length) fail('served headers differ from the declared policy set', served.mismatches);
  const matrix = report.matrix;
  for (const row of matrix) {
    if (row.submit_error) { fail(`${row.name} @ ${row.requested}: submission refused`, row.submit_error); continue; }
    if (row.status === 'success' && row.matches_reference === false) fail(`${row.name} @ ${row.requested}: values differ from the JavaScript reference`, row);
    if (row.matches_failure === false) fail(`${row.name} @ ${row.requested}: failure differs from the lowest failing item`, row);
    if (row.output_equals_reference === false) fail(`${row.name} @ ${row.requested}: output differs from the item-ordered reference`, row);
    const last = row.attempts.at(-1);
    if (row.status === 'success' && !(last?.outcome === 'selected' && last.mode === row.declared_mode)) fail(`${row.name} @ ${row.requested}: result does not name the mode that ran`, row);
    if (row.declared_mode && row.requested !== 'default' && row.declared_mode !== row.requested && !row.attempts.some(attempt => attempt.outcome === 'unavailable' && attempt.reason)) fail(`${row.name} @ ${row.requested}: silent downgrade to ${row.declared_mode}`, row);
    if (row.status !== 'success' && row.name !== 'failure.guard') fail(`${row.name} @ ${row.requested}: equivalent task did not succeed`, row);
  }
  for (const name of [...new Set(matrix.map(row => row.name))]) {
    const digests = new Set(matrix.filter(row => row.name === name && row.value_digest).map(row => row.value_digest));
    if (digests.size > 1) fail(`${name}: values differ between modes`, [...digests]);
  }
  const expected = variant.expect;
  const key = {'shared-memory-workers': 'shared', 'dedicated-worker': 'dedicated', 'main-realm': 'main'};
  for (const row of matrix) {
    if (row.submit_error || row.name !== 'map.square') continue;
    const wanted = expected[key[row.requested]];
    if (row.declared_mode !== wanted) diverge(`landing mode of ${row.requested}`, wanted, row.declared_mode);
  }
  for (const row of report.defaults) {
    if (row.declared_mode !== expected.default) diverge(`default landing mode (${row.name})`, expected.default, row.declared_mode ?? row.submit_error?.message);
  }
  const sharedMap = report.shared_map;
  if (expected.shared_map === 'success') {
    if (!(sharedMap.status === 'success' && sharedMap.matches_reference)) diverge('shared-map', 'success with 524 in every cell', `${sharedMap.status} ${sharedMap.error?.code ?? ''}`);
  } else if (!(sharedMap.status === 'failed' && sharedMap.error?.code === 'W010')) diverge('shared-map', 'failed W010 (thread-required)', `${sharedMap.status} ${sharedMap.error?.code ?? sharedMap.submit_error?.message ?? ''}`);
  else if (sharedMap.attempts.length !== 1 || sharedMap.attempts[0].reason !== expected.shared_reason) diverge('shared-map reason classification', expected.shared_reason, sharedMap.attempts.map(attempt => attempt.reason));
  if (sharedMap.status === 'failed' && sharedMap.error?.code !== 'W010') fail('shared-map failed with something other than the typed thread-required error', sharedMap);
  // K025-AC01: without cross-origin isolation nothing shared-memory is attempted, not even a Worker for the handshake.
  if (expected.shared_reason === 'not-cross-origin-isolated' && sharedMap.worker_constructions !== 0) fail('a non-isolated page attempted shared-memory communication (a Worker was constructed for the shared-map request)', {worker_constructions: sharedMap.worker_constructions});
  const sharedRow = matrix.find(row => row.name === 'map.square' && row.requested === 'shared-memory-workers');
  const dedicatedRow = matrix.find(row => row.name === 'map.square' && row.requested === 'dedicated-worker');
  if (sharedRow?.attempts[0]?.outcome === 'unavailable' && expected.shared_reason && sharedRow.attempts[0].reason !== expected.shared_reason) diverge('reason classification (shared-memory request)', expected.shared_reason, sharedRow.attempts[0].reason);
  if (dedicatedRow?.attempts[0]?.outcome === 'unavailable' && expected.worker_reason && dedicatedRow.attempts[0].reason !== expected.worker_reason) diverge('reason classification (dedicated-worker request)', expected.worker_reason, dedicatedRow.attempts[0].reason);
  const life = report.lifecycle;
  for (const mode of ['shared-memory-workers', 'dedicated-worker', 'main-realm']) {
    const row = life[mode];
    if (!['success', 'failed'].includes(row.full_run.status) || row.full_run.matches_reference === false) fail(`lifecycle ${mode}: full run`, row.full_run);
    if (row.cancel.status !== 'cancelled' && !(row.cancel.status === 'success' && row.cancel.cancel_won === false)) fail(`lifecycle ${mode}: cancellation did not cancel`, row.cancel);
    if (row.deadline.status !== 'timed_out' && row.deadline.status !== 'success') fail(`lifecycle ${mode}: deadline`, row.deadline);
    for (const [what, gap] of [['full run', row.full_run.max_event_loop_gap_ms], ['cancellation', row.cancel.max_event_loop_gap_ms]]) {
      if (gap > BUDGETS.max_event_loop_gap_ms) diverge(`lifecycle ${mode}: ${what} event-loop gap over the declared budget (ms)`, `<= ${BUDGETS.max_event_loop_gap_ms}`, gap);
    }
  }
  if (life.dispose.status !== 'terminated' || life.dispose.scheduler_state !== 'disposed' || life.dispose.live_workers_after_dispose !== 0) fail('dispose did not terminate the task and every Worker', life.dispose);
  if (report.worker_spy.live_after_run !== 0) fail('Workers were left alive after the run', report.worker_spy);
  return {
    id: variant.id, description: variant.description, policy_hash: variant.served_hash, status: invariants.length ? 'fail' : divergences.length ? 'observed-divergence' : 'pass',
    invariant_failures: invariants, divergences, expectation: expected,
    headers_served: served.summary, served_headers_match_policy: !served.mismatches.length,
    env: report.env, declared: report.declared, matrix, defaults: report.defaults, shared_map: report.shared_map, lifecycle: life, worker_spy: report.worker_spy, violations: report.violations,
  };
}

export const UNMEASURED_GATES = [
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK (Epiphany) is not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'windows-and-macos-hosts', reason: 'only Linux x86_64 hosts were available'},
  {id: 'background-tab-and-mobile-throttling', reason: 'the pages ran in the foreground of a headless or Xvfb browser; background timer throttling, freeze and discard were not exercised against structured tasks'},
  {id: 'dom-and-gpu-realm-ownership', reason: 'structured tasks run scalar CPU Wasm only; DOM access and GPU realm ownership (P011-T03 realm clause, K025-AC04) are not exercised here'},
  {id: 'sustained-stress', reason: 'one 3000-item run and one cancellation per mode per deployment; no multi-hour or memory-pressure stress'},
  {id: 'embedded-cross-origin-deployments', reason: 'only top-level same-origin documents; the iframe and third-party embedding variants are in the policy suite'},
  {id: 'production-cdn-headers', reason: 'headers came from a loopback Node server; no CDN, Cloudflare Pages or HTTPS origin was involved'},
  {id: 'flags-and-experimental-builds', reason: 'no browser flag was needed or used for any result; flag-enabled runs are not part of this receipt'},
];

async function main() {
  const dists = resolve(argument('--dists') ?? (() => { throw new Error('missing --dists <dists directory>'); })());
  const outDirectory = resolve(argument('--out') ?? (() => { throw new Error('missing --out <receipt directory>'); })());
  const only = argument('--only');
  const variantFilter = argument('--variants')?.split(',');
  const manifest = JSON.parse(readFileSync(join(dists, 'dists.json'), 'utf8'));
  const entry = manifest.dists.find(item => item.name === 'tasks');
  if (!entry) throw new Error('dists.json lists no dist `tasks` (rebuild with build-dists.mjs)');
  const distRoot = join(dists, entry.directory);
  const webManifestBytes = readFileSync(join(distRoot, 'khan.web.json'));
  if (sha256Hex(webManifestBytes) !== entry.manifest_sha256) throw new Error('dist manifest does not match dists.json manifest_sha256');
  const webManifest = JSON.parse(webManifestBytes);
  const distFiles = new Map(webManifest.files.map(file => [file.path, file]));
  const paths = {manifest: 'khan.web.json', loader: webManifest.package.loader};
  const variants = VARIANTS.filter(variant => !variantFilter || variantFilter.includes(variant.id));
  mkdirSync(outDirectory, {recursive: true});
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const receipt = {
      schema_version: 1, kind: 'khan-browser-scheduler-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
      scope: 'structured-task scheduler equivalence (shared-memory / message-passing / single-thread), Worker-creation and CSP worker-src fallback, typed thread-required failure, cancellation, deadlines and disposal, per deployment, on one local engine; K025-AC01..AC04 observations, not qualification',
      measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
      inputs: {compiler_sha256: manifest.compiler.sha256, dist: {name: entry.name, manifest_sha256: entry.manifest_sha256, build_id: entry.build_id, files: entry.files, feature_sets: entry.feature_sets},
        scheduler_declaration: webManifest.scheduler, budgets: BUDGETS, variants: variants.map(variant => ({id: variant.id, policy_hash: variant.served_hash}))},
    };
    if (!existsSync(engine.path)) {
      receipt.status = 'unmeasured'; receipt.reason = 'executable not present on this host'; receipt.variants = [];
    } else {
      const results = [];
      let userAgent; let flags = [];
      for (const variant of variants) {
        let resolveReport; const reported = new Promise(done => { resolveReport = done; });
        const progress = [];
        const server = await startServer(distRoot, distFiles, paths, variants, body => (body.progress ? progress.push(body.progress) : resolveReport(body)));
        const run = await runPage(engine, {url: `${server.origin}/v/${variant.id}/`, report: reported, timeoutMs: 240000});
        await new Promise(done => setTimeout(done, 200));
        server.close();
        flags = run.flags ?? flags;
        if (run.body?.ok) {
          userAgent ??= run.body.env.user_agent;
          results.push(judge(variant, run.body, server.records));
        } else {
          results.push({id: variant.id, description: variant.description, policy_hash: variant.served_hash, status: 'no-report', reason: PORT_SCRUB(unmeasuredReason(run)).slice(0, 500), last_progress: progress.at(-1) ?? null, stderr_tail: PORT_SCRUB(run.stderr ?? '').slice(-300)});
        }
        console.log(engine.id, variant.id, results.at(-1).status, results.at(-1).divergences?.length ?? '', results.at(-1).invariant_failures?.length ?? '');
      }
      receipt.browser = {flags: flags.map(flag => PORT_SCRUB(flag))};
      if (userAgent) receipt.engine.user_agent = userAgent;
      receipt.variants = results;
      const counts = {variants: results.length, pass: 0, 'observed-divergence': 0, fail: 0, 'no-report': 0};
      for (const result of results) counts[result.status] += 1;
      receipt.counts = counts;
      receipt.status = counts['no-report'] === counts.variants ? 'unmeasured' : counts['no-report'] ? 'partially-measured' : counts.fail ? 'failed' : counts['observed-divergence'] ? 'observed-with-divergences' : 'observed-all-passed';
      if (receipt.status === 'unmeasured') receipt.reason = results[0].reason;
    }
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(sortKeys(receipt), null, 1)}\n`);
    console.log(engine.id, receipt.status, receipt.counts ? JSON.stringify(receipt.counts) : receipt.reason);
  }
  const files = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  const rows = files.map(file => ({file, receipt: JSON.parse(readFileSync(join(outDirectory, file), 'utf8'))}));
  const index = {
    schema_version: 1, kind: 'khan-browser-scheduler-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of the structured-task scheduler served from a loopback Node server on one Linux host. No environment here is a support-ledger qualified state.',
    compiler_sha256: manifest.compiler.sha256, dist: {name: entry.name, manifest_sha256: entry.manifest_sha256, build_id: entry.build_id}, budgets: BUDGETS,
    variants: variants.map(variant => ({id: variant.id, description: variant.description, policy_hash: variant.served_hash})),
    receipts: rows.map(({file, receipt}) => ({file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, counts: receipt.counts})),
    unmeasured_gates: [...rows.filter(row => row.receipt.status === 'unmeasured').map(row => ({id: row.receipt.profile_id, kind: 'installed-but-not-runnable', reason: row.receipt.reason, missing_shared_libraries: row.receipt.engine.missing_shared_libraries})), ...UNMEASURED_GATES],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await main();
  process.exit(0);
}
