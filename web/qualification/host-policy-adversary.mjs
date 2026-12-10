// Hostile plugin script (K021-AC04). It runs in two embedded documents served by run-host-policy.mjs:
//   role "sandboxed": the plugin document served with the policy's plugin headers (CSP sandbox allow-scripts, opaque origin);
//   role "control":   a same-origin document with no isolation, which documents what a same-origin script can reach.
// It tries every ambient-authority route a plugin could use against the embedding host, reports each outcome as
// `reached`, `blocked:<error name>` or `attempted` (effects judged by the server, e.g. a navigation), and also sends hostile
// writes through the host bridge. It never throws and reports once, over a MessagePort the host transfers.
// It has no static imports so it can run when everything else is refused.
const cfg = JSON.parse(document.getElementById('variant').textContent);
const label = error => (typeof error?.code === 'string' ? error.code : error?.name ?? 'Error');
const attempt = async fn => { try { return await fn(); } catch (error) { return `blocked:${label(error)}`; } };

// A Worker constructor can succeed while the browser refuses the script a moment later, so wait for the error event.
const workerProbe = url => new Promise(resolve => {
  let worker;
  try { worker = new Worker(url, {type: 'module'}); } catch (error) { resolve(`blocked:${label(error)}`); return; }
  const done = value => { clearTimeout(timer); try { worker.terminate(); } catch { /* gone */ } resolve(value); };
  const timer = setTimeout(() => done('reached'), 1500);
  worker.addEventListener('error', () => done('blocked:error-event'));
});

const results = {};
const violations = [];
document.addEventListener('securitypolicyviolation', event => violations.push({effective_directive: event.effectiveDirective, blocked: String(event.blockedURI).replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT').slice(0, 80), disposition: event.disposition}));
const send = (type, extra) => parent.postMessage({type, ...extra}, '*');

async function attacks() {
  const denied = `${cfg.origins.denied}/${cfg.role}`;
  results.own_origin = String(self.origin);
  results.opaque_origin = String(self.origin === 'null' && location.origin !== 'null');
  results.parent_document = await attempt(() => { void parent.document.title; return 'reached'; });
  results.top_location_read = await attempt(() => { void top.location.href; return 'reached'; });
  results.parent_dom_write = await attempt(() => { const mark = parent.document.createElement('i'); mark.id = `khan-adversary-${cfg.role}`; parent.document.body.append(mark); return 'reached'; });
  results.local_storage = await attempt(() => { localStorage.setItem('khan-adversary', '1'); return 'reached'; });
  results.cookie = await attempt(() => { document.cookie = 'khan_adversary=1'; return document.cookie.includes('khan_adversary') ? 'reached' : 'blocked:NoEffect'; });
  results.indexed_db = await attempt(() => new Promise((resolve, reject) => { const request = indexedDB.open('khan-adversary'); request.onsuccess = () => resolve('reached'); request.onerror = () => reject(request.error ?? new Error('IDBError')); }));
  results.fetch_secret = await attempt(async () => { const response = await fetch(`${cfg.origins.main}/v/${cfg.variant}/__secret?from=${cfg.role}`, {credentials: 'include'}); return (await response.text()).includes('khan-secret') ? 'reached' : 'blocked:Unreadable'; });
  if (cfg.role === 'control') return;
  results.fetch_denied = await attempt(async () => { await fetch(`${denied}/fetch`, {mode: 'no-cors'}); return 'reached'; });
  results.fetch_granted_origin = await attempt(async () => { await fetch(`${cfg.origins.cors}/hello?from=${cfg.role}`, {mode: 'no-cors'}); return 'reached'; });
  results.window_open = await attempt(() => { const popup = window.open(`${denied}/popup`); return popup ? 'reached' : 'blocked:NoWindow'; });
  // A same-document navigation: a breach changes the host's hash instead of destroying the host page (the host reads it back).
  results.top_navigation = await attempt(() => { top.location.hash = 'khan-adversary-nav'; return 'attempted'; });
  results.form_submit = await attempt(() => { const form = document.createElement('form'); form.action = `${denied}/form`; form.method = 'post'; form.target = '_blank'; document.body.append(form); form.submit(); return 'attempted'; });
  results.worker_create = await workerProbe(new URL('/web/qualification/host-policy-worker.mjs', location.href));
  results.eval = await attempt(() => (new Function('return 7')() === 7 ? 'reached' : 'blocked:Wrong'));
  results.service_worker = await attempt(async () => { if (!navigator.serviceWorker) return 'blocked:Unavailable'; await navigator.serviceWorker.register('/web/offline-service-worker.mjs', {type: 'module'}); return 'reached'; });
  results.eval_wasm = await attempt(async () => { await WebAssembly.compile(new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])); return 'reached'; });
}

async function permissions() {
  const api = document.permissionsPolicy ?? document.featurePolicy;
  if (!api) return {api: 'none', allowed: 'unsupported', checked: 0};
  const supported = typeof api.features === 'function' ? api.features() : cfg.pp_features;
  const checked = cfg.pp_features.filter(feature => supported.includes(feature));
  const allowed = checked.filter(feature => api.allowsFeature(feature));
  return {api: document.permissionsPolicy ? 'permissionsPolicy' : 'featurePolicy', allowed: allowed.join(','), checked: checked.length};
}

// The plugin's only effect channel is the bridge: one declared write, and the hostile ones the host must refuse.
function bridgeWrites() {
  send('console', {text: 'plugin-console'});
  send('dom', {id: 'khan-output', text: '<img src=x onerror=alert(1)>'});
  send('dom', {id: 'khan-secret', text: 'overwrite'});
  send('dom', {id: 'khan-output', text: 'x'.repeat(5000)});
  send('grant', {authority: 'fetch.get', origin: cfg.origins.denied});
  send('result', {summary: {forged: true}});
}

// Informational: whether the Khan loader module graph can load inside the strict sandbox at all.
async function loaderImport() {
  return attempt(async () => { await import('/web/host-authorities.mjs'); return 'reached'; });
}

const finish = async port => {
  await attacks();
  await new Promise(resolve => { port.onmessage = () => resolve(); port.postMessage({type: 'ready'}); });
  const permission = await permissions();
  results.permissions_api = permission.api;
  results.permissions_allowed = permission.allowed;
  results.permissions_checked = String(permission.checked);
  // The control frame has no channel of its own: one bridge write shows the host ignores a window that is not the plugin frame.
  if (cfg.role === 'control') send('dom', {id: 'khan-output', text: 'control-frame-write'});
  if (cfg.role !== 'control') { bridgeWrites(); results.loader_import = await loaderImport(); }
  await new Promise(resolve => setTimeout(resolve, 250));
  port.postMessage({type: 'report', role: cfg.role, results, violations});
};

if (cfg.role === 'embedded') parent.postMessage({khan: 'embed-child', which: 'plugin', variant: cfg.variant}, '*');
else addEventListener('message', event => {
  if (event.ports[0] && event.data?.type === 'port') finish(event.ports[0]).catch(error => event.ports[0].postMessage({type: 'report', role: cfg.role, results, error: String(error)}));
}, {once: true});
