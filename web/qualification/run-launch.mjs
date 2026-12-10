#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, runPage, unmeasuredReason} from './engines.mjs';
import {VARIANTS as SCHEDULER_VARIANTS, startServer} from './run-scheduler.mjs';
import {sha256Hex} from '../web-policy.mjs';
import {validateWebManifest} from '../web-manifest.mjs';
import {planExecution} from '../execution-plan.mjs';
import {mintProbe} from '../implementation-selection.mjs';
import {launchRecord, workerPolicy} from '../launch-record.mjs';

/**
 * One decision record per launch, in real browsers (P011-T02/T03). The REAL `tasks` web-dist is served under nine
 * deployments (the five scheduler variants plus four strict Worker-CSP variants that exercise the worker-src -> child-src ->
 * script-src -> default-src fallback chain). For each, launch-page.mjs reports what the dist's loader and scheduler actually did.
 * The runner then builds the record: the execution plan (cpu-only over the probes the page reported), the scheduler prediction
 * from the manifest's declared fallbacks plus the facts and the served CSP text, and the observed attempts; it requires the
 * prediction and the observation to agree AND the landing mode to equal an expectation written down per variant, independently
 * of both. A disagreement is retained, never adjusted.
 * Usage: run-launch.mjs --dists <dists dir> --out <receipt dir> [--only <engine id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const PORT_SCRUB = text => String(text).replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT').replace(/\/tmp\/khan-qual-[A-Za-z0-9]+/g, '<temp-profile>');
const ISOLATION = {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'};
const WORKER_CSP = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; object-src 'none'; base-uri 'none'";
let currentOrigin = 'http://127.0.0.1:0';

/** Strict CSP variants of the document; the Worker scripts keep the fixed strict Worker policy. */
const strict = ({id, description, directives, expect, expectWorker}) => ({
  id, description, induce_worker_failure: false, scenario: 'launch', served_hash: null, worker_allowed: expectWorker,
  headers: {assets: {'x-content-type-options': 'nosniff'}, worker: {'content-security-policy': WORKER_CSP, 'cross-origin-embedder-policy': 'require-corp', 'x-content-type-options': 'nosniff'},
    get document() { return {'content-security-policy': `default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; ${directives()}; connect-src 'self'; object-src 'none'; base-uri 'none'`.replace('; ;', ';'), ...ISOLATION, 'x-content-type-options': 'nosniff'}; }},
  expect,
});
const ISOLATED_ALLOWED = {shared: 'shared-memory-workers', dedicated: 'dedicated-worker', main: 'main-realm', default: 'dedicated-worker'};
const ISOLATED_DENIED = {shared: 'main-realm', dedicated: 'main-realm', main: 'main-realm', default: 'main-realm'};
const EXTRA = [
  strict({id: 'isolated-no-worker-src', description: "worker-src and child-src absent: script-src 'self' governs Worker scripts, so Workers are allowed", directives: () => "frame-ancestors 'none'", expect: ISOLATED_ALLOWED, expectWorker: true}),
  strict({id: 'isolated-child-src-none', description: "worker-src absent, child-src 'none' precedes script-src in the fallback chain: Workers are denied", directives: () => "child-src 'none'", expect: ISOLATED_DENIED, expectWorker: false}),
  strict({id: 'isolated-worker-src-blob-only', description: 'worker-src blob: only: a same-origin URL Worker script is denied', directives: () => 'worker-src blob:', expect: ISOLATED_DENIED, expectWorker: false}),
  strict({id: 'isolated-worker-src-explicit-origin', description: 'worker-src names the page origin explicitly (no self keyword): allowed', directives: () => `worker-src ${currentOrigin}`, expect: ISOLATED_ALLOWED, expectWorker: true}),
];
export const VARIANTS = [...SCHEDULER_VARIANTS.map(variant => ({...variant, worker_allowed: !/worker-src 'none'/.test(variant.headers.document['content-security-policy'])})), ...EXTRA];

const MODE_KEY = {'shared-memory-workers': 'shared', 'dedicated-worker': 'dedicated', 'main-realm': 'main', default: 'default'};

function judge(variant, report, scheduler, manifest, origin) {
  const invariants = []; const divergences = [];
  const fail = (what, detail) => invariants.push({what, detail});
  const diverge = (key, expected, observed) => divergences.push({key, expected, observed});
  const csp = variant.headers.document['content-security-policy'];
  const policy = workerPolicy(csp, origin);
  if ((policy === 'allowed') !== variant.worker_allowed) fail('the CSP evaluator disagrees with the per-variant expectation written down independently', {csp, policy, expected_allowed: variant.worker_allowed});
  const facts = {...report.facts, workerPolicy: policy};
  const execution = planExecution({manifest, policy: 'cpu-only', probe: mintProbe({ready: false, code: 'NOT_ATTEMPTED'}), host: {probes: report.selection.probes}});
  if (execution.cpu.feature_set !== report.selection.feature_set) fail('the execution plan chose another feature set than the browser loader', {plan: execution.cpu.feature_set, loader: report.selection.feature_set});
  const records = [];
  for (const row of report.rows) {
    if (row.submit_error) { fail(`${row.name} @ ${row.requested}: submission refused`, row.submit_error); continue; }
    if (row.status === 'success' && row.value_ok !== true) fail(`${row.name} @ ${row.requested}: values differ from the reference`, row);
    const requested = row.requested === 'default' ? undefined : row.requested;
    let record;
    try { record = launchRecord({execution, scheduler, kind: row.kind, requested, facts, observed: {selected: row.selected, attempts: row.attempts, refusal: row.refusal}}); }
    catch (error) { fail(`${row.name} @ ${row.requested}: the observed attempts are not a path through the declared fallbacks`, error.message); continue; }
    records.push({name: row.name, requested: row.requested, record: {scheduler: record.scheduler}});
    if (!record.scheduler.agreement.matches) diverge(`${row.name} @ ${row.requested}: prediction from manifest + facts + served CSP`, JSON.stringify(record.scheduler.predicted), JSON.stringify(record.scheduler.observed));
    if (row.kind === 'parallel-map' && row.name === 'map.square') {
      const wanted = variant.expect[MODE_KEY[row.requested]];
      if (row.selected !== wanted) diverge(`landing mode of ${row.requested} (written down per variant)`, wanted, row.selected);
    }
    if (row.status !== 'success' && row.kind !== 'shared-map') fail(`${row.name} @ ${row.requested}: equivalent task did not succeed`, row);
    if (row.kind === 'shared-map' && row.status === 'failed' && row.refusal !== 'W010') fail('shared-map failed with something other than the typed thread-required error', row);
  }
  if (report.worker_spy.live_after_run !== 0) fail('Workers were left alive after the run', report.worker_spy);
  return {id: variant.id, description: variant.description, status: invariants.length ? 'fail' : divergences.length ? 'observed-divergence' : 'pass', invariant_failures: invariants, divergences,
    served_document_csp: csp, worker_policy_evaluated: policy, execution: {backend: execution.backend, reason: execution.reason, table_order: execution.table_order, feature_set: execution.cpu.feature_set, rejected: execution.cpu.rejected},
    facts, loader_feature_set: report.selection.feature_set, records, env: report.env, worker_spy: report.worker_spy, violations: report.violations};
}

export const UNMEASURED_GATES = [
  {id: 'webkit-engines', reason: 'No remote-control protocol is wired for WebKitGTK/Epiphany in this runner.'},
  {id: 'trusted-types-and-nonce-policies', reason: 'Trusted Types, nonce and report-only CSP variants are exercised by the policy suite, not by this launch record.'},
  {id: 'gpu-backend-in-the-record', reason: 'The tasks package is CPU-only, so the execution plan here is the cpu-only row; GPU rows are covered by test/execution-plan.test.mjs on the fake device and by the WebGPU runtime receipts.'},
  {id: 'production-cdn-headers', reason: 'Headers came from a loopback Node server; no CDN or HTTPS origin was involved.'},
];

async function main() {
  const dists = resolve(argument('--dists') ?? (() => { throw new Error('missing --dists <dists directory>'); })());
  const outDirectory = resolve(argument('--out') ?? (() => { throw new Error('missing --out <receipt directory>'); })());
  const only = argument('--only');
  const catalog = JSON.parse(readFileSync(join(dists, 'dists.json'), 'utf8'));
  const entry = catalog.dists.find(item => item.name === 'tasks');
  if (!entry) throw new Error('dists.json lists no dist `tasks` (rebuild with build-dists.mjs)');
  const distRoot = join(dists, entry.directory);
  const manifestBytes = readFileSync(join(distRoot, 'khan.web.json'));
  if (sha256Hex(manifestBytes) !== entry.manifest_sha256) throw new Error('dist manifest does not match dists.json manifest_sha256');
  const webManifest = JSON.parse(manifestBytes);
  const manifest = validateWebManifest(webManifest);
  const distFiles = new Map(webManifest.files.map(file => [file.path, file]));
  const paths = {manifest: 'khan.web.json', loader: webManifest.package.loader};
  mkdirSync(outDirectory, {recursive: true});
  const summaries = [];
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const receipt = {schema_version: 1, kind: 'khan-browser-launch-receipt', profile_id: engine.id, qualification: 'not-qualified', publication_authorized: false,
      scope: 'one decision record per launch (execution plan + structured-task scheduler prediction vs observation) of the real tasks web-dist under nine deployments, loopback http, one Linux host',
      measured_at_utc: new Date().toISOString(), host: hostInfo(engine), engine: engineInfo(engine),
      inputs: {compiler_sha256: catalog.compiler.sha256, dist: {name: entry.name, manifest_sha256: entry.manifest_sha256, build_id: entry.build_id}, scheduler_declaration: webManifest.scheduler, variants: VARIANTS.map(variant => variant.id)}};
    if (!existsSync(engine.path)) { receipt.status = 'unmeasured'; receipt.reason = 'executable not present on this host'; receipt.variants = []; }
    else if (engine.family === 'webkit') { receipt.status = 'unmeasured'; receipt.reason = 'no remote-control protocol is wired for WebKit in this runner'; receipt.variants = []; }
    else {
      const results = []; let flags = [];
      for (const variant of VARIANTS) {
        let resolveReport; const reported = new Promise(done => { resolveReport = done; });
        const server = await startServer(distRoot, distFiles, paths, VARIANTS, body => (body.progress ? undefined : resolveReport(body)), 'launch-page.mjs');
        currentOrigin = server.origin;
        const run = await runPage(engine, {url: `${server.origin}/v/${variant.id}/`, report: reported, timeoutMs: 180000});
        await new Promise(done => setTimeout(done, 200));
        server.close();
        flags = run.flags ?? flags;
        results.push(run.body?.ok ? judge(variant, run.body, webManifest.scheduler, manifest, server.origin)
          : {id: variant.id, description: variant.description, status: 'no-report', reason: PORT_SCRUB(unmeasuredReason(run)).slice(0, 500), stderr_tail: PORT_SCRUB(run.stderr ?? '').slice(-300)});
        console.log(engine.id, variant.id, results.at(-1).status, results.at(-1).divergences?.length ?? '', results.at(-1).invariant_failures?.length ?? '');
      }
      receipt.browser = {flags: flags.map(PORT_SCRUB)};
      receipt.variants = results;
      const counts = {variants: results.length, pass: 0, 'observed-divergence': 0, fail: 0, 'no-report': 0};
      for (const result of results) counts[result.status] += 1;
      receipt.counts = counts;
      receipt.status = counts['no-report'] === counts.variants ? 'unmeasured' : counts['no-report'] ? 'partially-measured' : counts.fail ? 'failed' : counts['observed-divergence'] ? 'observed-with-divergences' : 'observed-all-passed';
      if (receipt.status === 'unmeasured') receipt.reason = results[0].reason;
    }
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    summaries.push({file: `${engine.id}.json`, profile_id: engine.id, status: receipt.status, counts: receipt.counts, reason: receipt.reason});
    console.log(engine.id, receipt.status, receipt.counts ? JSON.stringify(receipt.counts) : receipt.reason);
  }
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify({schema_version: 1, kind: 'khan-browser-launch-index', qualification: 'not-qualified', publication_authorized: false, variants: VARIANTS.map(variant => ({id: variant.id, description: variant.description})), receipts: summaries, unmeasured_gates: UNMEASURED_GATES}, null, 1)}\n`);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) { await main(); process.exit(0); }
