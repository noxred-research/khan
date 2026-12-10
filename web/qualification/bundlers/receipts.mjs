import {createHash} from 'node:crypto';
import {REQUIRED_SCENARIO_IDS, scenarioKey} from './scenario-catalog.mjs';

/** Pure receipt assembly and validation shared by the runner and the node test. */
export const UNMEASURED_GATES = [
  {id: 'safari-macos', reason: 'no macOS host; Safari was not run, and WebKitGTK builds are not Safari'},
  {id: 'safari-ios-and-other-ios-browsers', reason: 'no iOS device or simulator; every iOS browser uses WebKit and was not run'},
  {id: 'chrome-android', reason: 'no Android device or emulator was driven'},
  {id: 'mobile-firefox-and-other-mobile-browsers', reason: 'no mobile device was driven'},
  {id: 'windows-hosts', reason: 'no Windows host; Chrome, Edge and Firefox on Windows were not run'},
  {id: 'macos-hosts-chrome-firefox-edge', reason: 'no macOS host'},
  {id: 'older-and-beta-channels', reason: 'only the single installed build of each channel was run; no minimum-version claim follows'},
  {id: 'production-cdn-and-deployment', reason: 'only a plain loopback origin with and without COOP/COEP was served; no CDN, production origin, cache header or deployment pipeline was exercised'},
  {id: 'bundler-ecosystem-breadth', reason: 'only one version each of esbuild, webpack 5 and Vite (production build) ran; Rollup, Parcel, Next.js, Turbopack, webpack 4, other plugins and other configurations were not run'},
  {id: 'bundler-dev-server-and-hmr', reason: 'only production builds were exercised; no webpack-dev-server, Vite dev server, esbuild serve or HMR mode ran'},
  {id: 'browser-hash-or-sri-of-the-es-module-graph', reason: 'the browser does not hash-check the dist\'s ES module graph (loader, runtime modules, Worker file) before executing it; the loader verifies Wasm and data assets only, and the module graph rests on content-hashed names plus the manifest listing'},
  {id: 'bundled-loader-integrity-after-minification', reason: 'a bundler rewrites the loader it bundles, so the manifest digest of js/loader.<sha12>.mjs does not cover the bundled copy; the dist\'s own loader file and Worker file are verified only when listed assets are fetched, not when the bundle runs'},
  {id: 'gpu-and-webgpu-adapters', reason: 'out of scope: no GPU, adapter or WebGPU probe'},
  {id: 'performance-and-memory-pressure', reason: 'no timing, bundle-size budget or memory measurement'},
];

export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

export function passCounts(results) {
  const passed = results.filter(result => result.status === 'passed').length;
  return {passed, failed: results.length - passed, cells: results.length};
}

/**
 * Build one pass record. `reports` is the page's per-bundler report, `observations` the server-side check results
 * keyed by bundler then `variant/id`. A scenario passes only when the page asserted its outcome AND the server-side
 * request log agrees; a disagreement is recorded as a failure with the reason, never smoothed over.
 */
export function summarizePass({reports, observations, bundlers, page, flags, unexpectedRequests, isolated}) {
  const perBundler = {};
  for (const name of bundlers) {
    const report = reports[name];
    if (!report?.ok) { perBundler[name] = {status: 'unmeasured', reason: report?.error ?? 'no report'}; continue; }
    const scenarios = report.results.map(result => {
      const key = scenarioKey(result.variant, result.id);
      const seen = observations[name]?.[key];
      const status = result.status === 'passed' && seen?.pass !== false ? 'passed' : 'failed';
      return {id: key, status, detail: result.detail, server_observed: seen ? {requests: seen.requests, problems: seen.problems} : undefined};
    });
    const counts = passCounts(scenarios);
    const selected = scenarios.find(scenario => scenario.id === 'bundled/load-from-relocated-base')?.detail?.selected;
    perBundler[name] = {status: counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures', selected_feature_set: selected, counts, scenarios, failures: scenarios.filter(scenario => scenario.status === 'failed'), bundle: report.page.bundle};
  }
  const measured = Object.values(perBundler).filter(entry => entry.counts);
  const counts = {passed: measured.reduce((sum, entry) => sum + entry.counts.passed, 0), failed: measured.reduce((sum, entry) => sum + entry.counts.failed, 0), cells: measured.reduce((sum, entry) => sum + entry.counts.cells, 0)};
  const states = Object.values(perBundler).map(entry => entry.status);
  const status = states.every(value => value === 'observed-all-passed') ? 'observed-all-passed' : states.every(value => value === 'unmeasured') ? 'unmeasured' : states.includes('unmeasured') ? 'partially-measured' : 'observed-with-failures';
  return {status, cross_origin_isolated: page.crossOriginIsolated, secure_context: page.secureContext, shared_array_buffer: page.sharedArrayBuffer, flags, unexpected_loopback_requests: unexpectedRequests, counts, bundlers: perBundler, isolated_requested: isolated};
}

export function receiptStatus(passes) {
  const states = Object.values(passes).map(pass => pass.status);
  return states.every(value => value === 'observed-all-passed') ? 'observed-all-passed'
    : states.every(value => value === 'unmeasured') ? 'unmeasured' : states.includes('unmeasured') || states.includes('partially-measured') ? 'partially-measured' : 'observed-with-failures';
}

/** Return the list of problems that make a receipt inconsistent or over-claiming (empty = consistent). */
export function receiptProblems(receipt, entry) {
  const problems = [];
  const need = (condition, message) => { if (!condition) problems.push(message); };
  need(receipt.kind === 'khan-browser-web-bundler-receipt', 'receipt kind');
  need(receipt.qualification === 'not-qualified', 'qualification must stay not-qualified');
  need(receipt.publication_authorized === false, 'publication_authorized must be false');
  need(receipt.status === entry.status, 'status differs from the index');
  need(receipt.profile_id === entry.profile_id, 'profile_id differs from the index');
  if (receipt.status === 'unmeasured') {
    need(Boolean(receipt.reason) || Object.values(receipt.passes).every(pass => pass.status === 'unmeasured' && pass.reason), 'an unmeasured receipt needs an observed reason');
    need(Object.values(receipt.passes).every(pass => pass.status === 'unmeasured' && !pass.counts), 'an unmeasured receipt must not carry counts');
    return problems;
  }
  for (const [name, pass] of Object.entries(receipt.passes)) {
    need(pass.cross_origin_isolated === (name === 'isolated'), `${name}: cross_origin_isolated`);
    if (pass.status === 'unmeasured') { need(Boolean(pass.reason) && !pass.counts, `${name}: unmeasured pass needs a reason and no counts`); continue; }
    let passed = 0; let failed = 0; let cells = 0;
    for (const [bundler, result] of Object.entries(pass.bundlers)) {
      if (result.status === 'unmeasured') { need(Boolean(result.reason) && !result.counts, `${name}/${bundler}: unmeasured`); continue; }
      const ids = result.scenarios.map(scenario => scenario.id);
      for (const id of REQUIRED_SCENARIO_IDS) need(ids.includes(id), `${name}/${bundler} lacks ${id}`);
      need(new Set(ids).size === ids.length, `${name}/${bundler} repeats a scenario`);
      const counted = passCounts(result.scenarios);
      need(JSON.stringify(counted) === JSON.stringify(result.counts), `${name}/${bundler}: counts disagree with scenarios`);
      need(result.failures.length === result.counts.failed, `${name}/${bundler}: failures list length`);
      need(result.status === (result.counts.failed === 0 ? 'observed-all-passed' : 'observed-with-failures'), `${name}/${bundler}: status vs counts`);
      passed += result.counts.passed; failed += result.counts.failed; cells += result.counts.cells;
    }
    need(pass.counts.passed === passed && pass.counts.failed === failed && pass.counts.cells === cells, `${name}: pass counts differ from the sum over bundlers`);
    need(pass.counts.passed + pass.counts.failed === pass.counts.cells, `${name}: passed + failed != cells`);
  }
  need(receipt.status === receiptStatus(receipt.passes), 'receipt status disagrees with its passes');
  return problems;
}
