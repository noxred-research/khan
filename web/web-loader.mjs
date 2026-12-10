import {resolveAsset, validateWebManifest, verifyAsset, verifyModule, verifyShader, featureView, WEB_MANIFEST_NAME, WORLD_ENV_ABI, WebManifestError} from './web-manifest.mjs';
import {instantiateFeatureSet} from './wasm-features.mjs';
import {createTaskScheduler, createWorkerScheduler} from './worker-runtime.mjs';

/**
 * The loader entry of a web-dist (`js/loader.<sha256-12>.mjs`). It resolves every asset through `khan.web.json` and an
 * explicit `baseUrl`, never through import.meta.url adjacency, and verifies each asset's size and SHA-256 and
 * each Wasm module's byte-level feature inspection and memory ceiling before use. Only the selected module is fetched.
 * Integrity of the loader's own ES-module graph rests on the content-hashed names and on the manifest listing them;
 * the browser cannot hash-check an ES module before executing it.
 */
/**
 * Every asset is fetched with its listed media type as the expected `Content-Type` (the manifest itself as
 * `application/json`). A missing header or a different media type is refused before the bytes are used (V013): a
 * `.wasm` served as anything but `application/wasm` is a deployment error that streaming compilation and module
 * Workers already refuse, and the byte-based path must not be the one route that silently accepts it.
 */
const MANIFEST_MEDIA_TYPE = 'application/json';
async function fetchBytes(fetchImpl, url, mediaType) {
  const response = await fetchImpl(url, {credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer'});
  if (!response.ok) throw new WebManifestError('V011', `${url.pathname} responded ${response.status}`);
  const served = response.headers?.get?.('content-type')?.split(';')[0].trim().toLowerCase();
  if (served !== mediaType) throw new WebManifestError('V013', `${url.pathname} was served as ${served ?? 'no content-type'}, the manifest lists ${mediaType}`);
  return new Uint8Array(await response.arrayBuffer());
}

export async function loadWebPackage({baseUrl, fetch: fetchImpl = globalThis.fetch, output, maxOutputBytes, host = {}, profile = 'release'} = {}) {
  const manifestBytes = await fetchBytes(fetchImpl, resolveAsset(baseUrl, WEB_MANIFEST_NAME), MANIFEST_MEDIA_TYPE);
  let parsed;
  try { parsed = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(manifestBytes)); } catch (cause) { throw new WebManifestError('M001', `khan.web.json is not valid JSON: ${cause.message}`); }
  const manifest = validateWebManifest(parsed, {profile});
  if (manifest.package.world !== WORLD_ENV_ABI) throw new WebManifestError('M013', `loadWebPackage runs the ${WORLD_ENV_ABI} world; ${manifest.package.world} packages load through host-authorities.mjs`);
  const selectedBytes = new Map();
  const {instance, selection} = await instantiateFeatureSet(featureView(manifest), async featureSet => {
    const file = manifest._modules.get(featureSet).file;
    const bytes = await fetchBytes(fetchImpl, resolveAsset(baseUrl, file.path), file.media_type);
    await verifyAsset(file, bytes);
    verifyModule(manifest, file, bytes);
    selectedBytes.set(featureSet, bytes);
    return bytes;
  }, {output, maxOutputBytes, ...host});
  const selected = selection.feature_set;
  const abi = manifest._modules.get(selected).abi;
  return Object.freeze({
    selection, instance,
    package: Object.freeze({name: manifest.package.name, abi_version: manifest.package.abi_version, build_id: manifest.build.build_id, entry_points: manifest.package.entry_points.map(entry => entry.name)}),
    /** The manifest's `gpu` section: null for CPU-only packages. Shaders load lazily and only through the manifest. */
    gpu: manifest.gpu === null ? null : Object.freeze({
      shaders: Object.freeze(manifest.gpu.shaders.map(shader => Object.freeze({entry: shader.entry, workgroup_size: Object.freeze([...shader.workgroup_size]), bindings: shader.bindings, fallback_entry: shader.fallback_entry}))),
      /**
       * Fetch, verify and return the kernel package of one listed shader for `GpuRuntime`. Size, digest, the reflection
       * against the WGSL's semantic record and the manifest row are checked before anything reaches a device (V014).
       */
      async loadKernel(entry) {
        const shader = manifest.gpu.shaders.find(item => item.entry === entry);
        if (!shader) throw new WebManifestError('M022', `package lists no shader ${entry}`);
        const wgslFile = manifest._files.get(shader.wgsl), reflectionFile = manifest._files.get(shader.reflection);
        const wgsl = await fetchBytes(fetchImpl, resolveAsset(baseUrl, wgslFile.path), wgslFile.media_type);
        const reflection = await fetchBytes(fetchImpl, resolveAsset(baseUrl, reflectionFile.path), reflectionFile.media_type);
        return Object.freeze({entry, ...await verifyShader(manifest, shader, wgsl, reflection), fallback_entry: shader.fallback_entry});
      },
    }),
    /** The manifest-resolved URL of a listed Worker file. */
    workerUrl(name) {
      const worker = manifest.package.workers.find(item => item.name === name);
      if (!worker) throw new WebManifestError('M014', `package lists no worker ${name}`);
      return resolveAsset(baseUrl, worker.file);
    },
    /** Run one entry point of the selected module in a dedicated Worker through the manifest-resolved Worker file. */
    async runInWorker({name, args = [], output: workerOutput, platform = 'auto', timeoutMs = 5000, scriptUrlPolicy}) {
      const scheduler = createWorkerScheduler({platform, timeoutMs, workerUrl: this.workerUrl('scalar'), scriptUrlPolicy});
      try {
        return await scheduler.submit({manifest: abi, bytes: selectedBytes.get(selected), name, args, output: workerOutput}).result;
      } finally {
        await scheduler.dispose();
      }
    },
    /**
     * A structured-task scheduler (ADR-K025) over the selected module. It starts in the mode the manifest declares for the
     * task kind and falls back only along `scheduler.fallbacks` entries marked equivalent for that kind; otherwise a task
     * fails with the typed thread-required error (W010). `scheduler` is the manifest's validated declaration.
     */
    tasks({platform = 'auto', scriptUrlPolicy, ...options} = {}) {
      return createTaskScheduler({scheduler: manifest.scheduler, manifest: abi, bytes: selectedBytes.get(selected), workerUrl: this.workerUrl('scalar'), platform, scriptUrlPolicy, ...options});
    },
    /** The package's declared scheduler modes, fallbacks and isolation requirement. */
    scheduler: manifest.scheduler,
  });
}
