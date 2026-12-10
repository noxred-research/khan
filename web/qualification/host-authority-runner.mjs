import {
  coarsenAdapterInfo, instantiateHostPackage, readModuleImports, validateAuthorityManifest, validateHostPackage,
} from '../host-authorities.mjs';
import {runInHostWorker} from '../host-bridge.mjs';
import {buildHostWebManifest} from '../web-manifest-builder.mjs';

/**
 * Engine-neutral host-authority scenarios (P009-T05) run inside each real browser page by authority-page.mjs.
 * `env` supplies: fetchBytes(path), origins {self, denied, cors, nocors}, dom (element id -> setText), platform.
 * The `denied` origin is never granted by any manifest; the orchestrator checks that it received no request.
 * Every scenario reports status passed/failed with what was observed; nothing is inferred.
 */

const imports = names => names.map(name => ({module: 'khan_host', name}));
const FETCH_IMPORTS = imports(['console_write', 'fetch_start', 'async_status', 'async_result', 'async_cancel', 'async_release']);

async function manifestFor(name, bytes, fields = {}) {
  const {authorities = [], imports: approvals = [], target = 'cpu-only', ...sections} = fields;
  const {manifest} = await buildHostWebManifest({name, bytes, authorities: {target, granted: authorities, approved_imports: approvals.map(item => item.name), ...sections}});
  return manifest;
}

async function refusal(fn) {
  try { await fn(); return 'no refusal'; } catch (error) { return typeof error?.code === 'string' ? error.code : `unexpected ${error?.name}: ${error?.message}`; }
}

async function fetchScenario(env, fixtureBytes, origin, input, grantedOrigins, extra = {}) {
  const lines = [];
  let ticks = 0;
  const timer = setInterval(() => { ticks++; }, 5);
  try {
    const manifest = await manifestFor('fetch', fixtureBytes, {authorities: ['console.write', 'fetch.get'], imports: FETCH_IMPORTS,
      fetch: {origins: grantedOrigins, max_bytes: 4096, max_requests: 4, timeout_ms: 5000}});
    const host = await instantiateHostPackage(manifest, fixtureBytes, {console: text => lines.push(text), fetch: (...args) => globalThis.fetch(...args), baseUrl: origin, ...extra});
    const summary = await host.run(input);
    host.dispose();
    return {lines, ticks, summary};
  } finally {
    clearInterval(timer);
  }
}

export async function runHostAuthorityScenarios(env) {
  const bytes = {};
  for (const entry of env.corpus.host) bytes[entry.name] = await env.fetchBytes(entry.module);
  const {self, denied, cors, nocors} = env.origins;
  const results = [];
  const record = async (id, fn) => {
    try {
      const {pass, detail} = await fn();
      results.push({id, status: pass ? 'passed' : 'failed', detail});
    } catch (error) {
      results.push({id, status: 'failed', detail: `exception ${error?.name}: ${error?.message}`});
    }
  };

  await record('fetch-same-origin-async-state-machine', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `${self}/__probe/slow`, [self]);
    return {pass: run.lines.length === 1 && run.lines[0] === 'ok:9:slow body' && run.summary.waits >= 1 && run.ticks >= 3, detail: {lines: run.lines, waits: run.summary.waits, ticks_while_pending: run.ticks}};
  });
  await record('fetch-ungranted-origin-denied-before-network', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `${denied}/secret`, [self, cors, nocors]);
    return {pass: run.lines[0] === 'denied:-1', detail: {lines: run.lines}};
  });
  await record('fetch-granted-cors-origin', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `${cors}/hello`, [self, cors]);
    return {pass: run.lines[0] === 'ok:10:hello cors', detail: {lines: run.lines}};
  });
  await record('fetch-granted-origin-without-cors-headers-fails-closed', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `${nocors}/hello`, [self, nocors]);
    return {pass: run.lines[0] === 'failed:2:-10', detail: {lines: run.lines, note: 'granted by the manifest but unreadable: the browser enforces CORS on top of the allowlist'}};
  });
  await record('fetch-redirect-to-ungranted-origin-not-followed', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `${self}/__probe/redirect`, [self]);
    return {pass: run.lines[0] === 'failed:2:-10', detail: {lines: run.lines}};
  });
  await record('fetch-cancel', async () => {
    const run = await fetchScenario(env, bytes.fetch, self, `!${self}/__probe/slow`, [self]);
    return {pass: run.lines[0] === 'cancelled:3', detail: {lines: run.lines}};
  });

  await record('worker-bridge-dom-text-only-declared-slot', async () => {
    const manifest = await manifestFor('dom', bytes.dom, {authorities: ['console.write', 'dom.text'], imports: imports(['console_write', 'dom_set_text']), dom: {slots: ['khan-output']}});
    const lines = [];
    const writes = [];
    const result = await runInHostWorker({manifest, bytes: bytes.dom, input: 'hi <b>x</b>', platform: 'browser', hooks: {console: text => lines.push(text), dom: (id, text) => { writes.push([id, text]); env.dom(id, text); }}});
    const element = env.domElement('khan-output');
    return {pass: JSON.stringify(writes) === JSON.stringify([['khan-output', 'hi <b>x</b>']]) && lines[0] === 'dom:0,-1' && element.textContent === 'hi <b>x</b>' && element.children.length === 0,
      detail: {writes, lines, element_text: element.textContent, element_children: element.children.length, imports: result.imports}};
  });
  await record('worker-bridge-fetch-in-worker', async () => {
    const manifest = await manifestFor('fetch', bytes.fetch, {authorities: ['console.write', 'fetch.get'], imports: FETCH_IMPORTS, fetch: {origins: [self], max_bytes: 4096, max_requests: 4, timeout_ms: 5000}});
    const lines = [];
    await runInHostWorker({manifest, bytes: bytes.fetch, input: `${self}/__probe/hello`, baseUrl: self, platform: 'browser', hooks: {console: text => lines.push(text)}});
    await runInHostWorker({manifest, bytes: bytes.fetch, input: `${denied}/x`, baseUrl: self, platform: 'browser', hooks: {console: text => lines.push(text)}});
    return {pass: lines[0] === 'ok:10:hello main' && lines[1] === 'denied:-1', detail: {lines}};
  });

  await record('compute-only-manifest-cannot-read-adapter-kind', async () => {
    const both = bytes['adapter-compute-and-kind'];
    const computeOnly = await manifestFor('b', both, {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: imports(['console_write', 'gpu_compute_granted'])});
    const approving = await manifestFor('b', both, {target: 'webgpu', authorities: ['console.write', 'webgpu.compute'], imports: imports(['console_write', 'gpu_compute_granted', 'gpu_adapter_kind'])});
    const codes = [await refusal(() => validateHostPackage(computeOnly, both)), await refusal(() => validateHostPackage(approving, both))];
    return {pass: codes[0] === 'H002' && codes[1] === 'H003', detail: {codes}};
  });
  await record('cpu-only-manifest-rejects-adapter-authorities', async () => {
    const cpu = bytes['cpu-only'];
    const manifest = await manifestFor('c', cpu, {authorities: ['console.write', 'webgpu.adapter-kind'], imports: imports(['console_write'])});
    const code = await refusal(() => validateAuthorityManifest(manifest));
    return {pass: code === 'M010', detail: {code}};
  });
  await record('forbidden-device-import-refused', async () => {
    const device = bytes['forbidden-device'];
    const code = await refusal(async () => validateHostPackage(await manifestFor('d', device, {}), device));
    return {pass: code === 'H001', detail: {code}};
  });
  await record('component-and-wasi-mismatch-diagnostics', async () => {
    const wasi = bytes.wasi;
    const wasiCode = await refusal(async () => validateHostPackage(await manifestFor('w', wasi, {}), wasi));
    const componentCode = await refusal(() => readModuleImports(Uint8Array.from([0, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00])));
    const profileCode = await refusal(async () => {
      const foreign = await manifestFor('p', wasi, {});
      foreign.package.world = 'wasi:cli/command@0.2.6';
      validateAuthorityManifest(foreign);
    });
    return {pass: wasiCode === 'C002' && componentCode === 'C001' && profileCode === 'C003', detail: {wasi: wasiCode, component: componentCode, profile: profileCode}};
  });

  // The adapter provider is the engine's own WebGPU entry point when present. Only isFallbackAdapter, vendor and
  // architecture are read; this is a host-provider measurement, not GPU qualification or a device probe.
  await record('adapter-authorities-with-real-provider', async () => {
    let adapterInfo = null;
    let adapterReturned = false;
    const gpuPresent = typeof navigator !== 'undefined' && typeof navigator.gpu === 'object';
    if (gpuPresent) {
      try {
        const adapter = await Promise.race([navigator.gpu.requestAdapter(), new Promise(resolve => setTimeout(() => resolve(null), 5000))]);
        adapterReturned = adapter !== null && adapter !== undefined;
        if (adapterReturned) adapterInfo = adapter.info ?? (await adapter.requestAdapterInfo?.()) ?? null;
      } catch { adapterInfo = null; }
    }
    const info = coarsenAdapterInfo(adapterInfo);
    const bytesInfo = bytes['adapter-info'];
    const lines = [];
    const manifest = await manifestFor('i', bytesInfo, {target: 'webgpu', authorities: ['console.write', 'webgpu.adapter-kind', 'webgpu.coarse-adapter-info'],
      imports: imports(['console_write', 'gpu_adapter_kind', 'gpu_coarse_vendor', 'gpu_coarse_architecture'])});
    const host = await instantiateHostPackage(manifest, bytesInfo, {console: text => lines.push(text), gpu: {adapter: info}});
    await host.run();
    host.dispose();
    const kindIndex = ['hardware', 'fallback-software', 'unreported'].indexOf(info.kind);
    return {pass: lines[0] === `kind=${kindIndex} vendor=${info.vendor} arch=${info.architecture}`, detail: {navigator_gpu: gpuPresent ? 'present' : 'absent', adapter_returned: adapterReturned, adapter_kind: info.kind, vendor: info.vendor, architecture: info.architecture, module_output: lines[0]}};
  });
  await record('jspi-probe-informational', async () => ({pass: true, detail: {
    webassembly_suspending: typeof WebAssembly.Suspending, webassembly_promising: typeof WebAssembly.promising,
    note: 'recorded only; every scenario above ran on the explicit step state machine and none depends on JSPI'}}));

  return {results, counts: {passed: results.filter(r => r.status === 'passed').length, failed: results.filter(r => r.status === 'failed').length, cells: results.length}};
}
