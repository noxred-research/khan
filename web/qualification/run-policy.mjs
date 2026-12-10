#!/usr/bin/env node
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engineInfo, engines, hostInfo, launchEngine} from './engines.mjs';
import {
  NONCE_PLACEHOLDER, REPORT_URI_PLACEHOLDER, canonicalJson, compareHeaders, evaluateExpectations, fillPlaceholders, lintPolicy, newNonce, normalizeHeaders, policyFileSha256, policyHash, servedHashOverSets, sha256Hex, templateBack, weakensRequired,
} from '../web-policy.mjs';

/**
 * Serve the REAL web-dist under each policy fixture (khan/web/qualification/policies/*.policy.json) and measure what
 * each installed browser engine does: Wasm compile in the document realm and in a dedicated Worker, loader MIME refusal,
 * CSP violations, worker-src, frame-ancestors, COOP/COEP isolation and a second loopback origin. One browser launch per
 * engine walks every variant (the page POSTs /report and the reply names the next variant URL, so each variant is a
 * fresh document); a variant that stalls costs a relaunch at the next variant, recorded as such.
 * The server records the response head it actually serialised for every request, and the receipt binds the policy hash to
 * those observed headers. Where an engine differs from the fixture's expectation the result is `observed-divergence`.
 * Usage: run-policy.mjs --dists <dists directory> --out <receipt directory> [--dist a] [--only <engine id>] [--variants id,id]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = resolve(here, '..');
const policiesDirectory = join(here, 'policies');
const argument = (name, fallback) => { const at = process.argv.indexOf(name); return at >= 0 ? process.argv[at + 1] : fallback; };
const STALL_MS = Number(argument('--stall-ms', 75000));
/** How long to keep the last engine alive for report-to deliveries still queued by the Reporting API (Chromium batches them on a timer). */
const REPORT_GRACE_MS = Number(argument('--report-grace-ms', 90000));

const DEFAULT_MEDIA = {wasm: 'application/wasm', loader: 'text/javascript', module: 'text/javascript', worker: 'text/javascript', data: 'application/json', manifest: 'application/json'};
const PORT_SCRUB = text => String(text).replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT').replace(/\/tmp\/khan-qual-[A-Za-z0-9]+/g, '<temp-profile>');

export function loadPolicies(only) {
  const sums = new Map(readFileSync(join(policiesDirectory, 'policies.sha256'), 'utf8').trim().split('\n').map(line => { const [sum, name] = line.split(/\s+/); return [name, sum]; }));
  const files = readdirSync(policiesDirectory).filter(name => name.endsWith('.policy.json')).sort();
  if (files.length !== sums.size) throw new Error(`policies.sha256 lists ${sums.size} files but ${files.length} policy files exist`);
  return files.map(file => {
    const policy = JSON.parse(readFileSync(join(policiesDirectory, file), 'utf8'));
    const bytes = readFileSync(join(policiesDirectory, file));
    if (sha256Hex(bytes) !== sums.get(file)) throw new Error(`${file} does not match policies.sha256`);
    if (policyFileSha256(policy) !== sums.get(file)) throw new Error(`${file} is not in canonical form`);
    return {...policy, file, file_sha256: sums.get(file), served_hash: policyHash(policy)};
  }).filter(policy => !only || only.includes(policy.id));
}

/** Parse the serialised response head Node actually wrote (status line + header lines). */
function sentHead(response) {
  const raw = response._header;
  if (typeof raw !== 'string') throw new Error('response head was not serialised');
  const lines = raw.split('\r\n').filter(Boolean);
  const headers = {};
  for (const line of lines.slice(1)) {
    const at = line.indexOf(':');
    const name = line.slice(0, at).toLowerCase();
    const value = line.slice(at + 1).trim();
    headers[name] = name in headers ? `${headers[name]}, ${value}` : value;
  }
  return {status: Number(/^HTTP\/1\.1 (\d+)/.exec(lines[0])?.[1]), headers};
}

/** A variant is a report variant when a header value names the runner's report endpoint. */
const expectsReports = variant => JSON.stringify(variant.headers).includes(REPORT_URI_PLACEHOLDER);
const usesNonce = variant => JSON.stringify(variant.headers).includes(NONCE_PLACEHOLDER);

function htmlPage(variant, config, scriptSource, nonce) {
  const json = JSON.stringify(config).replace(/</g, '\\u003c');
  return `<!doctype html><meta charset="utf-8"><title>khan policy ${variant.id}</title><pre id="status">running</pre><script id="variant" type="application/json">${json}</script><script type="module"${nonce ? ` nonce="${nonce}"` : ''} src="${scriptSource}"></script>`;
}

/** The entries a CSP report body carries: legacy `report-uri` JSON ({"csp-report": {...}}) or Reporting API JSON ([{type, body}]). */
function parseReportBody(text) {
  try {
    const json = JSON.parse(text);
    if (Array.isArray(json)) return json.filter(item => item && typeof item === 'object').map(item => ({format: 'reporting-api', type: String(item.type ?? ''), disposition: String(item.body?.disposition ?? ''), effective_directive: String(item.body?.effectiveDirective ?? item.body?.['effective-directive'] ?? '')}));
    const body = json?.['csp-report'];
    if (body && typeof body === 'object') return [{format: 'report-uri', type: 'csp-violation', disposition: String(body.disposition ?? ''), effective_directive: String(body['effective-directive'] ?? body['violated-directive'] ?? '').split(' ')[0]}];
  } catch { /* not JSON */ }
  return [{format: 'unparsed', type: '', disposition: '', effective_directive: ''}];
}

async function startServers(distRoot, distFiles, distPaths, variants, hooks) {
  const byId = new Map(variants.map(variant => [variant.id, variant]));
  const records = [];
  let originMain;
  let originOther;
  const classify = relative => relative === 'khan.web.json' ? 'manifest' : (distFiles.get(relative)?.role ?? 'unknown');
  /** `headers` may carry placeholders and `body` may be a function of the substitutions, so a nonce is generated once per response and used for both. */
  const respond = (request, response, variant, cls, status, headers, body, extra = {}) => {
    const needsNonce = Object.values(headers).some(value => String(value ?? '').includes(NONCE_PLACEHOLDER));
    const substitutions = {nonce: needsNonce ? newNonce() : undefined, report_uri: variant ? `${originMain}/v/${variant.id}/csp-report` : undefined};
    const set = fillPlaceholders(Object.fromEntries(Object.entries({'cache-control': 'no-store', ...headers}).filter(([, value]) => value !== null && value !== undefined)), substitutions);
    for (const [name, value] of Object.entries(set)) response.setHeader(name, value);
    response.writeHead(status);
    response.end(typeof body === 'function' ? body(substitutions) : body);
    const head = sentHead(response);
    records.push({variant: variant?.id, cls, origin: request.socket.localPort === originMainPort() ? 'main' : 'other', method: request.method, status: head.status, headers: head.headers, nonce: substitutions.nonce, probe: request.headers['x-khan-probe'] === '1', ...extra});
  };
  const originMainPort = () => Number(new URL(originMain).port);
  const makeServer = side => http.createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const parts = /^\/v\/([a-z0-9-]+)\/(.*)$/.exec(url.pathname);
    const variant = parts && byId.get(parts[1]);
    const rest = parts?.[2];
    if (side === 'main' && url.pathname === '/report') {
      const cors = {'access-control-allow-origin': '*', 'access-control-allow-headers': 'content-type'};
      if (request.method === 'OPTIONS') { respond(request, response, undefined, 'report-preflight', 204, cors); return; }
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => {
        const body = JSON.parse(Buffer.concat(chunks));
        const next = hooks.report(body);
        respond(request, response, undefined, 'report', 200, {...cors, 'content-type': 'application/json'}, JSON.stringify({next}));
      });
      return;
    }
    if (variant && side === 'main' && rest === 'csp-report') {
      const cors = {'access-control-allow-origin': '*', 'access-control-allow-headers': 'content-type'};
      if (request.method === 'OPTIONS') { respond(request, response, variant, 'csp-report-preflight', 204, cors); return; }
      const chunks = [];
      let size = 0;
      request.on('data', chunk => { size += chunk.length; if (size <= 65536) chunks.push(chunk); });
      request.on('end', () => respond(request, response, variant, 'csp-report', 204, cors, undefined, {report_items: parseReportBody(Buffer.concat(chunks).toString('utf8')), report_content_type: request.headers['content-type'] ?? null}));
      return;
    }
    if (!variant) { respond(request, response, undefined, 'not-found', 404, {}); return; }
    const scenario = variant.scenario;
    const common = {variant: variant.id, scenario, dist_origin: variant.serving.dist_origin, paths: distPaths, report_url: `${originMain}/report`, client: variant.client ?? null};
    if (rest === 'page.mjs') {
      respond(request, response, variant, 'page-script', 200, {'content-type': 'text/javascript', ...variant.headers.assets}, readFileSync(join(webRoot, 'qualification/policy-page.mjs')));
      return;
    }
    if (side === 'main' && rest === '') {
      if (scenario === 'embed') {
        if (variant.serving.parent_origin === 'other') { respond(request, response, variant, 'parent-redirect', 302, {location: `${originOther}/v/${variant.id}/parent`}); return; }
        respond(request, response, variant, 'parent', 200, {'content-type': 'text/html'}, htmlPage(variant, {...common, scenario: 'embed-parent', parent_origin: 'same', child_url: `${originMain}/v/${variant.id}/child`}, 'page.mjs'));
        return;
      }
      const distBase = `${variant.serving.dist_origin === 'other' ? originOther : originMain}/v/${variant.id}/dist/`;
      respond(request, response, variant, 'document', 200, {'content-type': 'text/html', ...variant.headers.document}, substitutions => htmlPage(variant, {...common, dist_base: distBase}, 'page.mjs', substitutions.nonce));
      return;
    }
    if (side === 'main' && rest === 'child') {
      respond(request, response, variant, 'document', 200, {'content-type': 'text/html', ...variant.headers.document}, substitutions => htmlPage(variant, {...common, scenario: 'embed-child'}, 'page.mjs', substitutions.nonce));
      return;
    }
    if (side === 'other' && rest === 'parent' && scenario === 'embed') {
      respond(request, response, variant, 'parent', 200, {'content-type': 'text/html'}, htmlPage(variant, {...common, scenario: 'embed-parent', parent_origin: 'other', child_url: `${originMain}/v/${variant.id}/child`}, `${originOther}/v/${variant.id}/page.mjs`));
      return;
    }
    const dist = /^dist\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(rest ?? '');
    const wanted = variant.serving.dist_origin === 'other' ? 'other' : 'main';
    if (dist && side === wanted) {
      const file = resolve(distRoot, dist[1]);
      if (!file.startsWith(`${distRoot}/`) || !existsSync(file)) { respond(request, response, variant, 'not-found', 404, {}); return; }
      const cls = classify(dist[1]);
      const media = variant.serving.media_types ?? {};
      const type = Object.hasOwn(media, cls) ? media[cls] : DEFAULT_MEDIA[cls] ?? 'application/octet-stream';
      const headers = side === 'other' ? variant.headers.other_origin_assets : cls === 'worker' ? variant.headers.worker : variant.headers.assets;
      respond(request, response, variant, cls, 200, {...(type === null ? {} : {'content-type': type}), ...headers}, readFileSync(file));
      return;
    }
    respond(request, response, variant, 'not-found', 404, {});
  });
  const main = makeServer('main');
  const other = makeServer('other');
  await Promise.all([main, other].map(server => new Promise(done => server.listen(0, '127.0.0.1', done))));
  originMain = `http://127.0.0.1:${main.address().port}`;
  originOther = `http://127.0.0.1:${other.address().port}`;
  return {records, originMain, close() { for (const server of [main, other]) { server.closeAllConnections(); server.close(); } }};
}

/** One engine: one launch walks the variants; a stalled variant is recorded and the next variant starts a fresh launch. */
async function measureEngine(engine, variants, distRoot, distFiles, distPaths) {
  const reports = new Map();
  const failures = new Map();
  let current = 0;
  let wake;
  let nextEvent = new Promise(done => { wake = done; });
  const hooks = {
    report(body) {
      const expected = variants[current];
      if (!expected || body.variant !== expected.id) return null;
      if (body.ok) reports.set(expected.id, body); else failures.set(expected.id, `page error: ${PORT_SCRUB(body.error).slice(0, 400)}`);
      current += 1;
      const done = wake;
      nextEvent = new Promise(resolveNext => { wake = resolveNext; });
      done();
      return variants[current] ? `${servers.originMain}/v/${variants[current].id}/` : null;
    },
  };
  const servers = await startServers(distRoot, distFiles, distPaths, variants, hooks);
  /** Report variants whose page reported but whose endpoint has received nothing yet. */
  const pendingReports = () => variants.filter(variant => expectsReports(variant) && reports.has(variant.id) && !servers.records.some(record => record.variant === variant.id && record.cls === 'csp-report'));
  let reportGrace = {waited_ms: 0, still_missing: []};
  let launches = 0;
  let flags = [];
  let firstLaunchFailure;
  while (current < variants.length) {
    const startAt = current;
    const launched = launchEngine(engine, `${servers.originMain}/v/${variants[startAt].id}/`);
    launches += 1;
    flags = launched.flags;
    let ended;
    while (current < variants.length && !ended) {
      const stall = new Promise(done => setTimeout(() => done({stall: true}), STALL_MS));
      const event = await Promise.race([nextEvent.then(() => ({progress: true})), launched.exited.then(info => ({exited: info})), stall]);
      if (event.exited) ended = {reason: `browser exited: ${JSON.stringify(event.exited)}`, stderr: launched.stderr()};
      else if (event.stall) ended = {reason: `no report within ${STALL_MS} ms`, stderr: launched.stderr()};
    }
    if (!ended && pendingReports().length) {
      const started = Date.now();
      while (pendingReports().length && Date.now() - started < REPORT_GRACE_MS) {
        const outcome = await Promise.race([new Promise(done => setTimeout(() => done({tick: true}), 250)), launched.exited.then(info => ({exited: info}))]);
        if (outcome.exited) break;
      }
      reportGrace = {waited_ms: Date.now() - started, still_missing: pendingReports().map(variant => variant.id)};
    }
    launched.stop();
    if (ended) {
      if (startAt === current && launches === 1) firstLaunchFailure = ended;
      if (current < variants.length) { failures.set(variants[current].id, ended.reason); current += 1; }
    }
    if (firstLaunchFailure) break;
  }
  await new Promise(done => setTimeout(done, 200));
  servers.close();
  return {reports, failures, records: servers.records, launches, flags, firstLaunchFailure, origins: [servers.originMain], reportGrace};
}

const sortKeys = value => JSON.parse(canonicalJson(value));
const scrub = value => JSON.parse(PORT_SCRUB(JSON.stringify(value)));

const NON_POLICY_CLASSES = ['not-found', 'csp-report', 'csp-report-preflight'];
const ASSET_CLASSES = ['page-script', 'wasm', 'loader', 'module', 'data', 'manifest'];
const reportUriOf = (origin, variant) => `${origin}/v/${variant.id}/csp-report`;

/** Per-class observed response heads, and whether they equal the fixture's declared header sets. Nonces and the report endpoint are templated back first. */
function servedSummary(variant, records, reportUri) {
  const mine = records.filter(record => record.variant === variant.id);
  const classes = {};
  for (const record of mine.filter(item => !NON_POLICY_CLASSES.includes(item.cls))) {
    const entry = classes[record.cls] ??= {count: 0, statuses: new Set(), header_sets: new Map(), content_types: new Set()};
    entry.count += 1;
    entry.statuses.add(record.status);
    entry.content_types.add(record.headers['content-type'] ?? null);
    const normalized = templateBack(normalizeHeaders(record.headers), {report_uri: reportUri});
    entry.header_sets.set(canonicalJson(normalized), normalized);
  }
  const declaredFor = cls => cls === 'document' ? variant.headers.document : cls === 'worker' ? variant.headers.worker
    : ASSET_CLASSES.includes(cls) ? variant.headers.assets : undefined;
  const summary = {};
  const mismatches = [];
  for (const [cls, entry] of Object.entries(classes).sort(([a], [b]) => (a < b ? -1 : 1))) {
    const otherOrigin = mine.filter(record => record.cls === cls).every(record => record.origin === 'other');
    const declared = otherOrigin && variant.headers.other_origin_assets ? variant.headers.other_origin_assets : declaredFor(cls);
    const sets = [...entry.header_sets.values()];
    const differences = declared === undefined ? [] : sets.flatMap(set => compareHeaders(declared, set));
    if (differences.length || sets.length > 1) mismatches.push({class: cls, differences, distinct_header_sets: sets.length});
    summary[cls] = {count: entry.count, statuses: [...entry.statuses].sort(), content_types: [...entry.content_types].sort(), headers: sets.length === 1 ? sets[0] : sets, equals_policy: declared === undefined ? 'no-declared-set' : !differences.length && sets.length === 1};
  }
  return {summary, mismatches};
}

/**
 * Bind the receipt row to what was actually served: SHA-256 over the served-set shape (scenario, serving, header sets) built from the observed
 * response heads, against the same hash over the declared sets that were observed. Equal only when every observed set is a single header set
 * (after the per-response nonce and the report endpoint are templated back) and equals the declared one. `unobserved_sets` are declared sets
 * no response of this engine's run served (for example the Worker script of a variant whose Worker was refused before any fetch).
 */
function servedBinding(variant, records, reportUri) {
  const candidates = new Map();
  for (const record of records.filter(item => item.variant === variant.id && !NON_POLICY_CLASSES.includes(item.cls))) {
    const set = ASSET_CLASSES.includes(record.cls) ? (record.origin === 'other' && variant.headers.other_origin_assets ? 'other_origin_assets' : 'assets') : record.cls === 'document' || record.cls === 'worker' ? record.cls : undefined;
    if (!set || !variant.headers[set]) continue;
    const headers = templateBack(normalizeHeaders(record.headers), {report_uri: reportUri});
    if (!candidates.has(set)) candidates.set(set, new Map());
    candidates.get(set).set(canonicalJson(headers), headers);
  }
  const observedSets = [...candidates.keys()].sort();
  const single = observedSets.every(set => candidates.get(set).size === 1);
  const observedHeaders = Object.fromEntries(observedSets.map(set => [set, [...candidates.get(set).values()][0]]));
  const observedHash = single && observedSets.length ? servedHashOverSets(variant, observedHeaders, observedSets) : null;
  const declaredHash = servedHashOverSets(variant, variant.headers, observedSets);
  const unobserved = Object.keys(variant.headers).filter(set => !candidates.has(set)).sort();
  return {
    policy_hash: variant.served_hash, observed_sets: observedSets, unobserved_sets: unobserved, observed_hash: observedHash, declared_hash_of_observed_sets: declaredHash,
    equal: observedHash !== null && observedHash === declaredHash, covers_all_declared_sets: unobserved.length === 0, observedHeaders,
  };
}

function judge(variant, report, records, {originMain, policiesById}) {
  const reportUri = reportUriOf(originMain, variant);
  const served = servedSummary(variant, records, reportUri);
  const {observedHeaders, ...binding} = servedBinding(variant, records, reportUri);
  const mine = records.filter(record => record.variant === variant.id);
  // Facts only the server can know (the nonce it issued, the reports it received) join the page's observations under their own keys.
  const runnerObserved = {};
  let nonce;
  if (usesNonce(variant)) {
    const documents = mine.filter(record => record.cls === 'document' && record.nonce);
    const navigation = documents.filter(record => !record.probe).at(-1);
    nonce = {
      document_responses: documents.length, navigation_responses: documents.filter(record => !record.probe).length, distinct: new Set(documents.map(record => record.nonce)).size,
      entropy_bits: navigation ? Buffer.from(navigation.nonce, 'base64').length * 8 : null, script_nonce_matches_navigation: Boolean(navigation) && report.script_nonce === navigation.nonce,
    };
    runnerObserved['nonce.script_matches_navigation_header'] = String(nonce.script_nonce_matches_navigation);
    runnerObserved['nonce.distinct_per_response'] = String(nonce.document_responses >= 2 && nonce.distinct === nonce.document_responses);
  }
  let reportsReceived;
  if (expectsReports(variant)) {
    const received = mine.filter(record => record.cls === 'csp-report');
    const items = received.flatMap(record => record.report_items);
    const unique = key => [...new Set(items.map(item => item[key] || 'absent'))].sort().join(',') || 'none';
    reportsReceived = {endpoint: PORT_SCRUB(reportUri), requests: received.length, entries: items.length, formats: unique('format'), content_types: [...new Set(received.map(record => record.report_content_type))].sort(), dispositions: unique('disposition'), effective_directives: unique('effective_directive')};
    runnerObserved['report.delivered'] = String(items.length > 0);
    runnerObserved['report.format'] = unique('format');
    runnerObserved['report.dispositions'] = unique('disposition');
  }
  const observed = {...report.observed, ...runnerObserved};
  const outcome = evaluateExpectations(variant.expect, observed);
  const pageHeaders = {};
  const pageMismatches = [];
  for (const [name, headers] of Object.entries(report.page_headers ?? {})) {
    if (headers?.error) { pageHeaders[name] = {error: headers.error}; continue; }
    const sentClass = name === 'document' ? 'document' : name;
    const declared = sentClass === 'document' ? variant.headers.document : sentClass === 'worker' ? variant.headers.worker : variant.headers.assets;
    const differences = compareHeaders(declared, templateBack(headers, {report_uri: reportUri}));
    pageHeaders[name] = {equals_policy: !differences.length};
    if (differences.length) pageMismatches.push({response: name, differences});
  }
  let weakens;
  if (variant.required) {
    const required = policiesById.get(variant.required);
    const servedRequired = Object.fromEntries(Object.entries(required.headers).filter(([set]) => binding.observed_sets.includes(set)));
    weakens = {required_policy: required.id, required_policy_hash: required.served_hash, expected_codes: variant.expect_weakens ?? {}, declared: weakensRequired(required.headers, variant.headers), served: weakensRequired(servedRequired, observedHeaders)};
  }
  const refuses = Object.values(variant.expect).some(value => /refused|failed|blocked|n\/a/.test(String(value)));
  const allows = Object.values(variant.expect).some(value => /^(ok|42|loaded|opaque|allowed|true)$/.test(String(value)));
  return {
    id: variant.id, scenario: variant.scenario, policy_file: variant.file, policy_file_sha256: variant.file_sha256, policy_hash: variant.served_hash,
    expectation: refuses && allows ? 'mixed' : refuses ? 'refuse' : 'allow',
    status: served.mismatches.length || !binding.equal ? 'observed-divergence' : outcome.status,
    expected: variant.expect, observed, divergences: outcome.divergences, runner_observed_keys: Object.keys(runnerObserved).sort(),
    headers_served: served.summary, served_headers_match_policy: !served.mismatches.length, served_header_mismatches: served.mismatches, served_policy: binding,
    page_observed_headers: pageHeaders, page_observed_headers_match_policy: !pageMismatches.length, page_header_mismatches: pageMismatches,
    violations: report.violations, detail: scrub(report.detail),
    lint: lintPolicy(variant),
    ...(variant.client ? {client: variant.client} : {}),
    ...(nonce ? {nonce} : {}),
    ...(reportsReceived ? {reports: reportsReceived} : {}),
    ...(weakens ? {weakens} : {}),
  };
}

const UNMEASURED_GATES = [
  {id: 'production-cdn-and-cloudflare-headers', reason: 'only a loopback Node server with fixture headers was exercised; no production CDN, Cloudflare Pages/Workers header rules (_headers), edge cache or HTTPS origin served these policies (K028-AC04 production-header clause)'},
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK (Epiphany) is not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator; every iOS browser uses WebKit and was not run'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'windows-hosts', reason: 'no Windows host; Chrome, Edge and Firefox on Windows were not run'},
  {id: 'macos-hosts-chrome-firefox-edge', reason: 'no macOS host'},
  {id: 'older-and-beta-channels', reason: 'only the single installed build of each channel was run; no minimum-version claim follows'},
  {id: 'reporting-endpoints-https-and-production-collector', reason: 'report-uri and report-to + Reporting-Endpoints were measured only to a loopback HTTP runner endpoint (a potentially trustworthy origin); no HTTPS collector, no cross-origin endpoint, no production report collector, and no report-to under Report-Only, COEP or a service worker was measured'},
  {id: 'trusted-types-default-policy-and-other-sinks', reason: 'Trusted Types was measured for the Worker constructor URL sink only (require-trusted-types-for with no policy, with a named allowed policy, with a forbidden name, and trusted-types *); no default policy, no eval/innerHTML/script-text sink, no trusted-types-eval, no TT inside the Worker realm and no third-party Trusted Types library was exercised'},
  {id: 'csp-hash-source-and-unsafe-hashes-variants', reason: 'a per-response nonce with and without strict-dynamic was served; no hash-source script admission and no unsafe-hashes variant was served (hash sources are linted, not measured), and the nonce was stamped on one external module script only'},
  {id: 'third-party-embedding-adversary', reason: 'frame-ancestors was observed with a same-origin and a second loopback-origin parent page only; no real third-party embedding adversary, sandboxed iframe or plugin isolation test ran (K021-AC04)'},
  {id: 'https-secure-context-origins', reason: 'every origin was plain-HTTP loopback (a potentially trustworthy origin); no HTTPS origin, HSTS or mixed-content case ran'},
  {id: 'service-worker-controlled-pages', reason: 'no service worker controlled any measured document or Worker; CSP/COEP of service-worker-served responses was not measured'},
  {id: 'differing-wasm-dist-features', reason: 'only the scalar add dist `a` was served; no SIMD-heavy, threads-running or WebGPU asset was measured under these policies (the threads feature set was only selected, not run)'},
];

async function main() {
  const dists = resolve(argument('--dists') ?? (() => { throw new Error('missing --dists <dists directory>'); })());
  const outDirectory = resolve(argument('--out') ?? (() => { throw new Error('missing --out <receipt directory>'); })());
  const only = argument('--only');
  const variantFilter = argument('--variants')?.split(',');
  const distName = argument('--dist', 'a');
  const manifest = JSON.parse(readFileSync(join(dists, 'dists.json'), 'utf8'));
  const entry = manifest.dists.find(item => item.name === distName);
  if (!entry) throw new Error(`dists.json lists no dist ${distName}`);
  const distRoot = join(dists, entry.directory);
  const webManifestBytes = readFileSync(join(distRoot, 'khan.web.json'));
  if (sha256Hex(webManifestBytes) !== entry.manifest_sha256) throw new Error('dist manifest does not match dists.json manifest_sha256');
  const webManifest = JSON.parse(webManifestBytes);
  const distFiles = new Map(webManifest.files.map(file => [file.path, file]));
  const distPaths = {manifest: 'khan.web.json', loader: webManifest.package.loader, worker: webManifest.package.workers[0].file,
    wasm_mvp: webManifest.features.entries.find(item => item.feature_set === 'mvp').module, worker_runtime: webManifest.files.find(file => /^js\/worker-runtime\./.test(file.path)).path};
  const everyPolicy = loadPolicies();
  const policiesById = new Map(everyPolicy.map(policy => [policy.id, policy]));
  const variants = everyPolicy.filter(policy => !variantFilter || variantFilter.includes(policy.id));
  if (!variants.length) throw new Error('no policy variants selected');
  mkdirSync(outDirectory, {recursive: true});
  const policySums = sha256Hex(readFileSync(join(policiesDirectory, 'policies.sha256')));
  const receipts = [];
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const receipt = {
      schema_version: 1, kind: 'khan-browser-web-policy-receipt', profile_id: engine.id,
      qualification: 'not-qualified', publication_authorized: false,
      scope: 'package policy fixtures (CSP for the Wasm-compiling realm, wasm/loader/module/worker/manifest MIME, worker-src, frame-ancestors, COOP/COEP/Permissions-Policy isolation, second-origin relocation) served by a loopback Node server in front of one real web-dist, on one local engine; K028-AC04 evidence for loopback HTTP only, no production headers',
      measured_at_utc: new Date().toISOString(),
      host: hostInfo(engine), engine: engineInfo(engine),
      inputs: {
        compiler_sha256: manifest.compiler.sha256, dist: {name: entry.name, manifest_sha256: entry.manifest_sha256, build_id: entry.build_id, files: entry.files, call: entry.call},
        policies_sha256_file_sha256: policySums, policy_count: variants.length, variant_filter: variantFilter ?? null,
      },
    };
    if (!existsSync(engine.path)) {
      receipt.status = 'unmeasured';
      receipt.reason = 'executable not present on this host';
      receipt.variants = [];
    } else {
      const run = await measureEngine(engine, variants, distRoot, distFiles, distPaths);
      receipt.browser = {launches: run.launches, relaunches: run.launches - 1, flags: run.flags.map(flag => PORT_SCRUB(flag)), report_grace: run.reportGrace, report_grace_ms_limit: REPORT_GRACE_MS};
      if (run.firstLaunchFailure && !run.reports.size) {
        receipt.status = 'unmeasured';
        const missing = receipt.engine.missing_shared_libraries;
        receipt.reason = missing?.length ? `${run.firstLaunchFailure.reason}; missing shared libraries: ${missing.join(', ')}` : run.firstLaunchFailure.reason;
        receipt.stderr_tail = scrub(run.firstLaunchFailure.stderr ?? '');
        receipt.variants = [];
      } else {
        const [userAgent] = [...run.reports.values()].map(report => report.env.user_agent);
        receipt.engine.user_agent = userAgent;
        receipt.variants = variants.map(variant => {
          const report = run.reports.get(variant.id);
          if (!report) return {id: variant.id, scenario: variant.scenario, policy_file: variant.file, policy_file_sha256: variant.file_sha256, policy_hash: variant.served_hash, status: 'no-report', reason: run.failures.get(variant.id) ?? 'not reached', lint: lintPolicy(variant)};
          return judge(variant, report, run.records, {originMain: run.origins[0], policiesById});
        });
        receipt.not_found_loopback_requests = run.records.filter(record => record.cls === 'not-found').length;
        const counts = {variants: variants.length, pass: 0, 'observed-divergence': 0, 'no-report': 0};
        for (const result of receipt.variants) counts[result.status] += 1;
        receipt.counts = counts;
        const variantCounts = {variants: 0, pass: 0, 'observed-divergence': 0, 'no-report': 0};
        for (const result of receipt.variants.filter(item => policiesById.get(item.id).required)) { variantCounts.variants += 1; variantCounts[result.status] += 1; }
        receipt.p011_t04_variant_counts = variantCounts;
        receipt.status = counts['no-report'] === counts.variants ? 'unmeasured' : counts['no-report'] ? 'partially-measured' : counts['observed-divergence'] ? 'observed-with-divergences' : 'observed-all-passed';
      }
    }
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(sortKeys(receipt), null, 1)}\n`);
    receipts.push(receipt);
    console.log(engine.id, receipt.status, receipt.counts ? JSON.stringify(receipt.counts) : receipt.reason);
  }
  const files = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort();
  const rows = files.map(file => { const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8')); return {file, receipt}; });
  const blocked = rows.filter(row => row.receipt.status === 'unmeasured').map(row => ({id: row.receipt.profile_id, kind: 'installed-but-not-runnable', reason: row.receipt.reason, missing_shared_libraries: row.receipt.engine.missing_shared_libraries}));
  const index = {
    schema_version: 1, kind: 'khan-browser-web-policy-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of package-policy fixtures served from a loopback Node server on one Linux host. No environment here is a support-ledger qualified state; no production CDN/Cloudflare headers were served.',
    compiler_sha256: manifest.compiler.sha256, dist: {name: entry.name, manifest_sha256: entry.manifest_sha256, build_id: entry.build_id},
    policies_sha256_file_sha256: policySums,
    policies: variants.map(variant => ({id: variant.id, file_sha256: variant.file_sha256, policy_hash: variant.served_hash})),
    receipts: rows.map(({file, receipt}) => ({file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, counts: receipt.counts})),
    unmeasured_gates: [...blocked, ...UNMEASURED_GATES],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await main();
  process.exit(0);
}
