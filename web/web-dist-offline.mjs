import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';

/**
 * Turns a built web-dist (`khan.web.json` plus the files it lists) into an offline release for offline-cache.mjs:
 * a `khan-offline-release` manifest plus a public approval document pinning that manifest's SHA-256. The release
 * holds every dist file (khan.web.json included, which is the one runtime file whose name is not content-hashed), a
 * small entry HTML page and a boot module (both content-hashed). The boot module loads the app through the dist's own
 * loader with an explicit `baseUrl` inside the release; nothing resolves through import.meta.url adjacency.
 * Node-only: it reads a dist directory and never touches the network or any browser API.
 */
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const MANIFEST_NAME = 'khan.web.json';
const textBytes = text => Buffer.from(text, 'utf8');

/** One release id per build: two builds never share an id. */
export function offlineReleaseId(buildId) {
  if (!/^[a-f0-9]{64}$/.test(buildId)) throw new Error('build_id must be a 64-hex digest');
  return `r-${buildId.slice(0, 12)}`;
}

/** Read and cross-check a dist directory: every listed file must exist with the listed size and digest. */
export function readDist(directory) {
  const manifestBytes = readFileSync(join(directory, MANIFEST_NAME));
  const manifest = JSON.parse(manifestBytes.toString('utf8'));
  const files = new Map([[MANIFEST_NAME, {bytes: manifestBytes, mediaType: 'application/json'}]]);
  for (const entry of manifest.files) {
    const bytes = readFileSync(join(directory, entry.path));
    if (bytes.length !== entry.size || sha256(bytes) !== entry.sha256) throw new Error(`dist file ${entry.path} does not match khan.web.json`);
    files.set(entry.path, {bytes, mediaType: entry.media_type});
  }
  const byRole = role => manifest.files.filter(entry => entry.role === role);
  const webManifest = byRole('module').find(entry => /^js\/web-manifest\.[a-f0-9]{12}\.mjs$/.test(entry.path));
  const wasmByFeature = Object.fromEntries(manifest.features.entries.map(entry => [entry.feature_set, entry.module]));
  return {
    manifest, files, manifestBytes, manifestSha256: sha256(manifestBytes), buildId: manifest.build.build_id,
    loaderPath: manifest.package.loader, webManifestPath: webManifest?.path, wasmByFeature,
  };
}

function bootModule({basePath, releaseId, distDirectory, dist, call, verifyAll}) {
  return `// Boot module of an offline web-dist release: loads the app through the dist's own loader with an explicit baseUrl.
const RELEASE = ${JSON.stringify(releaseId)};
const BASE_PATH = ${JSON.stringify(basePath)};
const DIST_DIRECTORY = ${JSON.stringify(distDirectory)};
const LOADER = ${JSON.stringify(`./${distDirectory}/${dist.loaderPath}`)};
const WEB_MANIFEST = ${JSON.stringify(dist.webManifestPath ? `./${distDirectory}/${dist.webManifestPath}` : null)};
const CALL = ${JSON.stringify(call)};
const VERIFY_ALL = ${JSON.stringify(Boolean(verifyAll))};
const baseUrlOf = release => new URL(\`\${BASE_PATH}releases/\${release}/\${DIST_DIRECTORY}/\`, location.origin).href;
const describe = error => ({code: error?.code ?? null, name: error?.name ?? 'Error', message: String(error?.message ?? error).slice(0, 300)});
const reply = (target, message) => target.postMessage({source: 'khan-offline-boot', release: RELEASE, ...message}, location.origin);

async function load(baseUrl) {
  const requested = [];
  const loggingFetch = (url, init) => { requested.push(new URL(url).pathname); return fetch(url, init); };
  const {loadWebPackage} = await import(LOADER);
  let output = '';
  const loaded = await loadWebPackage({baseUrl, fetch: loggingFetch, output: chunk => { output += chunk; }});
  return {loaded, requested};
}
const execute = async baseUrl => {
  const {loaded, requested} = await load(baseUrl);
  const value = String(loaded.instance.call(CALL.name, CALL.args.map(BigInt)));
  return {value, build_id: loaded.package.build_id, feature_set: loaded.selection.feature_set, requested};
};
// Whole-dist verification (V001/V002/V004/V010) through the dist's own web-manifest module; offline it reads cache only.
async function verifyWholeDist(baseUrl) {
  const {validateWebManifest, verifyWebAssets} = await import(WEB_MANIFEST);
  const read = async path => {
    const response = await fetch(new URL(path, baseUrl), {credentials: 'omit', redirect: 'error'});
    if (!response.ok) throw Object.assign(new Error(path + ' responded ' + response.status), {code: 'V011'});
    return new Uint8Array(await response.arrayBuffer());
  };
  const manifest = validateWebManifest(JSON.parse(new TextDecoder().decode(await read('${MANIFEST_NAME}'))));
  await verifyWebAssets(manifest, read);
  return {verified_files: manifest._files.size};
}

async function autorun() {
  const baseUrl = baseUrlOf(RELEASE);
  try {
    if (VERIFY_ALL) {
      // Integrity-first boot: the loader outcome and the whole-dist verification are both reported; the entry point is
      // called only when both admit the release.
      const outcome = {};
      let loaded;
      try { loaded = await load(baseUrl); outcome.loader = {admitted: true, build_id: loaded.loaded.package.build_id, feature_set: loaded.loaded.selection.feature_set}; }
      catch (error) { outcome.loader = {admitted: false, error: describe(error)}; }
      try { outcome.verify = {admitted: true, ...(await verifyWholeDist(baseUrl))}; }
      catch (error) { outcome.verify = {admitted: false, error: describe(error)}; }
      if (!(outcome.loader.admitted && outcome.verify.admitted)) { document.querySelector('#result').textContent = 'refused'; reply(window.parent, {type: 'result', ok: false, executed: false, ...outcome}); return; }
      const value = String(loaded.loaded.instance.call(CALL.name, CALL.args.map(BigInt)));
      document.querySelector('#result').textContent = value;
      document.body.dataset.release = outcome.loader.build_id;
      reply(window.parent, {type: 'result', ok: true, executed: true, value, build_id: outcome.loader.build_id, feature_set: outcome.loader.feature_set, requested: loaded.requested, ...outcome});
      return;
    }
    const result = await execute(baseUrl);
    document.querySelector('#result').textContent = result.value;
    document.body.dataset.release = result.build_id;
    reply(window.parent, {type: 'result', ok: true, executed: true, ...result});
  } catch (error) {
    document.querySelector('#result').textContent = 'refused';
    reply(window.parent, {type: 'result', ok: false, executed: false, error: describe(error)});
  }
}

// Commands from the same-origin control page: a fresh lazy load on any release base, or a plain fetch of any URL.
window.addEventListener('message', async event => {
  if (event.origin !== location.origin || event.source !== window.parent || event.data?.source !== 'khan-offline-control') return;
  const {id, cmd} = event.data;
  try {
    let result;
    if (cmd === 'load') result = await execute(baseUrlOf(event.data.release));
    else if (cmd === 'fetch') {
      const response = await fetch(event.data.url, {credentials: 'omit', redirect: 'error', cache: 'no-store'});
      result = {status: response.status, text: (await response.text()).slice(0, 200)};
    } else throw new Error('unknown command ' + cmd);
    reply(event.source, {type: 'reply', id, ok: true, result});
  } catch (error) { reply(event.source, {type: 'reply', id, ok: false, error: describe(error)}); }
});
autorun();
`;
}

const entryPage = (releaseId, bootPath) => `<!doctype html><html lang="en"><meta charset="utf-8"><title>Khan offline web-dist ${releaseId}</title><body><h1>Offline web-dist</h1><output id="result">Loading</output><script type="module" src="${bootPath}"></script></body></html>`;

function hashedName(stem, bytes, extension) { return `${stem}.${sha256(bytes).slice(0, 12)}.${extension}`; }

/**
 * Build the offline release of one dist. `files` maps offline-release-relative paths to bytes; `dist.files` is mapped under
 * `<distDirectory>/`. `overrides.distFiles` may replace dist file contents by path (used only to build mixed fixtures).
 * The offline manifest always records the digests of the bytes actually supplied, so any inconsistency between a path's
 * embedded hash and its bytes is visible to validateOfflineRelease.
 */
export function buildOfflineRelease(dist, {basePath = '/offline/', releaseId = offlineReleaseId(dist.buildId), call, verifyAll = false, distDirectory = 'dist', distFiles = dist.files, loaderPath = dist.loaderPath, webManifestPath = dist.webManifestPath} = {}) {
  if (!call || typeof call.name !== 'string' || !Array.isArray(call.args)) throw new Error('call {name, args} is required');
  const view = {...dist, loaderPath, webManifestPath};
  const files = new Map();
  for (const [path, file] of distFiles) files.set(`${distDirectory}/${path}`, file);
  const boot = textBytes(bootModule({basePath, releaseId, distDirectory, dist: view, call, verifyAll}));
  const bootPath = hashedName('app', boot, 'mjs');
  files.set(bootPath, {bytes: boot, mediaType: 'text/javascript'});
  const page = textBytes(entryPage(releaseId, bootPath));
  const entry = hashedName('index', page, 'html');
  files.set(entry, {bytes: page, mediaType: 'text/html'});
  const assets = [...files.keys()].sort().map(path => {
    const {bytes, mediaType} = files.get(path);
    return {path, sha256: sha256(bytes), size: bytes.length, media_type: mediaType};
  });
  const manifest = {schema_version: 1, kind: 'khan-offline-release', release_id: releaseId, base_path: `${basePath}releases/${releaseId}/`, entrypoint: entry, assets};
  const manifestText = JSON.stringify(manifest);
  const approvalText = JSON.stringify({schema_version: 1, audience: 'public', offline_distribution: true, access_protected: false, confidential: false, release_id: releaseId, manifest_sha256: sha256(textBytes(manifestText))});
  return {releaseId, manifest, manifestText, approvalText, files, buildId: dist.buildId, call, entry, bootPath, basePath, distDirectory, offlineManifestSha256: sha256(textBytes(manifestText))};
}

function swapStrings(value, replacements) {
  if (typeof value === 'string') return replacements.has(value) ? replacements.get(value) : value;
  if (Array.isArray(value)) return value.map(item => swapStrings(item, replacements));
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, swapStrings(item, replacements)]));
  return value;
}

/**
 * Mixed-version fixtures. `base` supplies khan.web.json (the claimed build), `donor` supplies the Wasm bytes:
 *  - `manifest-over-foreign-files`: base's khan.web.json bytes with every other file from the donor at the donor's paths.
 *    base's manifest lists base's Wasm paths, which the release does not contain.
 *  - `wasm-bytes-under-base-paths`: base's complete dist, except donor Wasm bytes served under base's Wasm paths. The path no
 *    longer contains the digest of its bytes, so offline-cache validation must refuse it before any request.
 *  - `prefix-forged-digest`: base's manifest rewritten to name the donor's Wasm files, with each digest keeping the donor's first
 *    12 hex characters (all that the name rule checks) but base's remaining ones. The offline layer admits it (path and bytes
 *    are consistent); only the loader's full digest check can refuse it.
 *  - `self-consistent-rewrite`: base's manifest rewritten to name the donor's Wasm files with their true digests (a coherent
 *    new dist that keeps base's build_id); only build_id verification over the listed files can refuse it.
 */
export function hybridDist(base, donor, kind) {
  const files = new Map();
  if (kind === 'manifest-over-foreign-files') {
    for (const [path, file] of donor.files) if (path !== MANIFEST_NAME) files.set(path, file);
    files.set(MANIFEST_NAME, base.files.get(MANIFEST_NAME));
    return {...donor, files, manifest: base.manifest, manifestBytes: base.manifestBytes, manifestSha256: base.manifestSha256, buildId: base.buildId, loaderPath: base.loaderPath, webManifestPath: base.webManifestPath};
  }
  const wasmPairs = Object.entries(base.wasmByFeature).map(([feature, basePath]) => ({feature, basePath, donorPath: donor.wasmByFeature[feature]}));
  for (const [path, file] of base.files) files.set(path, file);
  if (kind === 'wasm-bytes-under-base-paths') {
    for (const pair of wasmPairs) files.set(pair.basePath, donor.files.get(pair.donorPath));
    return {...base, files};
  }
  if (kind !== 'prefix-forged-digest' && kind !== 'self-consistent-rewrite') throw new Error(`unknown hybrid kind ${kind}`);
  const replacements = new Map();
  for (const {basePath, donorPath} of wasmPairs) {
    const baseEntry = base.manifest.files.find(entry => entry.path === basePath);
    const donorEntry = donor.manifest.files.find(entry => entry.path === donorPath);
    if (baseEntry.size !== donorEntry.size) throw new Error('hybrid fixtures need equal Wasm sizes so the size check is not what refuses');
    const forged = kind === 'self-consistent-rewrite' ? donorEntry.sha256 : donorEntry.sha256.slice(0, 12) + baseEntry.sha256.slice(12);
    replacements.set(basePath, donorPath);
    replacements.set(basePath.split('/').at(-1), donorPath.split('/').at(-1));
    replacements.set(baseEntry.sha256, forged);
    files.delete(basePath);
    files.set(donorPath, donor.files.get(donorPath));
  }
  const rewritten = textBytes(`${JSON.stringify(swapStrings(base.manifest, replacements), null, 2)}\n`);
  files.set(MANIFEST_NAME, {bytes: rewritten, mediaType: 'application/json'});
  return {...base, files, manifest: JSON.parse(rewritten.toString('utf8')), manifestBytes: rewritten, manifestSha256: sha256(rewritten)};
}
