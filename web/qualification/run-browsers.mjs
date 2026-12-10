#!/usr/bin/env node
import {createHash} from 'node:crypto';
import {existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import {arch, homedir, release} from 'node:os';
import {join, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {engines, launchEngine, missingLibraries, versionOf} from './engines.mjs';

/**
 * Run the safe CPU corpus (build-corpus.mjs output) in every locally installed browser engine and write
 * one environment-profile receipt per engine. A page served from a loopback server posts its report back,
 * so no browser-automation dependency is needed. Engines that cannot be launched are written as
 * `unmeasured` with the observed reason; nothing is inferred for engines that were not run.
 * Usage: run-browsers.mjs --corpus <corpus directory> --out <receipt directory> [--only <profile-id>]
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const webRoot = resolve(here, '..');
function argument(name, fallback) {
  const at = process.argv.indexOf(name);
  return at >= 0 ? process.argv[at + 1] : fallback;
}

const TYPES = {mjs: 'text/javascript', json: 'application/json', wasm: 'application/wasm', html: 'text/html'};
const SUITE = argument('--suite', 'cpu');
if (!['cpu', 'authority', 'dist'].includes(SUITE)) throw new Error('--suite must be cpu, authority or dist');
const PAGE = `<!doctype html><meta charset="utf-8"><title>khan ${SUITE} corpus</title><pre id="status">running</pre><script type="module" src="/web/qualification/${{cpu: 'page', authority: 'authority-page', dist: 'dist-page'}[SUITE]}.mjs"></script>`;

/** Three extra loopback origins for the authority suite; `denied` is granted by no manifest. */
async function listenSide(name, headers, body, hits) {
  const server = http.createServer((request, response) => {
    hits[name].push(request.url);
    response.writeHead(200, {'cache-control': 'no-store', ...headers});
    response.end(body);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  return {server, origin: `http://127.0.0.1:${server.address().port}`};
}

async function serve(corpusRoot, isolated) {
  let resolveReport;
  const sideHits = {denied: [], cors: [], nocors: []};
  const side = SUITE === 'authority' ? {
    denied: await listenSide('denied', {'access-control-allow-origin': '*', 'cross-origin-resource-policy': 'cross-origin'}, 'secret-denied', sideHits),
    cors: await listenSide('cors', {'access-control-allow-origin': '*', 'cross-origin-resource-policy': 'cross-origin'}, 'hello cors', sideHits),
    nocors: await listenSide('nocors', {}, 'hello nocors', sideHits),
  } : {};
  let selfOrigin = '';
  const report = new Promise(resolve => { resolveReport = resolve; });
  const requests = [];
  const server = http.createServer((request, response) => {
    const headers = {'cache-control': 'no-store'};
    if (isolated) Object.assign(headers, {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'});
    requests.push(`${request.method} ${request.url}`);
    if (request.method === 'POST' && request.url === '/report') {
      const chunks = [];
      request.on('data', chunk => chunks.push(chunk));
      request.on('end', () => { response.writeHead(204, headers); response.end(); resolveReport(JSON.parse(Buffer.concat(chunks))); });
      return;
    }
    if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': TYPES.html}); response.end(PAGE); return; }
    if (SUITE === 'authority' && request.url === '/__origins') {
      response.writeHead(200, {...headers, 'content-type': 'application/json'});
      response.end(JSON.stringify({self: selfOrigin, ...Object.fromEntries(Object.entries(side).map(([name, entry]) => [name, entry.origin]))}));
      return;
    }
    if (SUITE === 'authority' && request.url.startsWith('/__probe/')) {
      const route = request.url.slice('/__probe/'.length);
      if (route === 'hello') { response.writeHead(200, headers); response.end('hello main'); }
      else if (route === 'slow') { setTimeout(() => { response.writeHead(200, headers); response.end('slow body'); }, 150); }
      else if (route === 'redirect') { response.writeHead(302, {...headers, location: `${side.denied.origin}/stolen`}); response.end(); }
      else { response.writeHead(404, headers); response.end(); }
      return;
    }
    if (SUITE === 'dist') {
      const hit = /^\/(dist|relocated\/a\/b\/c|tampered|incompatible|debug)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
      if (hit) {
        const root = resolve(corpusRoot, 'features/add');
        const file = resolve(root, hit[2]);
        if (!file.startsWith(`${root}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
        let body = readFileSync(file);
        if (hit[1] === 'tampered' && file.endsWith('.wasm')) { body = Buffer.from(body); body[body.length - 1] ^= 1; }
        if (hit[1] === 'incompatible' && hit[2] === 'khan.web.json') {
          const manifest = JSON.parse(body);
          manifest.files.find(entry => entry.role === 'loader').abi_versions = ['scalar-wasm-99'];
          body = Buffer.from(JSON.stringify(manifest));
        }
        if (hit[1] === 'debug' && hit[2] === 'khan.web.json') {
          const manifest = JSON.parse(body);
          manifest.profile = 'debug';
          body = Buffer.from(JSON.stringify(manifest));
        }
        response.writeHead(200, {...headers, 'content-type': TYPES[file.split('.').pop()] ?? 'application/octet-stream'});
        response.end(body);
        return;
      }
    }
    const match = /^\/(web|corpus)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url);
    const base = match && (match[1] === 'web' ? webRoot : corpusRoot);
    const file = match && resolve(base, match[2]);
    if (!file || !file.startsWith(`${base}/`) || !existsSync(file)) { response.writeHead(404, headers); response.end(); return; }
    response.writeHead(200, {...headers, 'content-type': TYPES[file.split('.').pop()] ?? 'application/octet-stream'});
    response.end(readFileSync(file));
  });
  return new Promise(resolve => server.listen(0, '127.0.0.1', () => {
    selfOrigin = `http://127.0.0.1:${server.address().port}`;
    resolve({server, report, requests, port: server.address().port, sideHits, side});
  }));
}

async function runPass(engine, corpusRoot, isolated, timeoutMs) {
  const {server, report, requests, port, sideHits, side} = await serve(corpusRoot, isolated);
  const launched = launchEngine(engine, `http://127.0.0.1:${port}/`);
  const outcome = await Promise.race([
    report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolve => setTimeout(() => resolve({timeout: true}), timeoutMs)),
  ]);
  const stderr = launched.stderr();
  const flags = launched.flags;
  launched.stop();
  server.closeAllConnections();
  server.close();
  for (const entry of Object.values(side)) { entry.server.closeAllConnections(); entry.server.close(); }
  // Only requests that reached the loopback server are visible here; others fail closed at the dead proxy.
  const unexpectedRequests = requests.filter(entry => !/^(GET|POST) \/(?:$|web\/|corpus\/|report$|favicon\.ico$|__origins$|__probe\/|dist\/|relocated\/|tampered\/|incompatible\/|debug\/)/.test(entry));
  return {...outcome, stderr: stderr.slice(-600), flags: engine.family === 'webkit' ? [] : flags, requests: requests.length, unexpectedRequests, isolated, sideHits};
}

function passSummary(result) {
  const {report, page} = result.body;
  const lexicalDirect = report.lexical.filter(row => row.direct.status === 'passed').length;
  const lexicalWorker = report.lexical.filter(row => row.worker?.status === 'passed').length;
  return {
    status: report.counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures',
    cross_origin_isolated: page.crossOriginIsolated,
    secure_context: page.secureContext,
    shared_array_buffer: page.sharedArrayBuffer,
    probes: report.probes,
    counts: {...report.counts, lexical_direct_passed: lexicalDirect, lexical_worker_passed: lexicalWorker},
    selection: Object.fromEntries(report.features.map(bundle => [bundle.name, {
      selected_by_probes: bundle.selected_by_probes,
      real_selection: bundle.real_selection.status === 'passed' ? bundle.real_selection.value.selected : bundle.real_selection.mismatches,
      rejected: bundle.real_selection.value?.rejected,
      forced_scalar: bundle.forced_scalar.status === 'passed' ? bundle.forced_scalar.value.selected : bundle.forced_scalar.mismatches,
      engine_admission: bundle.engine_admission,
    }])),
    mutants: report.mutants.map(({id, engine_validates_mutant, loader, status}) => ({id, engine_validates_mutant, loader, status})),
    cases: report.lexical.map(row => ({id: row.id, direct: row.direct.status, worker: row.worker?.status, observed_stdout_direct: row.direct.observed.stdout, observed_error_direct: row.direct.observed.error?.code, mismatches: [...row.direct.mismatches, ...(row.worker?.mismatches ?? [])]})),
    failures: [
      ...report.lexical.flatMap(row => ['direct', 'worker'].filter(route => row[route]?.status === 'failed').map(route => ({id: row.id, route, mismatches: row[route].mismatches}))),
      ...report.features.flatMap(bundle => [bundle.real_selection, bundle.forced_scalar].filter(cell => cell.status === 'failed').map(cell => ({id: `${bundle.name}:${cell.label}`, mismatches: cell.mismatches}))),
      ...report.mutants.filter(mutant => mutant.status === 'failed'),
    ],
  };
}

function authoritySummary(result) {
  const {report, page} = result.body;
  return {
    status: report.counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures',
    cross_origin_isolated: page.crossOriginIsolated, secure_context: page.secureContext,
    counts: report.counts, scenarios: report.results,
    // Requests the engines actually sent to loopback origins: the ungranted origin must stay at zero.
    side_origin_requests: Object.fromEntries(Object.entries(result.sideHits).map(([name, urls]) => [name, urls.length])),
    ungranted_origin_requests: result.sideHits.denied.length,
    failures: report.results.filter(row => row.status === 'failed'),
  };
}

const SCENARIO_SUITES = {
  authority: {
    kind: 'khan-browser-host-authority-receipt', indexKind: 'khan-browser-host-authority-index',
    scope: 'approved-import host authorities (default-deny, async fetch state machine, Worker/main-realm bridge, adapter-kind and coarse-adapter-info separation, WASI/component mismatch diagnostics) on one local engine; the adapter scenario reads only isFallbackAdapter/vendor/architecture from the engine WebGPU entry point and is a host-provider measurement, not GPU support, adapter qualification or a performance claim',
    note: 'Local observations of the host-authority scenarios. No environment here is a support-ledger qualified state; adapter data is a host-provider measurement of one headless Linux host, not GPU support.',
  },
  dist: {
    kind: 'khan-browser-web-dist-receipt', indexKind: 'khan-browser-web-dist-index',
    scope: 'web-dist loading (khan.web.json validation, manifest-resolved assets from a plain and a relocated base URL, size/digest verification before use, tampered/incompatible/debug dists refused, Worker file resolved through the manifest) on one local engine; no GPU, adapter or performance measurement',
    note: 'Local observations of the web-dist scenarios on one headless Linux host. No environment here is a support-ledger qualified state; no bundler flow (Vite, webpack, esbuild), CSP/Permissions-Policy fixture or production deployment was exercised.',
  },
};

async function mainAuthority() {
  const suite = SCENARIO_SUITES[SUITE];
  const corpusRoot = resolve(argument('--corpus'));
  const outDirectory = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(outDirectory, {recursive: true});
  const corpusBytes = readFileSync(join(corpusRoot, 'corpus.json'));
  const corpus = JSON.parse(corpusBytes);
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const receipt = {
      schema_version: 1, kind: suite.kind, profile_id: engine.id,
      qualification: 'not-qualified', publication_authorized: false,
      scope: suite.scope,
      measured_at_utc: new Date().toISOString(),
      host: {os: readFileSync('/etc/os-release', 'utf8').match(/^PRETTY_NAME="?(.*?)"?$/m)?.[1] ?? 'Linux', kernel: release(), arch: arch(), display: engine.family === 'webkit' ? 'xvfb (headed)' : 'headless'},
      engine: {family: engine.family, source: engine.source, executable: engine.path.replace(homedir(), '~'), version_output: versionOf(engine), missing_shared_libraries: missingLibraries(engine)},
      corpus: {corpus_json_sha256: createHash('sha256').update(corpusBytes).digest('hex'), compiler: corpus.compiler,
        ...(SUITE === 'authority' ? {host_fixtures: Object.fromEntries(corpus.host.map(entry => [entry.name, entry.module_sha256])), fixture_note: 'clang-built C modules driving the import contract; not Khan compiler output'}
          : {web_dist: corpus.features.find(entry => entry.name === 'add').manifest_sha256, note: 'web-dist built by the production CLI from a scalar add program'})},
      passes: {},
    };
    if (!existsSync(engine.path)) {
      receipt.status = 'unmeasured';
      receipt.reason = 'executable not present on this host';
    } else {
      for (const [name, isolated] of [['plain', false], ['isolated', true]]) {
        const result = await runPass(engine, corpusRoot, isolated, 240000);
        if (result.body?.ok) {
          receipt.passes[name] = {flags: result.flags, unexpected_loopback_requests: result.unexpectedRequests, ...authoritySummary(result)};
          receipt.engine.user_agent = result.body.page.userAgent;
        } else {
          receipt.passes[name] = {status: 'unmeasured', flags: result.flags, reason: result.timeout ? 'no report within the deadline' : result.body ? `page error: ${result.body.error}` : `launch failure: ${JSON.stringify(result.launchFailure)}`, stderr_tail: result.stderr};
        }
      }
      const states = Object.values(receipt.passes).map(pass => pass.status);
      receipt.status = states.every(status => status === 'observed-all-passed') ? 'observed-all-passed'
        : states.every(status => status === 'unmeasured') ? 'unmeasured' : states.some(status => status === 'unmeasured') ? 'partially-measured' : 'observed-with-failures';
    }
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    console.log(engine.id, receipt.status, Object.entries(receipt.passes).map(([name, pass]) => `${name}:${pass.status}${pass.counts ? ` ${pass.counts.passed}/${pass.counts.cells}` : ''}`).join(' '));
  }
}

async function main() {
  const corpusRoot = resolve(argument('--corpus'));
  const outDirectory = resolve(argument('--out'));
  const only = argument('--only');
  mkdirSync(outDirectory, {recursive: true});
  const corpusBytes = readFileSync(join(corpusRoot, 'corpus.json'));
  const corpus = JSON.parse(corpusBytes);
  for (const engine of engines().filter(candidate => !only || candidate.id === only)) {
    const receipt = {
      schema_version: 1, kind: 'khan-browser-cpu-handoff-receipt', profile_id: engine.id,
      qualification: 'not-qualified', publication_authorized: false,
      scope: 'safe CPU corpus (lexical-octets-wasm-v1 conformance + progressive feature sets + forced scalar fallback) on one local engine; no GPU, adapter, WebGPU or performance measurement; a Wasm pass establishes nothing about GPU support',
      measured_at_utc: new Date().toISOString(),
      host: {os: `${readFileSync('/etc/os-release', 'utf8').match(/^PRETTY_NAME="?(.*?)"?$/m)?.[1] ?? 'Linux'}`, kernel: release(), arch: arch(), display: engine.family === 'webkit' ? 'xvfb (headed)' : 'headless'},
      engine: {family: engine.family, source: engine.source, executable: engine.path.replace(homedir(), '~'), version_output: versionOf(engine), missing_shared_libraries: missingLibraries(engine)},
      corpus: {document: 'khan-browser-cpu-corpus', source_corpus: corpus.source_corpus, compiler: corpus.compiler, corpus_json_sha256: createHash('sha256').update(corpusBytes).digest('hex'),
        lexical_cases: corpus.lexical.length, compile_time_cases_not_browser_observable: corpus.compile_time.map(entry => entry.id), feature_bundles: corpus.features.map(({name, manifest_sha256}) => ({name, manifest_sha256})),
        artifact_sha256: Object.fromEntries(corpus.lexical.map(entry => [entry.id, entry.module_sha256]))},
      passes: {},
    };
    if (!existsSync(engine.path)) {
      receipt.status = 'unmeasured';
      receipt.reason = 'executable not present on this host';
    } else {
      for (const [name, isolated] of [['plain', false], ['isolated', true]]) {
        const result = await runPass(engine, corpusRoot, isolated, 240000);
        if (result.body?.ok) {
          receipt.passes[name] = {flags: result.flags, unexpected_loopback_requests: result.unexpectedRequests, ...passSummary(result)};
          receipt.engine.user_agent = result.body.page.userAgent;
        } else {
          receipt.passes[name] = {status: 'unmeasured', flags: result.flags, reason: result.timeout ? 'no report within the deadline' : result.body ? `page error: ${result.body.error}` : `launch failure: ${JSON.stringify(result.launchFailure)}`, stderr_tail: result.stderr};
        }
      }
      const states = Object.values(receipt.passes).map(pass => pass.status);
      receipt.status = states.every(status => status === 'observed-all-passed') ? 'observed-all-passed'
        : states.some(status => status === 'unmeasured') ? (states.every(status => status === 'unmeasured') ? 'unmeasured' : 'partially-measured') : 'observed-with-failures';
    }
    writeFileSync(join(outDirectory, `${engine.id}.json`), `${JSON.stringify(receipt, null, 1)}\n`);
    console.log(engine.id, receipt.status, Object.entries(receipt.passes).map(([name, pass]) => `${name}:${pass.status}${pass.counts ? ` ${pass.counts.passed}/${pass.counts.cells}` : ''}`).join(' '));
  }
}

/** Environments that were not and could not be run here. They are gates, never silent omissions. */
const UNMEASURED_GATES = [
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK builds are not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator; every iOS browser uses WebKit and was not run'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'mobile-firefox-and-other-mobile-browsers', reason: 'no mobile device was driven'},
  {id: 'windows-hosts', reason: 'no Windows host; Chrome, Edge and Firefox on Windows were not run'},
  {id: 'macos-hosts-chrome-firefox-edge', reason: 'no macOS host'},
  {id: 'older-and-beta-channels', reason: 'only the single installed build of each channel was run; no minimum-version claim follows'},
  {id: 'deployment-headers-csp-and-real-origins', reason: 'only a plain loopback origin with and without COOP/COEP was served; no production CSP, Worker-creation failure or embedded-context (K025-AC02) case ran'},
  {id: 'gpu-and-webgpu-adapters', reason: 'out of scope: this corpus has no GPU, adapter or WebGPU probe; Wasm success establishes no GPU support (P010)'},
  {id: 'performance-and-memory-pressure', reason: 'no timing, SIMD speedup, memory-growth-under-pressure or OOM measurement'},
];

const AUTHORITY_GATES = [
  {id: 'wasi-component-adapter-experiment', reason: 'no version-pinned WASI/component tool exists locally (no wasmtime, jco, wasm-tools or wit-bindgen binary; only unvendored crate sources in a cargo cache), so no adapter ran; the loader refuses components and WASI imports with C001/C002/C003 diagnostics instead (K021-AC02 stays unverified)'},
  {id: 'csp-permissions-policy-frame-ancestors-fixtures', reason: 'no policy file with a recorded SHA-256 was served or exercised (K021-AC03)'},
  {id: 'embedded-frame-and-adversarial-plugin-isolation', reason: 'no embedded-frame, third-party-script or adversarial-plugin isolation test ran (K021-AC04)'},
  {id: 'worker-creation-and-csp-failure-fallback', reason: 'no Worker-creation or CSP failure was induced, so the K025-AC02 fallback or thread-required failure path is untested'},
  {id: 'real-gpu-adapter-compute-through-imports', reason: 'webgpu.compute grants only a host decision flag here; no WebGPU dispatch is reachable from a Khan module until P010 attaches imports to that authority'},
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
];

const DIST_GATES = [
  {id: 'bundler-flows-vite-webpack-esbuild', reason: 'only the unbundled ES-module layout was loaded; no Vite, webpack or esbuild relocated-output fixture exists (K028-AC01 bundler clause)'},
  {id: 'csp-mime-and-worker-policy-fixtures', reason: 'no policy file with a recorded SHA-256 was served; MIME, CSP, worker-src and frame-ancestors responses were not tested against a policy (K028-AC04)'},
  {id: 'offline-cache-update-rollback', reason: 'no service-worker cache eviction, update or rollback was run against this manifest (K028-AC02)'},
  {id: 'gpu-shader-reflection-assets', reason: 'no shader or reflection asset was produced or loaded; those sections are validated by fixtures only (PLAN-P010)'},
  {id: 'safari-ios-android-windows-macos-hosts', reason: 'no such host or device was run'},
];

function writeAuthorityIndex(outDirectory) {
  const receipts = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => {
    const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8'));
    return {file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, receipt};
  });
  const first = receipts[0].receipt;
  const blocked = receipts.filter(entry => entry.status === 'unmeasured').map(entry => ({id: entry.profile_id, reason: entry.receipt.reason ?? Object.values(entry.receipt.passes)[0]?.reason ?? 'not launched', missing_shared_libraries: entry.receipt.engine.missing_shared_libraries}));
  const index = {
    schema_version: 1, kind: SCENARIO_SUITES[SUITE].indexKind, qualification: 'not-qualified', publication_authorized: false,
    note: SCENARIO_SUITES[SUITE].note,
    compiler_sha256: first.corpus.compiler.sha256,
    receipts: receipts.map(({receipt, ...entry}) => entry),
    unmeasured_gates: [...blocked.map(entry => ({...entry, kind: 'installed-but-not-runnable'})), ...(SUITE === 'authority' ? AUTHORITY_GATES : DIST_GATES)],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

function writeIndex(outDirectory) {
  const receipts = readdirSync(outDirectory).filter(name => name.endsWith('.json') && name !== 'index.json').sort().map(file => {
    const receipt = JSON.parse(readFileSync(join(outDirectory, file), 'utf8'));
    return {file, profile_id: receipt.profile_id, status: receipt.status, engine: receipt.engine.version_output ?? receipt.engine.user_agent ?? receipt.engine.source, receipt};
  });
  const first = receipts[0].receipt;
  const blocked = receipts.filter(entry => entry.status === 'unmeasured').map(entry => ({id: entry.profile_id, reason: entry.receipt.reason ?? Object.values(entry.receipt.passes)[0]?.reason ?? 'not launched', missing_shared_libraries: entry.receipt.engine.missing_shared_libraries}));
  const index = {
    schema_version: 1, kind: 'khan-browser-cpu-handoff-index', qualification: 'not-qualified', publication_authorized: false,
    note: 'Local observations of the safe CPU corpus. No engine here is a support-ledger qualified state: no P013-T01 matrix freeze consumed it, runs were headless on one Linux host, and no browser/OS/device matrix beyond these engines was measured.',
    source_corpus_sha256: first.corpus.source_corpus.sha256, compiler_sha256: first.corpus.compiler.sha256,
    receipts: receipts.map(({receipt, ...entry}) => entry),
    unmeasured_gates: [...blocked.map(entry => ({...entry, kind: 'installed-but-not-runnable'})), ...UNMEASURED_GATES],
  };
  writeFileSync(join(outDirectory, 'index.json'), `${JSON.stringify(index, null, 1)}\n`);
}

if (SUITE === 'authority' || SUITE === 'dist') {
  await mainAuthority();
  writeAuthorityIndex(resolve(argument('--out')));
} else {
  await main();
  writeIndex(resolve(argument('--out')));
}
process.exit(0);

