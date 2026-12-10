// Optional public-distribution storage. Importing this module never fetches or registers a worker.
const HEX = /^[a-f0-9]{64}$/;
const ID = /^[A-Za-z0-9_-]{1,64}$/;
const MAX_MANIFEST = 262144;
const MAX_ASSET = 32 * 1024 * 1024;
const MAX_RELEASE = 64 * 1024 * 1024;
const MEDIA = new Set(['text/html', 'text/css', 'text/javascript', 'application/javascript', 'application/wasm', 'application/json', 'application/octet-stream', 'text/plain']);

export class OfflineCacheError extends Error {
  constructor(code, message) { super(message); this.name = 'OfflineCacheError'; this.code = code; }
}
function requireValue(condition, message, code = 'OFFLINE_SCHEMA') {
  if (!condition) throw new OfflineCacheError(code, message);
}
function fields(value, names) {
  requireValue(value && typeof value === 'object' && !Array.isArray(value), 'expected object');
  requireValue(Object.keys(value).length === names.length && names.every(name => Object.hasOwn(value, name)), 'unexpected or missing fields');
}
function json(text, limit) {
  requireValue(typeof text === 'string' && text.length <= limit && new TextEncoder().encode(text).length <= limit, 'JSON byte budget exceeded');
  return JSON.parse(text);
}
export async function offlineDigest(bytes) {
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');
}
export function validateOfflineApproval(text) {
  const approval = json(text, 4096);
  fields(approval, ['schema_version', 'audience', 'offline_distribution', 'access_protected', 'confidential', 'release_id', 'manifest_sha256']);
  requireValue(approval.schema_version === 1 && approval.audience === 'public' && approval.offline_distribution === true && approval.access_protected === false && approval.confidential === false, 'public offline deployment approval required; private or Access-protected deployment denied', 'OFFLINE_POLICY');
  requireValue(typeof approval.release_id === 'string' && ID.test(approval.release_id) && typeof approval.manifest_sha256 === 'string' && HEX.test(approval.manifest_sha256), 'invalid approval identity');
  return approval;
}
export async function validateOfflineRelease(manifestText, approvalText, {origin, basePath}) {
  const approval = validateOfflineApproval(approvalText);
  requireValue(typeof basePath === 'string' && /^\/(?:[A-Za-z0-9_-]+\/)*$/.test(basePath), 'invalid deployment scope');
  const manifest = json(manifestText, MAX_MANIFEST);
  requireValue(await offlineDigest(new TextEncoder().encode(manifestText)) === approval.manifest_sha256, 'manifest digest mismatch', 'OFFLINE_DIGEST');
  fields(manifest, ['schema_version', 'kind', 'release_id', 'base_path', 'entrypoint', 'assets']);
  requireValue(manifest.schema_version === 1 && manifest.kind === 'khan-offline-release' && manifest.release_id === approval.release_id, 'invalid release identity');
  requireValue(manifest.base_path === `${basePath}releases/${manifest.release_id}/`, 'release must have a disjoint deployment-relative base path');
  requireValue(Array.isArray(manifest.assets) && manifest.assets.length > 0 && manifest.assets.length <= 128, 'invalid asset count');
  let total = 0;
  const urls = new Map();
  for (const asset of manifest.assets) {
    fields(asset, ['path', 'sha256', 'size', 'media_type']);
    requireValue(typeof asset.path === 'string' && asset.path.length <= 256 && asset.path.split('/').every(segment => /^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(segment) && segment !== '.' && segment !== '..'), 'unsafe asset path');
    // khan.web.json is the one runtime file of a web-dist whose name is intentionally not content-hashed. The exemption is by exact
    // name inside a directory and only as application/json; its digest is pinned by this manifest and the approval document anyway.
    const segments = asset.path.split('/');
    const pinnedWebManifest = segments.length > 1 && segments.at(-1) === 'khan.web.json' && asset.media_type === 'application/json';
    requireValue(HEX.test(asset.sha256) && (pinnedWebManifest || segments.at(-1).includes(`.${asset.sha256.slice(0, 12)}.`)), 'asset path must contain its content hash');
    requireValue(Number.isSafeInteger(asset.size) && asset.size > 0 && asset.size <= MAX_ASSET && MEDIA.has(asset.media_type), 'invalid asset size or media type');
    total += asset.size;
    requireValue(total <= MAX_RELEASE, 'release byte budget exceeded');
    const url = new URL(manifest.base_path + asset.path, origin).href;
    requireValue(!urls.has(url), 'duplicate asset path');
    urls.set(url, asset);
  }
  const entry = urls.get(new URL(manifest.base_path + manifest.entrypoint, origin).href);
  requireValue(entry && entry.path === manifest.entrypoint && entry.media_type === 'text/html', 'entrypoint must be an exact listed HTML asset');
  return {manifest, approval, manifestText, approvalText, urls, total};
}

// Headers are an explicit deployment assertion, not proof that an invisible access gateway is absent.
export function requirePublicOfflineResponse(response, expectedUrl) {
  requireValue(response.status === 200 && !response.redirected && ['basic', 'default'].includes(response.type) && (!response.url || response.url === expectedUrl), 'redirect, opaque, authentication or failed response denied', 'OFFLINE_RESPONSE');
  requireValue(response.headers.get('x-khan-distribution') === 'public' && response.headers.get('x-khan-offline') === 'approved', 'public offline response policy missing', 'OFFLINE_POLICY');
  for (const [name] of response.headers) {
    requireValue(!name.startsWith('cf-access-') && !['www-authenticate', 'proxy-authenticate', 'set-cookie', 'x-khan-access-protected'].includes(name), 'Access or authentication response denied', 'OFFLINE_POLICY');
  }
}
function recordCleanupFailure(error, failure) {
  if (!error.cleanupErrors) error.cleanupErrors = [];
  error.cleanupErrors.push(failure);
}
function cancelOfflineReader(reader, error) {
  // A tee branch's cancel promise can wait for its unread sibling forever.
  // Initiate cancellation, observe rejection, and preserve it on the surfaced error.
  try { Promise.resolve(reader.cancel(error)).then(undefined, failure => recordCleanupFailure(error, failure)); }
  catch (failure) { recordCleanupFailure(error, failure); }
}
function releaseOfflineReader(reader, originalError) {
  try { reader.releaseLock(); }
  catch (failure) {
    if (originalError) recordCleanupFailure(originalError, failure);
    else throw failure;
  }
}
function abortableOffline(promise, signal) {
  return new Promise((resolve, reject) => {
    const aborted = () => reject(signal.reason);
    signal.addEventListener('abort', aborted, {once: true});
    if (signal.aborted) aborted();
    Promise.resolve(promise).then(
      value => { signal.removeEventListener('abort', aborted); resolve(value); },
      error => { signal.removeEventListener('abort', aborted); reject(error); },
    );
  });
}
async function offlineDeadline(operation, timeoutMs, outerSignal) {
  const controller = new AbortController();
  const forwardAbort = () => controller.abort(outerSignal.reason);
  if (outerSignal) {
    outerSignal.addEventListener('abort', forwardAbort, {once: true});
    if (outerSignal.aborted) forwardAbort();
  }
  const timer = setTimeout(() => controller.abort(new OfflineCacheError('OFFLINE_TIMEOUT', 'offline fetch/body deadline exceeded; no retry was made')), timeoutMs);
  try { return await abortableOffline(Promise.resolve().then(() => operation(controller.signal)), controller.signal); }
  finally { clearTimeout(timer); outerSignal?.removeEventListener('abort', forwardAbort); }
}
function remainingOfflineBudget(deadline, maximum = 15000) {
  const remaining = Math.min(maximum, deadline - performance.now());
  requireValue(remaining > 0, 'offline staging deadline exceeded; no retry was made', 'OFFLINE_TIMEOUT');
  return remaining;
}
export async function readOfflineBody(response, maximum, {signal, timeoutMs = 15000} = {}) {
  requireValue(Number.isFinite(timeoutMs) && timeoutMs > 0 && timeoutMs <= 15000, 'invalid body deadline');
  requireValue(response.body, 'missing response body', 'OFFLINE_RESPONSE');
  return offlineDeadline(async bodySignal => {
    const reader = response.body.getReader();
    const bytes = new Uint8Array(maximum);
    let length = 0;
    let failure;
    try {
      bodySignal.throwIfAborted();
      const declared = response.headers.get('content-length');
      requireValue(declared === null || /^\d+$/.test(declared) && Number(declared) <= maximum, 'response byte budget exceeded', 'OFFLINE_SIZE');
      for (;;) {
        const {done, value} = await abortableOffline(reader.read(), bodySignal);
        if (done) break;
        requireValue(value.byteLength <= maximum - length, 'response byte budget exceeded', 'OFFLINE_SIZE');
        bytes.set(value, length); length += value.byteLength;
      }
      return bytes.subarray(0, length);
    } catch (error) {
      failure = error;
      cancelOfflineReader(reader, error);
      throw error;
    } finally { releaseOfflineReader(reader, failure); }
  }, timeoutMs, signal);
}
async function verifyAsset(response, url, asset, bodyOptions) {
  try {
    requirePublicOfflineResponse(response, url);
    requireValue(response.headers.get('content-type')?.split(';')[0].trim().toLowerCase() === asset.media_type, 'asset MIME mismatch', 'OFFLINE_RESPONSE');
    const bytes = await readOfflineBody(response, asset.size, bodyOptions);
    requireValue(bytes.length === asset.size, 'asset size mismatch', 'OFFLINE_SIZE');
    requireValue(await offlineDigest(bytes) === asset.sha256, 'asset digest mismatch', 'OFFLINE_DIGEST');
    return new Response(bytes, {headers: response.headers});
  } catch (error) {
    if (response.body && !response.bodyUsed && !response.body.locked) {
      const reader = response.body.getReader();
      cancelOfflineReader(reader, error); releaseOfflineReader(reader, error);
    }
    throw error;
  }
}

export class OfflineReleaseCache {
  constructor({origin, basePath, namespace, storage = globalThis.caches, fetcher = globalThis.fetch.bind(globalThis), maxReleases = 2, liveClientUrls = async () => [], requestTimeoutMs = 15000, stageTimeoutMs = 45000, locks = globalThis.navigator?.locks}) {
    const url = new URL(origin);
    requireValue(url.origin === origin && (url.protocol === 'https:' || url.protocol === 'http:' && ['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname)), 'secure same-origin deployment required');
    requireValue(typeof basePath === 'string' && /^\/(?:[A-Za-z0-9_-]+\/)*$/.test(basePath) && typeof namespace === 'string' && ID.test(namespace), 'invalid deployment scope or namespace');
    requireValue(Number.isSafeInteger(maxReleases) && maxReleases >= 2 && maxReleases <= 4, 'retention must be between two and four releases');
    requireValue(Number.isFinite(requestTimeoutMs) && requestTimeoutMs > 0 && requestTimeoutMs <= 15000 && Number.isFinite(stageTimeoutMs) && stageTimeoutMs > 0 && stageTimeoutMs <= 45000, 'invalid fetch/staging deadline');
    this.requestTimeoutMs = requestTimeoutMs; this.stageTimeoutMs = stageTimeoutMs;
    this.options = {origin, basePath}; this.storage = storage; this.fetcher = fetcher;
    // Web Locks serialize every writer of this deployment across tabs, in-page instances and the service worker; where the API is absent
    // the re-read check before the pointer write is the only (best-effort) defence against a concurrent publisher.
    this.locks = locks && typeof locks.request === 'function' ? locks : null;
    this.maxReleases = maxReleases; this.liveClientUrls = liveClientUrls;
    this.prefix = `khan-offline-v1:${origin}${basePath}:${namespace}:`;
    this.stateUrl = `${origin}${basePath}__khan_offline_state__`;
    this.markerUrl = `${origin}${basePath}__khan_offline_complete__`;
    this.queue = Promise.resolve();
  }
  exclusive(operation) {
    const run = this.locks ? () => this.locks.request(`${this.prefix}writer`, {mode: 'exclusive'}, operation) : operation;
    const result = this.queue.then(run);
    this.queue = result.then(() => undefined, () => undefined);
    return result;
  }
  cacheName(digest) { return this.prefix + digest; }
  async state() {
    const cache = await this.storage.open(this.prefix + 'state');
    const response = await cache.match(this.stateUrl);
    if (!response) return {active: null, releases: []};
    const state = json(new TextDecoder('utf-8', {fatal: true}).decode(await readOfflineBody(response, 4096)), 4096);
    fields(state, ['active', 'releases']);
    requireValue(Array.isArray(state.releases) && state.releases.length <= this.maxReleases, 'invalid retained state');
    const ids = new Set();
    for (const item of state.releases) {
      fields(item, ['release_id', 'digest']);
      requireValue(ID.test(item.release_id) && HEX.test(item.digest) && !ids.has(item.release_id), 'invalid retained identity'); ids.add(item.release_id);
    }
    requireValue(state.active === null && state.releases.length === 0 || ids.has(state.active), 'invalid active release');
    return state;
  }
  async saveState(state) {
    const cache = await this.storage.open(this.prefix + 'state');
    await cache.put(this.stateUrl, new Response(JSON.stringify(state), {headers: {'content-type': 'application/json'}}));
  }
  async complete(item, verifyAll = false, deadline = Infinity) {
    const cache = await this.storage.open(this.cacheName(item.digest));
    const response = await cache.match(this.markerUrl);
    requireValue(response, 'release has no complete staging marker', 'OFFLINE_INCOMPLETE');
    const marker = json(new TextDecoder('utf-8', {fatal: true}).decode(await readOfflineBody(response, MAX_MANIFEST + 8192, {timeoutMs: remainingOfflineBudget(deadline)})), MAX_MANIFEST + 8192);
    fields(marker, ['manifestText', 'approvalText']);
    const release = await validateOfflineRelease(marker.manifestText, marker.approvalText, this.options);
    requireValue(release.approval.manifest_sha256 === item.digest && release.manifest.release_id === item.release_id, 'marker identity mismatch', 'OFFLINE_DIGEST');
    // Presence is always checked; rollback additionally rehashes every byte.
    for (const [url, asset] of release.urls) {
      const stored = await cache.match(url);
      requireValue(stored, 'complete release is missing an asset', 'OFFLINE_INCOMPLETE');
      if (verifyAll) await verifyAsset(stored, url, asset, {timeoutMs: remainingOfflineBudget(deadline)});
    }
    return {cache, release};
  }
  async stage(manifestText, approvalText) {
    return this.exclusive(async () => {
      requireValue(typeof manifestText === 'string' && manifestText.length <= MAX_MANIFEST, 'manifest byte budget exceeded');
      const deadline = performance.now() + this.stageTimeoutMs;
      const release = await validateOfflineRelease(manifestText, approvalText, this.options);
      const state = await this.state();
      const digest = release.approval.manifest_sha256;
      const existing = state.releases.find(item => item.release_id === release.manifest.release_id);
      requireValue(!existing || existing.digest === digest, 'release identity cannot be reused for changed assets');
      if (existing) {
        try { await this.complete(existing, true, deadline); return this.status(); }
        catch (error) {
          // A retained release whose bytes were evicted or damaged is repaired by staging it again from the network under the same
          // verified identity; any other failure (timeout, policy) is not a repair case.
          if (!['OFFLINE_INCOMPLETE', 'OFFLINE_DIGEST', 'OFFLINE_SIZE'].includes(error.code)) throw error;
        }
      }
      const keep = new Set(state.releases.map(item => this.cacheName(item.digest)));
      for (const name of await this.storage.keys()) {
        if (name.startsWith(this.prefix) && name !== this.prefix + 'state' && !keep.has(name)) await this.storage.delete(name);
      }
      const name = this.cacheName(digest);
      const cache = await this.storage.open(name);
      let published = false;
      try {
        for (const [url, asset] of release.urls) {
          const verified = await offlineDeadline(async signal => {
            const response = await this.fetcher(url, {credentials: 'omit', redirect: 'error', cache: 'no-store', signal});
            if (signal.aborted) {
              const reader = response.body?.getReader();
              if (reader) { cancelOfflineReader(reader, signal.reason); releaseOfflineReader(reader, signal.reason); }
              throw signal.reason;
            }
            return verifyAsset(response, url, asset, {signal});
          }, remainingOfflineBudget(deadline, this.requestTimeoutMs));
          await cache.put(url, verified);
        }
        await cache.put(this.markerUrl, new Response(JSON.stringify({manifestText, approvalText})));
        const item = {release_id: release.manifest.release_id, digest};
        await this.complete(item, true, deadline);
        const retained = [item, ...state.releases.filter(other => other.release_id !== item.release_id)];
        const evicted = retained.splice(this.maxReleases);
        const clients = await this.liveClientUrls();
        for (const old of evicted) {
          const path = `${this.options.origin}${this.options.basePath}releases/${old.release_id}/`;
          requireValue(!clients.some(url => url.startsWith(path)), 'retention limit reached by an existing client; close that release before updating', 'OFFLINE_BUSY');
        }
        remainingOfflineBudget(deadline);
        // CacheStorage has no atomic compare-and-set. Re-reading immediately before the single pointer
        // write fails closed if another instance published or reclaimed bytes while this update staged.
        const current = await this.state();
        requireValue(current.active === state.active && JSON.stringify(current.releases) === JSON.stringify(state.releases), 'retained release state changed during staging; no release was published and no retry was made', 'OFFLINE_CONFLICT');
        await this.complete(item, false, deadline);
        await this.saveState({active: item.release_id, releases: retained});
        published = true;
        for (const old of evicted) await this.storage.delete(this.cacheName(old.digest));
      } catch (error) {
        if (!published) {
          try {
            // A concurrent publisher may own this digest; deleting its cache would break the active release.
            if (!(await this.state()).releases.some(retainedItem => retainedItem.digest === digest)) await this.storage.delete(name);
          } catch (cleanupError) { recordCleanupFailure(error, cleanupError); }
        }
        throw error;
      }
      return this.status();
    });
  }
  async rollback(releaseId) {
    return this.exclusive(async () => {
      const state = await this.state();
      const item = state.releases.find(item => item.release_id === releaseId);
      requireValue(item, 'rollback release is not retained', 'OFFLINE_INCOMPLETE');
      await this.complete(item, true);
      await this.saveState({active: releaseId, releases: [item, ...state.releases.filter(other => other !== item)]});
      return this.status();
    });
  }
  async status() {
    const state = await this.state();
    if (state.active === null) return {...state, entrypoint: null};
    const {release} = await this.complete(state.releases.find(item => item.release_id === state.active));
    return {...state, entrypoint: release.manifest.base_path + release.manifest.entrypoint};
  }
  async respond(request, clientUrl = '') {
    const url = new URL(request.url);
    const root = `${this.options.origin}${this.options.basePath}releases/`;
    if (!url.href.startsWith(root)) return null;
    requireValue(request.method === 'GET' && !url.search && !url.hash && !request.headers.has('range') && !request.headers.has('authorization'), 'unsupported release request', 'OFFLINE_REQUEST');
    const releaseId = url.pathname.slice((this.options.basePath + 'releases/').length).split('/')[0];
    const state = await this.state();
    const item = state.releases.find(item => item.release_id === releaseId);
    requireValue(item, 'requested release is not complete or retained', 'OFFLINE_INCOMPLETE');
    const {cache, release} = await this.complete(item);
    if (request.mode === 'navigate') {
      requireValue(url.href === this.options.origin + release.manifest.base_path + release.manifest.entrypoint, 'only the release entrypoint is navigable', 'OFFLINE_REQUEST');
    } else {
      requireValue(clientUrl.startsWith(this.options.origin + release.manifest.base_path), 'cross-release or unbound client fetch denied', 'OFFLINE_MIXED');
    }
    const asset = release.urls.get(url.href);
    requireValue(asset, 'unlisted release asset denied', 'OFFLINE_REQUEST');
    return verifyAsset(await cache.match(url.href), url.href, asset);
  }
}
