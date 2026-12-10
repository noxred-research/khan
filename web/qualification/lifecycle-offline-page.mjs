import {registerOfflineRelease} from './offline-client.mjs';
import {OfflineReleaseCache} from './offline-cache.mjs';

// In-page half of the offline quota / multi-tab / eviction qualification (run-lifecycle.mjs serves it as /offline/control.mjs and
// drives it through the debugger protocol of the engine). One instance of this page runs in every real browser tab; the service
// worker is shared by all of them, in-page OfflineReleaseCache instances are per tab. Nothing here reports by itself.
const SCOPE = '/offline/';
const NAMESPACE = 'khan-offline-lifecycle';
const MAX_RELEASES = 2;
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const describe = error => ({name: error?.name ?? 'Error', code: error?.code ?? null, message: String(error?.message ?? error).slice(0, 300), cleanup_errors: error?.cleanupErrors?.length ? error.cleanupErrors : undefined});
const attempt = async operation => { try { return {ok: true, result: await operation()}; } catch (error) { return {ok: false, error: describe(error)}; } };
let plan; let controller; let registrationInfo;
const frames = new Map();
const direct = new Map();
const loadPlan = async () => plan ??= await (await fetch('/offline/plan')).json();
const hex = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');

function waitMessage(frame, accept, timeoutMs) {
  return new Promise(resolve => {
    const done = value => { clearTimeout(timer); window.removeEventListener('message', listener); resolve(value); };
    const listener = event => { if (event.source === frame.contentWindow && event.origin === location.origin && accept(event.data)) done(event.data); };
    const timer = setTimeout(() => done({timeout: true}), timeoutMs);
    window.addEventListener('message', listener);
  });
}
let commandId = 0;

window.__q = {
  environment: () => ({user_agent: navigator.userAgent, secure_context: window.isSecureContext, service_worker_api: 'serviceWorker' in navigator, cache_storage_api: 'caches' in window,
    storage_estimate_api: typeof navigator.storage?.estimate === 'function', visibility: document.visibilityState}),
  async plan() { const loaded = await loadPlan(); return Object.fromEntries(Object.entries(loaded).map(([name, release]) => [name, {release_id: release.release_id, build_id: release.build_id, assets: release.asset_paths.length, expected: release.expected}])); },
  /** Register the shared service worker (public approval of release A); a second tab finds the existing registration. */
  async register() {
    const {A} = await loadPlan();
    return attempt(async () => {
      controller = await registerOfflineRelease({manifestText: A.manifestText, approvalText: A.approvalText, basePath: SCOPE, namespace: NAMESPACE, workerUrl: '/offline/offline-service-worker.mjs', maxReleases: MAX_RELEASES});
      const registration = await navigator.serviceWorker.getRegistration(SCOPE);
      for (let i = 0; i < 50 && !navigator.serviceWorker.controller; i++) await sleep(100);
      registrationInfo = {scope: new URL(registration.scope).pathname, state: registration.active?.state, page_controlled: Boolean(navigator.serviceWorker.controller)};
      return registrationInfo;
    });
  },
  /** Registration of a release whose approval says Access-protected / confidential must be refused before any request or registration. */
  async registerProtected() {
    const {A} = await loadPlan();
    const approval = JSON.stringify({...JSON.parse(A.approvalText), access_protected: true});
    const before = (await navigator.serviceWorker.getRegistrations()).length;
    const outcome = await attempt(() => registerOfflineRelease({manifestText: A.manifestText, approvalText: approval, basePath: SCOPE, namespace: 'khan-offline-protected', workerUrl: '/offline/offline-service-worker.mjs', maxReleases: MAX_RELEASES}));
    return {...outcome, registrations_before: before, registrations_after: (await navigator.serviceWorker.getRegistrations()).length};
  },
  async stage(name) { const release = (await loadPlan())[name]; return attempt(() => controller.stageRelease(release.manifestText, release.approvalText)); },
  status: () => attempt(() => controller.status()),
  rollback: async name => attempt(() => controller.rollback((plan)[name].release_id)),
  /** A per-tab in-page cache instance over the same CacheStorage, same prefix as the worker's: exercises cross-instance publication races. */
  async directStage(name, namespace = NAMESPACE) {
    const release = (await loadPlan())[name];
    let cache = direct.get(namespace);
    if (!cache) { cache = new OfflineReleaseCache({origin: location.origin, basePath: SCOPE, namespace, maxReleases: MAX_RELEASES, liveClientUrls: async () => [...frames.values()].map(frame => frame.src)}); direct.set(namespace, cache); }
    return attempt(() => cache.stage(release.manifestText, release.approvalText));
  },
  async directStatus(namespace = NAMESPACE) { const cache = direct.get(namespace); return cache ? attempt(() => cache.status()) : {ok: false, error: {message: 'no direct cache in this tab'}}; },
  async directRollbackActive(namespace) { const cache = direct.get(namespace); const state = await attempt(() => cache.status()); return state.ok && state.result.active ? attempt(() => cache.rollback(state.result.active)) : state; },
  /** Open the release entry in an iframe of this tab; resolves with the boot module's report (or a no-boot record). */
  async open(name, {graceMs = 6000} = {}) {
    const release = (await loadPlan())[name];
    frames.get(name)?.remove();
    const frame = document.createElement('iframe');
    document.querySelector('#frames').append(frame);
    frames.set(name, frame);
    const message = waitMessage(frame, data => data?.source === 'khan-offline-boot' && data.type === 'result', 30000);
    const refused = new Promise(resolve => frame.addEventListener('load', () => setTimeout(() => resolve({noBoot: true}), graceMs), {once: true}));
    frame.src = location.origin + release.entry_path;
    const outcome = await Promise.race([message, refused]);
    const doc = frame.contentDocument;
    return {booted: outcome.type === 'result' && outcome.ok === true && outcome.executed === true, boot_message: outcome.type === 'result', refused_by_boot: outcome.type === 'result' && outcome.ok !== true, ok: outcome.ok ?? false, value: outcome.value, build_id: outcome.build_id, requested: outcome.requested?.length, dom_result: doc?.querySelector('#result')?.textContent ?? null, dom_release: doc?.body?.dataset?.release ?? null,
      controlled: Boolean(frame.contentWindow?.navigator?.serviceWorker?.controller), refusal: outcome.noBoot ? (doc?.body?.textContent ?? '').slice(0, 160) : undefined};
  },
  /** A fresh lazy loadWebPackage inside an open release document (reads only through the service worker / cache). */
  async lazy(name, targetName = name) {
    const frame = frames.get(name); const target = (await loadPlan())[targetName];
    if (!frame) return {ok: false, error: {message: 'no frame for ' + name}};
    const id = ++commandId;
    const reply = waitMessage(frame, data => data?.source === 'khan-offline-boot' && data.type === 'reply' && data.id === id, 30000);
    frame.contentWindow.postMessage({source: 'khan-offline-control', id, cmd: 'load', release: target.release_id}, location.origin);
    const answer = await reply;
    return answer.timeout ? {ok: false, error: {message: 'no reply within 30 s'}} : {ok: answer.ok, value: answer.result?.value, build_id: answer.result?.build_id, error: answer.error};
  },
  closeFrame(name) { frames.get(name)?.remove(); return frames.delete(name); },
  frameState(name) { const frame = frames.get(name); const doc = frame?.contentDocument; return {present: Boolean(frame), dom_result: doc?.querySelector('#result')?.textContent ?? null, dom_release: doc?.body?.dataset?.release ?? null}; },
  /** Inventory of CacheStorage: every cache, its entries, and every header that must never appear in an offline cache. */
  async audit() {
    const forbidden = name => name.startsWith('cf-access-') || ['www-authenticate', 'proxy-authenticate', 'set-cookie', 'x-khan-access-protected'].includes(name);
    const caches_ = [];
    for (const name of await caches.keys()) {
      const cache = await caches.open(name);
      const requests = await cache.keys();
      const violations = [];
      for (const request of requests) {
        const response = await cache.match(request);
        for (const [header] of response.headers) if (forbidden(header)) violations.push({url: new URL(request.url).pathname, header});
      }
      caches_.push({name: name.replace(`khan-offline-v1:${location.origin}${SCOPE}:`, '<prefix>:'), entries: requests.length, forbidden_headers: violations});
    }
    const estimate = await navigator.storage?.estimate?.();
    return {caches: caches_, forbidden_header_count: caches_.reduce((sum, entry) => sum + entry.forbidden_headers.length, 0), estimate: estimate ? {usage: estimate.usage, quota: estimate.quota} : null};
  },
  /** Simulated storage eviction: delete the whole cache of one release (what a browser reclaim of that bucket would leave). */
  async evictRelease(name, namespace = NAMESPACE) {
    const release = (await loadPlan())[name];
    const text = JSON.parse(release.approvalText);
    return caches.delete(`khan-offline-v1:${location.origin}${SCOPE}:${namespace}:${text.manifest_sha256}`);
  },
  /** Simulated partial eviction: remove one asset (the Wasm module) of a retained release. */
  async evictAsset(name, namespace = NAMESPACE) {
    const release = (await loadPlan())[name];
    const cache = await caches.open(`khan-offline-v1:${location.origin}${SCOPE}:${namespace}:${JSON.parse(release.approvalText).manifest_sha256}`);
    const wasm = release.wasm_paths[0];
    return cache.delete(location.origin + wasm);
  },
  /** Simulated corruption of the cached Wasm modules of a release (same headers, one flipped byte each; the loader may select any feature set). */
  async corruptAsset(name, namespace = NAMESPACE) {
    const release = (await loadPlan())[name];
    const cache = await caches.open(`khan-offline-v1:${location.origin}${SCOPE}:${namespace}:${JSON.parse(release.approvalText).manifest_sha256}`);
    let modules = 0;
    for (const path of release.wasm_paths) {
      const url = location.origin + path;
      const stored = await cache.match(url);
      const bytes = new Uint8Array(await stored.arrayBuffer()); bytes[bytes.length - 1] ^= 1;
      await cache.put(url, new Response(bytes, {headers: stored.headers}));
      modules++;
    }
    return {modules};
  },
  async unregister() { const registrations = await navigator.serviceWorker.getRegistrations(); for (const registration of registrations) await registration.unregister(); for (const name of await caches.keys()) await caches.delete(name); return registrations.length; },
};
