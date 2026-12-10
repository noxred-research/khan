// Runs inside a real browser page served by run-policy.mjs, once per policy variant (a fresh document per variant).
// It loads the dist through its manifest, compiles/instantiates Wasm in the document realm and in a dedicated Worker,
// and reports what each realm actually did under the response headers the fixture served. It has no imports, so it runs
// under any variant policy (`script-src 'self'` is enough).
const cfg = JSON.parse(document.getElementById('variant').textContent);
const PORT = text => String(text ?? '').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:PORT');
const describe = error => ({name: error?.name ?? typeof error, code: typeof error?.code === 'string' ? error.code : undefined, message: PORT(error?.message ?? error).slice(0, 300)});
const label = error => (typeof error?.code === 'string' ? error.code : error?.name ?? 'unknown');
const settle = ms => new Promise(resolve => setTimeout(resolve, ms));
const post = body => fetch(cfg.report_url ?? '/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)}).then(response => response.json());
const finish = async body => {
  let reply;
  try { reply = await post({variant: cfg.variant, ...body}); } catch (error) { reply = undefined; }
  if (reply?.next) location.replace(reply.next);
};
const headersOf = response => Object.fromEntries([...response.headers.entries()].sort(([a], [b]) => (a < b ? -1 : 1)));

const violations = [];
let phase = 'dist';
const blockedClass = uri => {
  if (!uri) return '';
  if (/^[a-z-]+$/.test(uri)) return uri;
  try { const url = new URL(uri); return url.origin === location.origin ? 'same-origin-url' : url.protocol === 'data:' ? 'data' : 'other-origin-url'; } catch { return 'other'; }
};
document.addEventListener('securitypolicyviolation', event => violations.push({
  phase, effective_directive: event.effectiveDirective, violated_directive: event.violatedDirective.split(' ')[0], blocked: blockedClass(event.blockedURI), disposition: event.disposition, status_code: event.statusCode,
}));
const watchdog = cfg.scenario === 'embed-child' ? undefined : setTimeout(() => finish({ok: false, error: 'page watchdog: variant did not finish in 45 s'}), 45000);

const env = () => ({user_agent: navigator.userAgent, cross_origin_isolated: String(globalThis.crossOriginIsolated), shared_array_buffer: String(typeof SharedArrayBuffer !== 'undefined')});
const EMPTY_MODULE = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);

async function controls(observed, detail) {
  phase = 'controls';
  try { await WebAssembly.compile(EMPTY_MODULE); observed['doc.raw_compile'] = 'ok'; } catch (error) { observed['doc.raw_compile'] = `refused:${label(error)}`; detail.raw_compile = describe(error); }
  try { observed['doc.eval'] = new Function('return 7')() === 7 ? 'allowed' : 'wrong'; } catch (error) { observed['doc.eval'] = `refused:${label(error)}`; detail.eval = describe(error); }
  await settle(150);
  phase = 'dist';
}

async function fetchHeaders(url, requestHeaders = {}) {
  try { return headersOf(await fetch(url, {credentials: 'omit', cache: 'no-store', headers: requestHeaders})); } catch (error) { return {error: describe(error)}; }
}

// A fixture with `client.trusted_types` measures Trusted Types: whether the engine has it, and whether a page-created policy can be handed to the
// dist's scheduler as `scriptUrlPolicy`. `client.trusted_types.policy` names the policy the page tries to create; null means none is offered.
let ttPolicy;
function trustedTypesSetup(observed, detail) {
  if (!cfg.client?.trusted_types) return;
  observed['tt.supported'] = String(typeof trustedTypes !== 'undefined');
  const name = cfg.client.trusted_types.policy;
  if (!name) return;
  if (typeof trustedTypes === 'undefined') { observed['tt.policy_created'] = 'unsupported'; return; }
  try {
    ttPolicy = trustedTypes.createPolicy(name, {createScriptURL: value => { const url = new URL(value, location.href); if (url.origin !== location.origin) throw new TypeError('worker script URL must be same-origin'); return url.href; }});
    observed['tt.policy_created'] = 'ok';
  } catch (error) { observed['tt.policy_created'] = `refused:${label(error)}`; detail.tt_policy = describe(error); }
}

async function probeWorker(url, timeoutMs, policy) {
  return new Promise(resolve => {
    let worker;
    const done = (state, detail = {}) => { clearTimeout(timer); try { worker?.terminate(); } catch { /* gone */ } resolve({state, ...detail}); };
    const timer = setTimeout(() => done('timeout'), timeoutMs);
    try { worker = new Worker(policy ? policy.createScriptURL(url.href) : url, {type: 'module'}); } catch (error) { done(`refused:${label(error)}`, {stage: 'constructor', ...describe(error)}); return; }
    worker.addEventListener('error', event => done('refused:error-event', {stage: 'error-event', message: PORT(event.message)}));
    // The Worker's fixed entry point answers an unknown request with a result (older workers) or an `error` reply (current workers): either way its script ran.
    worker.addEventListener('message', event => done((event.data?.type === 'result' || event.data?.type === 'error') && /invalid scalar Worker request/.test(String(event.data?.error?.message)) ? 'ok' : 'unexpected-reply', {reply: String(event.data?.error?.message ?? event.data?.type)}));
    worker.postMessage({type: 'probe'});
  });
}

// A script element the page creates without a nonce. With 'strict-dynamic' a trusted (nonced) script may add scripts; with a nonce alone it may not.
// The URL carries a query so the module map cannot answer it from the loader imported earlier: the request must be admitted by CSP again.
async function injectedScript(url) {
  return new Promise(resolve => {
    const script = document.createElement('script');
    const done = state => { clearTimeout(timer); script.remove(); resolve(state); };
    const timer = setTimeout(() => done('timeout'), 5000);
    script.type = 'module';
    script.addEventListener('load', () => done('loaded'));
    script.addEventListener('error', () => done('refused:error-event'));
    script.src = `${url.href}?injected=1`;
    document.head.append(script);
  });
}

async function compute() {
  const observed = {};
  const detail = {};
  Object.assign(observed, Object.fromEntries(Object.entries(env()).filter(([key]) => key !== 'user_agent').map(([key, value]) => [`isolation.${key}`, value])));
  const base = cfg.dist_base;
  const sameOrigin = cfg.dist_origin === 'same';
  trustedTypesSetup(observed, detail);
  await controls(observed, detail);

  // Page-observed response headers of the realms the fixture serves (readable only same-origin).
  const pageHeaders = {document: await fetchHeaders(location.href, {'x-khan-probe': '1'})};
  let manifest;
  try {
    manifest = await (await fetch(new URL(cfg.paths.manifest, base), {credentials: 'omit'})).json();
    observed['doc.manifest_fetch'] = 'ok';
  } catch (error) { observed['doc.manifest_fetch'] = `refused:${label(error)}`; detail.manifest_fetch = describe(error); }
  // The runner derives these paths from the real dist's khan.web.json; when the page can read the manifest it must agree.
  const paths = cfg.paths;
  if (manifest) observed['doc.manifest_paths_agree'] = String(manifest.package.loader === paths.loader && manifest.package.workers[0].file === paths.worker && manifest.features.entries.find(entry => entry.feature_set === 'mvp').module === paths.wasm_mvp);
  if (sameOrigin) {
    pageHeaders.loader = await fetchHeaders(new URL(paths.loader, base));
    pageHeaders.wasm = await fetchHeaders(new URL(paths.wasm_mvp, base));
    pageHeaders.worker = await fetchHeaders(new URL(paths.worker, base));
  }
  if (!sameOrigin) {
    try { const response = await fetch(new URL(cfg.paths.manifest, base), {mode: 'no-cors', credentials: 'omit'}); observed['doc.no_cors_fetch'] = response.type === 'opaque' ? 'opaque' : `unexpected:${response.type}`; } catch (error) { observed['doc.no_cors_fetch'] = `refused:${label(error)}`; detail.no_cors_fetch = describe(error); }
  }

  // Document realm: import the loader, then load and call through its own API.
  let loaded;
  let loaderModule;
  try { loaderModule = await import(new URL(paths.loader, base).href); observed['doc.loader_import'] = 'ok'; } catch (error) { observed['doc.loader_import'] = `refused:${label(error)}`; detail.loader_import = describe(error); }
  if (cfg.client?.injected_script) { observed['doc.injected_script'] = await injectedScript(new URL(paths.loader, base)); await settle(100); }
  let docLoadLabel;
  if (loaderModule) {
    try {
      loaded = await loaderModule.loadWebPackage({baseUrl: base, output: () => {}});
      observed['doc.load'] = 'ok';
      observed['doc.add'] = String(loaded.instance.call('add', [40n, 2n]));
      observed['isolation.feature_set'] = loaded.selection.feature_set;
    } catch (error) { docLoadLabel = label(error); observed['doc.load'] = `refused:${docLoadLabel}`; detail.load = describe(error); }
  } else observed['doc.load'] = 'n/a:loader-import-refused';
  try {
    await WebAssembly.compileStreaming(fetch(new URL(paths.wasm_mvp, base), {credentials: 'omit'}));
    observed['doc.streaming_compile'] = 'ok';
  } catch (error) { observed['doc.streaming_compile'] = `refused:${label(error)}`; detail.streaming_compile = describe(error); }

  // Worker realm: can the Worker be created at all, then does it compile and run under its own response CSP.
  const probe = await probeWorker(new URL(paths.worker, base), 5000, ttPolicy);
  observed['worker.load'] = probe.state;
  detail.worker_probe = probe;
  if (cfg.client?.trusted_types) {
    // The same constructor with a plain URL (no policy): refused where the engine enforces require-trusted-types-for 'script'.
    const plain = ttPolicy ? await probeWorker(new URL(paths.worker, base), 5000) : probe;
    observed['tt.plain_worker'] = plain.state;
    detail.tt_plain_worker = plain;
  }
  if (loaded) {
    observed['worker.route'] = 'loader.runInWorker';
    const result = await loaded.runInWorker({name: 'add', args: [40n, 2n], platform: 'browser', timeoutMs: 6000, output: () => {}, ...(ttPolicy ? {scriptUrlPolicy: ttPolicy} : {})});
    observed['worker.add'] = result.status === 'success' ? String(result.value) : result.status === 'failed' ? `failed:${result.error.name === 'Error' ? result.error.code ?? 'Error' : result.error.name}` : result.status;
    if (result.status !== 'success') detail.worker_run = result.error ? {...result.error, message: PORT(result.error.message)} : {status: result.status};
  } else if (docLoadLabel === 'CompileError') {
    // The document realm may not compile Wasm (compute-in-Worker-only policy): hand the bytes to the Worker through the dist's own scheduler.
    observed['worker.route'] = 'direct-scheduler';
    try {
      const {createWorkerScheduler} = await import(new URL(paths.worker_runtime, base).href);
      const module = (manifest ?? await (await fetch(new URL(cfg.paths.manifest, base), {credentials: 'omit'})).json()).package.modules.find(entry => entry.feature_set === 'mvp');
      const bytes = new Uint8Array(await (await fetch(new URL(paths.wasm_mvp, base), {credentials: 'omit'})).arrayBuffer());
      const scheduler = createWorkerScheduler({platform: 'browser', timeoutMs: 6000, workerUrl: new URL(paths.worker, base), ...(ttPolicy ? {scriptUrlPolicy: ttPolicy} : {})});
      try {
        const result = await scheduler.submit({manifest: module.abi, bytes, name: 'add', args: [40n, 2n], output: () => {}}).result;
        observed['worker.add'] = result.status === 'success' ? String(result.value) : result.status === 'failed' ? `failed:${result.error.name === 'Error' ? result.error.code ?? 'Error' : result.error.name}` : result.status;
        if (result.status !== 'success') detail.worker_run = result.error ? {...result.error, message: PORT(result.error.message)} : {status: result.status};
      } finally { await scheduler.dispose(); }
    } catch (error) { observed['worker.add'] = `n/a:direct-route-${label(error)}`; detail.worker_run = describe(error); }
  } else {
    observed['worker.route'] = 'none';
    observed['worker.add'] = 'n/a:document-load-refused';
  }
  await settle(250);
  const dist = violations.filter(entry => entry.phase === 'dist');
  observed['violation.refused_has_event'] = String(dist.some(entry => entry.disposition === 'enforce'));
  observed['violation.report_only_event'] = String(dist.some(entry => entry.disposition === 'report'));
  if (cfg.client?.trusted_types) {
    observed['tt.sink_violation'] = String(violations.some(entry => entry.effective_directive === 'require-trusted-types-for'));
    observed['tt.policy_violation'] = String(violations.some(entry => entry.effective_directive === 'trusted-types'));
  }
  return {observed, detail, page_headers: pageHeaders};
}

async function landing() {
  const observed = {};
  const detail = {};
  Object.assign(observed, Object.fromEntries(Object.entries(env()).filter(([key]) => key !== 'user_agent').map(([key, value]) => [`isolation.${key}`, value])));
  phase = 'dist';
  try { await WebAssembly.compile(EMPTY_MODULE); observed['doc.raw_compile'] = 'ok'; } catch (error) { observed['doc.raw_compile'] = `refused:${label(error)}`; detail.raw_compile = describe(error); }
  try { observed['doc.eval'] = new Function('return 7')() === 7 ? 'allowed' : 'wrong'; } catch (error) { observed['doc.eval'] = `refused:${label(error)}`; detail.eval = describe(error); }
  await settle(250);
  observed['violation.refused_has_event'] = String(violations.some(entry => entry.disposition === 'enforce'));
  return {observed, detail, page_headers: {document: await fetchHeaders(location.href, {'x-khan-probe': '1'})}};
}

/** Parent page for the frame-ancestors variants: embed the child document and wait for its handshake. */
async function embedParent() {
  const outcome = await new Promise(resolve => {
    const frame = document.createElement('iframe');
    let loadEvent = false;
    const timer = setTimeout(() => resolve({state: 'blocked', load_event: loadEvent}), 4000);
    addEventListener('message', event => {
      if (event.data?.khan !== 'policy-child') return;
      clearTimeout(timer);
      resolve({state: 'loaded', load_event: loadEvent, child: event.data});
    });
    frame.addEventListener('load', () => { loadEvent = true; });
    frame.src = cfg.child_url;
    document.body.append(frame);
  });
  return {observed: {'frame.loaded': outcome.state, 'frame.parent_origin_relation': cfg.parent_origin}, detail: {frame: {state: outcome.state, load_event: outcome.load_event, child_isolated: outcome.child?.cross_origin_isolated}}, page_headers: {}};
}

try {
  if (cfg.scenario === 'embed-child') {
    parent.postMessage({khan: 'policy-child', variant: cfg.variant, cross_origin_isolated: String(globalThis.crossOriginIsolated)}, '*');
  } else {
    const body = cfg.scenario === 'compute' ? await compute() : cfg.scenario === 'landing' ? await landing() : await embedParent();
    clearTimeout(watchdog);
    await finish({ok: true, env: env(), ...body, violations, script_nonce: document.querySelector('script[src]')?.nonce ?? ''});
  }
} catch (error) {
  clearTimeout(watchdog);
  await finish({ok: false, error: String(error?.stack ?? error)});
}
