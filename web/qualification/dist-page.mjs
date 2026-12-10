import {validateWebManifest, verifyWebAssets} from '../web-manifest.mjs';

// Runs inside a real browser page served by run-browsers.mjs --suite dist and posts one report back. The dist under
// test is served from several base URLs; the page finds the content-hashed loader through the manifest and
// imports it from there, so nothing depends on the loader's hashed name or on import.meta.url adjacency.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const results = [];
const record = async (id, fn) => {
  try {
    const {pass, detail} = await fn();
    results.push({id, status: pass ? 'passed' : 'failed', detail});
  } catch (error) {
    results.push({id, status: 'failed', detail: `exception ${error?.name}: ${error?.message}`});
  }
};
const FORCED_SCALAR = {webAssembly: {validate: () => false, Memory: class { constructor() { throw new TypeError('forced'); } }}, crossOriginIsolated: false};

async function loadFrom(path, {host = {}, baseUrl} = {}) {
  const base = new URL(path, location.href);
  const manifest = await (await fetch(new URL('khan.web.json', base))).json();
  const {loadWebPackage} = await import(new URL(manifest.package.loader, base).href);
  const requested = [];
  const loggingFetch = (url, init) => { requested.push(new URL(url).pathname.slice(base.pathname.length)); return fetch(url, init); };
  let text = '';
  const loaded = await loadWebPackage({baseUrl: baseUrl ?? base.href, fetch: loggingFetch, host, output: chunk => { text += chunk; }});
  return {manifest, loaded, requested, text: () => text};
}
const refusalCode = async fn => { try { await fn(); return 'no error'; } catch (error) { return error.code ?? `${error.name}: ${error.message}`; } };

try {
  await record('load-from-plain-base', async () => {
    const {manifest, loaded, requested} = await loadFrom('/dist/');
    const selected = manifest.package.modules.find(module => module.feature_set === loaded.selection.feature_set).file;
    const sum = String(loaded.instance.call('add', [40n, 2n]));
    return {pass: sum === '42' && JSON.stringify(requested) === JSON.stringify(['khan.web.json', selected]),
      detail: {selected: loaded.selection.feature_set, requested, sum, build_id: loaded.package.build_id.slice(0, 12), isolated: globalThis.crossOriginIsolated}};
  });
  await record('load-from-relocated-base', async () => {
    const plain = await loadFrom('/dist/');
    const {loaded, requested} = await loadFrom('/relocated/a/b/c/');
    return {pass: loaded.package.build_id === plain.loaded.package.build_id && loaded.instance.call('add', [1n, 2n]) === 3n && requested.length === 2,
      detail: {requested, selected: loaded.selection.feature_set}};
  });
  await record('forced-scalar-fetches-only-the-baseline', async () => {
    const {manifest, loaded, requested} = await loadFrom('/dist/', {host: FORCED_SCALAR});
    const baseline = manifest.package.modules.find(module => module.feature_set === 'mvp').file;
    return {pass: loaded.selection.feature_set === 'mvp' && JSON.stringify(requested) === JSON.stringify(['khan.web.json', baseline]), detail: {requested, rejected: loaded.selection.rejected}};
  });
  await record('worker-file-resolved-through-the-manifest', async () => {
    const {manifest, loaded} = await loadFrom('/relocated/a/b/c/');
    let output = '';
    const result = await loaded.runInWorker({name: 'main', output: text => { output += text; }, platform: 'browser'});
    return {pass: result.status === 'success' && output === '42\n' && loaded.workerUrl('scalar').pathname.endsWith(manifest.package.workers[0].file),
      detail: {status: result.status, output, worker_url_path: loaded.workerUrl('scalar').pathname}};
  });
  await record('every-listed-asset-is-served-and-verifies', async () => {
    const base = new URL('/dist/', location.href);
    const manifest = validateWebManifest(await (await fetch(new URL('khan.web.json', base))).json());
    const inspected = await verifyWebAssets(manifest, async path => new Uint8Array(await (await fetch(new URL(path, base))).arrayBuffer()));
    return {pass: inspected.size === manifest.features.entries.length, detail: {files: manifest.files.length, modules: inspected.size}};
  });
  await record('tampered-module-refused-before-use', async () => {
    const code = await refusalCode(() => loadFrom('/tampered/'));
    return {pass: code === 'V004', detail: {code}};
  });
  await record('incompatible-loader-abi-refused', async () => {
    const code = await refusalCode(() => loadFrom('/incompatible/'));
    return {pass: code === 'M015', detail: {code}};
  });
  await record('debug-profile-refused-in-release-loader', async () => {
    const code = await refusalCode(() => loadFrom('/debug/'));
    return {pass: code === 'M012', detail: {code}};
  });
  await record('base-url-without-trailing-slash-refused', async () => {
    const code = await refusalCode(() => loadFrom('/dist/', {baseUrl: new URL('/dist', location.href).href}));
    return {pass: code === 'V009', detail: {code}};
  });
  const counts = {passed: results.filter(r => r.status === 'passed').length, failed: results.filter(r => r.status === 'failed').length, cells: results.length};
  await post({ok: true, page: {userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext}, report: {results, counts}});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
