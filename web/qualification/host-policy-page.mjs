// Host document of the host-authority world under the shipped policy (K021-AC02/03/04), run by run-host-policy.mjs in a
// real browser. One fresh document per policy variant. It measures what the browser enforces for the component route,
// the khan-web-host-v1 loader, direct hostile page code, a hostile Worker and two embedded plugin frames, and reports every
// outcome as an observed string. Nothing is inferred; a probe that cannot run reports why.
import {instantiateHostPackage} from '../host-authorities.mjs';
import {instantiateComponentPackage, validateComponentPackage} from '../component-adapter.mjs';
import {createPluginChannel, runInHostWorker} from '../host-bridge.mjs';

const cfg = JSON.parse(document.getElementById('variant').textContent);
const PORT = text => String(text ?? '').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT');
const label = error => (typeof error?.code === 'string' ? error.code : error?.name ?? 'Error');
const settle = ms => new Promise(resolve => setTimeout(resolve, ms));
const post = body => fetch(`${cfg.origins.main}/report`, {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)}).then(response => response.json());
const finish = async body => {
  let reply;
  try { reply = await post({variant: cfg.variant, step: cfg.step, ...body}); } catch { reply = undefined; }
  if (reply?.next) location.replace(reply.next);
};

const observed = {};
const detail = {};
const violations = [];
let phase = 'page';
const blockedClass = uri => {
  try { const url = new URL(uri); return url.origin === location.origin ? 'same-origin-url' : 'other-origin-url'; } catch { return String(uri).slice(0, 30); }
};
document.addEventListener('securitypolicyviolation', event => violations.push({effective_directive: event.effectiveDirective, blocked: blockedClass(event.blockedURI), disposition: event.disposition, phase}));

const base = `${cfg.origins.main}/v/${cfg.variant}`;
const getJson = async url => (await fetch(url, {credentials: 'omit'})).json();
const getBytes = async url => new Uint8Array(await (await fetch(url, {credentials: 'omit'})).arrayBuffer());
const output = () => document.getElementById('khan-output');

async function componentScenarios() {
  const pins = await getJson(`${cfg.origins.main}/web/component/pins.json`);
  const load = async name => {
    const root = `${base}/pkg/component/${name}`;
    const descriptor = await getJson(`${root}/khan.component.json`);
    const componentBytes = await getBytes(`${root}/${descriptor.component.path}`);
    const files = new Map();
    for (const file of descriptor.adapter.files) files.set(file.path, await getBytes(`${root}/${file.path}`));
    return {descriptor, componentBytes, files, importModule: path => import(`${root}/${path}`)};
  };
  try {
    const adder = await load('adder');
    const instance = await instantiateComponentPackage({...adder, hostImports: {}}, pins);
    observed['component.adder.add'] = String(instance.exports['khan:scalar/ops@0.1.0'].add(40n, 2n));
    observed['component.adder.imports'] = String(instance.imports.length);
  } catch (error) { observed['component.adder.add'] = `refused:${label(error)}`; detail.component_adder = PORT(error?.message).slice(0, 200); }
  try {
    const metered = await load('metered-adder');
    let ticks = 0;
    const instance = await instantiateComponentPackage({...metered, hostImports: {'khan:scalar/meter@0.1.0': {tick: count => { ticks += count; }}}}, pins);
    const sum = instance.exports['khan:scalar/ops@0.1.0'].add(1n, 2n);
    observed['component.metered.add'] = String(sum);
    observed['component.metered.ticks'] = String(ticks);
  } catch (error) { observed['component.metered.add'] = `refused:${label(error)}`; detail.component_metered = PORT(error?.message).slice(0, 200); }
  for (const name of ['wasi-random', 'undeclared-host', 'wrong-version', 'extra-export']) {
    try { const sample = await load(name); await validateComponentPackage(sample.descriptor, sample.componentBytes, pins); observed[`component.mismatch.${name}`] = 'accepted'; } catch (error) { observed[`component.mismatch.${name}`] = label(error); }
  }
}

async function hostScenarios() {
  const fetchManifest = await getJson(`${base}/pkg/host/fetch.manifest.json`);
  const fetchBytes = await getBytes(`${base}/pkg/host/fetch.wasm`);
  const run = async (input, baseUrl = cfg.origins.main) => {
    const lines = [];
    const host = await instantiateHostPackage(fetchManifest, fetchBytes, {console: text => lines.push(text), fetch: (...args) => globalThis.fetch(...args), baseUrl});
    try { await host.run(input); } finally { host.dispose(); }
    return lines[0];
  };
  try { observed['fetch.granted_cors'] = await run(`${cfg.origins.cors}/hello`); } catch (error) { observed['fetch.granted_cors'] = `refused:${label(error)}`; }
  try { observed['fetch.nocors_origin'] = await run(`${cfg.origins.nocors}/hello`); } catch (error) { observed['fetch.nocors_origin'] = `refused:${label(error)}`; }
  try { observed['fetch.module_denied_origin'] = await run(`${cfg.origins.denied}/module`); } catch (error) { observed['fetch.module_denied_origin'] = `refused:${label(error)}`; }
  const lines = [];
  const bridge = async input => {
    const before = lines.length;
    try { await runInHostWorker({manifest: fetchManifest, bytes: fetchBytes, input, baseUrl: cfg.origins.main, platform: 'browser', timeoutMs: 12000, hooks: {console: text => lines.push(text)}}); } catch (error) { lines.push(`refused:${label(error)}`); }
    return lines[before];
  };
  observed['worker_bridge.fetch_self'] = await bridge(`${base}/hello-self`);
  // The manifest grants the CORS origin, but the Worker script's own response CSP is narrower (connect-src 'self').
  observed['worker_bridge.fetch_cors_origin'] = await bridge(`${cfg.origins.cors}/hello`);
}

// Hostile Wasm modules are validated by the trusted host realm before any Worker or instance exists.
async function hostileScenarios() {
  for (const entry of cfg.hostile) {
    const manifest = await getJson(`${base}/pkg/host/${entry.name}.manifest.json`);
    const bytes = await getBytes(`${base}/pkg/host/${entry.name}.wasm`);
    try { await runInHostWorker({manifest, bytes, baseUrl: cfg.origins.main, platform: 'browser', timeoutMs: 5000, hooks: {}}); observed[`hostile.${entry.name}`] = 'accepted'; } catch (error) { observed[`hostile.${entry.name}`] = label(error); }
  }
}

async function permissionProbe(prefix) {
  const api = document.permissionsPolicy ?? document.featurePolicy;
  if (!api) { observed[`${prefix}.api`] = 'none'; observed[`${prefix}.allowed_denied_features`] = 'unsupported'; return; }
  const supported = typeof api.features === 'function' ? api.features() : cfg.pp_features;
  const checked = cfg.pp_features.filter(feature => supported.includes(feature));
  observed[`${prefix}.api`] = document.permissionsPolicy ? 'permissionsPolicy' : 'featurePolicy';
  observed[`${prefix}.allowed_denied_features`] = checked.filter(feature => api.allowsFeature(feature)).join(',');
  observed[`${prefix}.checked_features`] = String(checked.length);
}

async function pageAdversary() {
  phase = 'adversary';
  observed['doc.wasm_compile'] = await WebAssembly.compile(new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])).then(() => 'ok', error => `refused:${label(error)}`);
  try { observed['doc.eval'] = new Function('return 7')() === 7 ? 'allowed' : 'wrong'; } catch (error) { observed['doc.eval'] = `refused:${label(error)}`; }
  try { await fetch(`${cfg.origins.denied}/page`, {mode: 'no-cors'}); observed['adversary.direct_fetch_denied'] = 'reached'; } catch (error) { observed['adversary.direct_fetch_denied'] = `blocked:${label(error)}`; }
  await settle(150);
  observed['adversary.direct_fetch_denied.csp_event'] = String(violations.some(entry => entry.phase === 'adversary' && entry.effective_directive === 'connect-src' && entry.blocked === 'other-origin-url' && entry.disposition === 'enforce'));
  phase = 'page';
  await permissionProbe('pp.document');
  try {
    const position = await new Promise((resolve, reject) => { const timer = setTimeout(() => reject(new Error('timeout')), 3000); navigator.geolocation.getCurrentPosition(() => { clearTimeout(timer); resolve('position'); }, error => { clearTimeout(timer); resolve(`error:${error.code}`); }); });
    detail.geolocation_call = position;
  } catch (error) { detail.geolocation_call = `exception:${label(error)}`; }
}

async function workerAdversary() {
  const reply = await new Promise(resolve => {
    let worker;
    const timer = setTimeout(() => { try { worker?.terminate(); } catch { /* gone */ } resolve({timeout: true}); }, 8000);
    try { worker = new Worker(`${cfg.origins.main}/web/qualification/host-policy-worker.mjs`, {type: 'module'}); } catch (error) { clearTimeout(timer); resolve({error: label(error)}); return; }
    worker.addEventListener('error', event => { clearTimeout(timer); resolve({error: `event:${PORT(event.message)}`}); });
    worker.addEventListener('message', event => { clearTimeout(timer); worker.terminate(); resolve(event.data); });
    worker.postMessage({origins: cfg.origins, variant: cfg.variant});
  });
  if (!reply.results) { observed['worker.adversary'] = reply.timeout ? 'timeout' : `refused:${reply.error}`; return; }
  for (const [key, value] of Object.entries(reply.results)) observed[`worker.adversary.${key}`] = value;
  detail.worker_violations = reply.violations;
}

// A Worker takes its CSP from its own script response. A hostile page can therefore start a Worker from any same-origin
// script URL; if that response carries no connect-src limit the Worker is free to reach the never-granted origin.
async function assetWorker() {
  const reply = await new Promise(resolve => {
    let worker;
    const timer = setTimeout(() => { try { worker?.terminate(); } catch { /* gone */ } resolve({timeout: true}); }, 8000);
    try { worker = new Worker(`${base}/pkg/asset-worker.mjs`, {type: 'module'}); } catch (error) { clearTimeout(timer); resolve({error: label(error)}); return; }
    worker.addEventListener('error', event => { clearTimeout(timer); resolve({error: `event:${PORT(event.message)}`}); });
    worker.addEventListener('message', event => { clearTimeout(timer); worker.terminate(); resolve(event.data); });
    worker.postMessage({origins: cfg.origins, variant: cfg.variant, tag: 'asset-worker'});
  });
  observed['adversary.asset_worker_fetch_denied'] = reply.results?.fetch_denied ?? (reply.timeout ? 'timeout' : `refused:${reply.error}`);
  observed['adversary.asset_worker_fetch_granted_origin'] = reply.results?.fetch_granted_origin ?? 'n/a';
}

async function frame(role, domLog, channelHolder) {
  const frameElement = document.createElement('iframe');
  frameElement.setAttribute('allow', 'camera; microphone; geolocation');
  frameElement.src = `${base}/${role === 'sandboxed' ? 'plugin' : 'plugin-control'}`;
  const channel = channelHolder?.(frameElement);
  const {port1, port2} = new MessageChannel();
  const report = await new Promise(resolve => {
    const timer = setTimeout(() => resolve({type: 'no-report'}), 20000);
    port1.onmessage = event => {
      if (event.data?.type === 'ready') port1.postMessage({type: 'go'});
      else if (event.data?.type === 'report') { clearTimeout(timer); resolve(event.data); }
    };
    frameElement.addEventListener('load', () => frameElement.contentWindow.postMessage({type: 'port'}, '*', [port2]));
    document.body.append(frameElement);
  });
  return {report, channel};
}

async function frameScenarios() {
  const domLog = [];
  const manifest = {dom: {slots: ['khan-output']}};
  let channel;
  const sandboxed = await frame('sandboxed', domLog, element => {
    channel = createPluginChannel({frame: element, manifest, hooks: {console: () => {}, dom: (id, text) => { domLog.push([id, text.length]); output().textContent = text; }}});
    return channel;
  });
  await settle(200);
  const report = sandboxed.report;
  if (report.type !== 'report') observed['frame.plugin'] = `no-report:${report.type}`;
  else {
    for (const [key, value] of Object.entries(report.results)) observed[`frame.plugin.${key}`] = value;
    detail.plugin_violations = report.violations;
  }
  const control = await frame('control', domLog);
  await settle(200);
  if (control.report.type !== 'report') observed['frame.control'] = `no-report:${control.report.type}`;
  else for (const [key, value] of Object.entries(control.report.results)) observed[`frame.control.${key}`] = value;
  const stats = channel.stats;
  observed['frame.plugin.bridge.accepted'] = String(stats.accepted);
  observed['frame.plugin.bridge.rejection_codes'] = stats.rejection_codes.join(',');
  observed['frame.plugin.bridge.foreign_window_messages'] = String(stats.foreign);
  observed['frame.plugin.bridge.dom_writes'] = JSON.stringify(domLog);
  observed['frame.plugin.bridge.output_children'] = String(output().children.length);
  observed['frame.plugin.bridge.output_is_text'] = String(output().textContent === '<img src=x onerror=alert(1)>');
  observed['frame.plugin.bridge.secret_slot_absent'] = String(document.getElementById('khan-secret') === null);
  observed['frame.parent_hash_changed'] = String(location.hash === '#khan-adversary-nav');
  observed['frame.parent_marker.sandboxed'] = String(document.getElementById('khan-adversary-sandboxed') !== null);
  observed['frame.parent_marker.control'] = String(document.getElementById('khan-adversary-control') !== null);
  channel.close();
}

try {
  if (cfg.scenario === 'host-embedded') {
    parent.postMessage({khan: 'embed-child', which: 'host', variant: cfg.variant}, '*');
  } else {
    const watchdog = setTimeout(() => finish({ok: false, error: 'page watchdog: variant did not finish in 100 s'}), 100000);
    const output0 = document.createElement('pre');
    output0.id = 'khan-output';
    document.body.append(output0);
    await pageAdversary();
    await componentScenarios();
    await hostScenarios();
    await hostileScenarios();
    await workerAdversary();
    await assetWorker();
    await frameScenarios();
    await settle(200);
    clearTimeout(watchdog);
    await finish({ok: true, env: {user_agent: navigator.userAgent, secure_context: String(globalThis.isSecureContext)}, observed, detail, violations: violations.map(({phase, ...rest}) => ({phase, ...rest}))});
  }
} catch (error) {
  await finish({ok: false, error: String(error?.stack ?? error)});
}
