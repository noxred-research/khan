import * as bundled from './loader-entry.mjs';
import {BUNDLE_SCENARIOS, VARIANT_SCENARIOS, mutatedPath, refusalOf} from './scenario-catalog.mjs';

// The fixture application. The bundler turns this file into a hashed bundle (see run-bundlers.mjs). It runs two routes
// to the same relocated web-dist: `bundled` (the dist's loader and its module graph are bundled INTO this app) and
// `external` (the loader is imported at run time, by the URL the manifest lists, from the relocated dist; the bundler
// is told to leave that import alone). The relocated dist is located ONLY through the absolute `base` query parameter:
// nothing here resolves a dist asset through import.meta.url, apart from the deliberate canary below.
const params = new URLSearchParams(location.search);
const bundler = params.get('bundler');
const base = new URL(params.get('base'));
const expected = {buildId: params.get('build_id'), sum: params.get('sum'), stdout: params.get('stdout')};
const FORCED_SCALAR = {webAssembly: {validate: () => false, Memory: class { constructor() { throw new TypeError('forced'); } }}, crossOriginIsolated: false};
const results = [];

const baseFor = mutation => new URL(mutatedPath(mutation, base.pathname), base).href;
const mark = tag => fetch(`/__mark?tag=${encodeURIComponent(`${bundler}|${tag}`)}`, {cache: 'no-store'});
const getJson = async url => (await fetch(url, {cache: 'no-store'})).json();
const getBytes = async url => new Uint8Array(await (await fetch(url, {cache: 'no-store'})).arrayBuffer());

/** The loader API for one variant, resolved against `baseHref` (a mutated view for the refusal scenarios). */
async function api(variant, baseHref) {
  if (variant === 'bundled') return bundled;
  const manifest = await getJson(new URL('khan.web.json', baseHref));
  const manifestModule = manifest.files.find(entry => /^js\/web-manifest\.[0-9a-f]{12}\.mjs$/.test(entry.path)).path;
  const [loader, web] = await Promise.all([
    import(/* @vite-ignore */ /* webpackIgnore: true */ new URL(manifest.package.loader, baseHref).href),
    import(/* @vite-ignore */ /* webpackIgnore: true */ new URL(manifestModule, baseHref).href),
  ]);
  return {loadWebPackage: loader.loadWebPackage, validateWebManifest: web.validateWebManifest, verifyWebAssets: web.verifyWebAssets};
}

async function load(variant, baseHref, {host = {}, baseUrl = baseHref} = {}) {
  const {loadWebPackage} = await api(variant, baseHref);
  const requested = [];
  let text = '';
  const loggingFetch = (url, init) => { requested.push(new URL(url).pathname.slice(new URL(baseHref).pathname.length)); return fetch(url, init); };
  const loaded = await loadWebPackage({baseUrl, fetch: loggingFetch, host, output: chunk => { text += chunk; }});
  return {loaded, requested, text: () => text};
}

/** verifyWebAssets over the served directory: bytes fetched from baseHref, listing from the loopback server. */
async function verify(variant, baseHref) {
  const {validateWebManifest, verifyWebAssets} = await api(variant, baseHref);
  const manifest = validateWebManifest(await getJson(new URL('khan.web.json', baseHref)));
  const listing = [];
  const inspected = await verifyWebAssets(manifest, path => getBytes(new URL(path, baseHref)), {
    listFiles: async () => { const files = await getJson(`/__listing?dir=${encodeURIComponent(new URL(baseHref).pathname)}`); listing.push(...files); return files; },
  });
  return {manifest, inspected, listing};
}

const selectedModule = (manifest, featureSet) => manifest.package.modules.find(module => module.feature_set === featureSet).file;
const same = (left, right) => JSON.stringify(left) === JSON.stringify(right);
const refusal = async fn => { try { await fn(); return 'no error'; } catch (error) { return refusalOf(error); } };

const bodies = {
  async 'load-from-relocated-base'(variant) {
    const {loaded, requested} = await load(variant, base.href);
    const manifest = await getJson(new URL('khan.web.json', base));
    const selected = selectedModule(manifest, loaded.selection.feature_set);
    const sum = String(loaded.instance.call('add', [40n, 2n]));
    const bundleUrl = new URL(import.meta.url);
    const apart = !base.href.startsWith(new URL('.', bundleUrl).href) && !bundleUrl.href.startsWith(base.href);
    // `requested` holds only the loader's own fetches (the app's read of the manifest is not routed through it).
    return {pass: sum === expected.sum && loaded.package.build_id === expected.buildId && same(requested, ['khan.web.json', selected]) && apart,
      detail: {selected: loaded.selection.feature_set, rejected: loaded.selection.rejected, requested, sum, build_id: loaded.package.build_id.slice(0, 12), isolated: globalThis.crossOriginIsolated,
        base_path: base.pathname, bundle_path: bundleUrl.pathname, bundle_and_dist_in_separate_directories: apart}};
  },
  async 'forced-scalar-fetches-only-the-baseline'(variant) {
    const {loaded, requested} = await load(variant, base.href, {host: FORCED_SCALAR});
    const manifest = await getJson(new URL('khan.web.json', base));
    const baseline = selectedModule(manifest, 'mvp');
    return {pass: loaded.selection.feature_set === 'mvp' && same(requested, ['khan.web.json', baseline]) && String(loaded.instance.call('add', [40n, 2n])) === expected.sum,
      detail: {selected: loaded.selection.feature_set, requested}};
  },
  async 'worker-run-from-relocated-dir'(variant) {
    const {loaded} = await load(variant, base.href);
    const manifest = await getJson(new URL('khan.web.json', base));
    let output = '';
    const result = await loaded.runInWorker({name: 'main', output: text => { output += text; }, platform: 'browser'});
    const workerUrl = loaded.workerUrl('scalar');
    return {pass: result.status === 'success' && output === expected.stdout && workerUrl.href === new URL(manifest.package.workers[0].file, base).href,
      detail: {status: result.status, output, worker_url_path: workerUrl.pathname}};
  },
  async 'every-listed-asset-is-served-and-verifies'(variant) {
    const {manifest, inspected, listing} = await verify(variant, base.href);
    return {pass: inspected.size === manifest.features.entries.length && listing.length === manifest.files.length + 1, detail: {files: manifest.files.length, modules: inspected.size, listing: listing.length}};
  },
};

async function refusalBody(variant, scenario) {
  const view = baseFor(scenario.mutation ?? 'none');
  const detail = {mutation: scenario.mutation ?? 'none'};
  let pass = true;
  if (scenario.loader) {
    const baseUrl = scenario.id === 'base-url-without-trailing-slash-refused' ? view.slice(0, -1) : view;
    detail.loader_code = await refusal(() => load(variant, view, {baseUrl}));
    pass &&= detail.loader_code === scenario.loader;
  }
  if (scenario.verify) {
    detail.verify_code = await refusal(() => verify(variant, view));
    pass &&= detail.verify_code === scenario.verify;
  }
  return {pass, detail: {...detail, expected: {loader: scenario.loader, verify: scenario.verify}}};
}

// The canary: a deliberately import.meta.url-adjacent resolution, the thing the loader must never do. Bundled and
// relocated, import.meta.url is the bundle's URL, and the bundle is not next to khan.web.json.
const ADJACENT = 'khan.web.json';
const adjacentTo = anchor => new URL(ADJACENT, anchor);
async function fetchAdjacent(anchor) {
  const url = adjacentTo(anchor);
  try {
    const response = await fetch(url, {cache: 'no-store'});
    let manifest;
    if (response.ok) { try { manifest = await response.json(); } catch { manifest = undefined; } }
    return {url: url.pathname, status: response.status, found_manifest: manifest?.schema_version !== undefined && manifest?.package !== undefined};
  } catch (error) { return {url: url.href, status: 'network-error', error: `${error?.name}: ${error?.message}`, found_manifest: false}; }
}
const canaries = {
  async 'canary-import-meta-url-adjacency-fails-after-relocation'() {
    const outcome = await fetchAdjacent(import.meta.url);
    return {pass: outcome.found_manifest === false && outcome.status !== 200, detail: {...outcome, anchor: 'import.meta.url (the bundle)'}};
  },
  async 'canary-control-adjacent-layout-resolves'() {
    // Same code path, anchored next to the relocated dist as if the bundle had been placed there: it must succeed, which
    // proves the canary can tell a working adjacency from a broken one.
    const outcome = await fetchAdjacent(new URL('bundle.mjs', base));
    return {pass: outcome.found_manifest === true && outcome.status === 200, detail: {...outcome, anchor: 'a URL inside the relocated dist'}};
  },
};

async function record(variant, id, fn) {
  await mark(`${variant}/${id}`);
  try {
    const {pass, detail} = await fn();
    results.push({id, variant, status: pass ? 'passed' : 'failed', detail});
  } catch (error) {
    results.push({id, variant, status: 'failed', detail: `exception ${error?.name}: ${error?.message}`});
  }
}

try {
  for (const variant of ['bundled', 'external']) {
    for (const scenario of VARIANT_SCENARIOS) await record(variant, scenario.id, () => (bodies[scenario.id] ? bodies[scenario.id](variant) : refusalBody(variant, scenario)));
  }
  for (const scenario of BUNDLE_SCENARIOS) await record('bundle', scenario.id, canaries[scenario.id]);
  parent.postMessage({type: 'khan-bundler-report', bundler, ok: true, page: {crossOriginIsolated: globalThis.crossOriginIsolated, bundle: new URL(import.meta.url).pathname}, results}, location.origin);
} catch (error) {
  parent.postMessage({type: 'khan-bundler-report', bundler, ok: false, error: String(error?.stack ?? error)}, location.origin);
}
