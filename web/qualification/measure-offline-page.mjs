import {registerOfflineRelease} from '/offline/offline-client.mjs';
import {summarize, timerResolution} from '/offline/measure-lib.mjs';

/**
 * In-page half of the offline-deployment measurement (measure-offline.mjs). One real dist release (build `a` through
 * web-dist-offline.mjs) is (1) started online from the network with no service worker, (2) registered and staged through
 * the existing offline-client/offline-service-worker/offline-cache machinery, then (3) started again with the server
 * refusing every release URL, so each byte of the offline start must come from the service worker's CacheStorage.
 * Start latency = iframe src assignment -> the release boot module's `result` message (fetch + verify + compile +
 * instantiate + `add(40, 2)` inside that document). Timings are performance.now() of this control page.
 */
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const control = async params => (await fetch(`/offline/__control?${new URLSearchParams(params)}`, {cache: 'no-store'})).json();
const now = () => performance.now();
const SAMPLES = 15;
const STAGE_SAMPLES = 5;

async function startRelease(entryUrl) {
  const frame = document.createElement('iframe');
  frame.style.cssText = 'width:320px;height:120px;border:0';
  const started = now();
  const outcome = await new Promise(resolve => {
    const timer = setTimeout(() => { window.removeEventListener('message', onMessage); resolve({timeout: true}); }, 30000);
    const onMessage = event => {
      if (event.origin !== location.origin || event.source !== frame.contentWindow || event.data?.source !== 'khan-offline-boot') return;
      clearTimeout(timer); window.removeEventListener('message', onMessage);
      resolve({message: event.data});
    };
    window.addEventListener('message', onMessage);
    frame.src = entryUrl;
    document.body.append(frame);
  });
  const ms = now() - started;
  frame.remove();
  return {ms, ...outcome};
}

try {
  const page = {userAgent: navigator.userAgent, secureContext: isSecureContext, serviceWorkerApi: typeof navigator.serviceWorker, cacheStorageApi: typeof globalThis.caches};
  const resolution = timerResolution(now);
  const descriptor = await (await fetch('/offline/descriptor', {cache: 'no-store'})).json();
  const release = JSON.parse(descriptor.manifestText);
  const entryUrl = location.origin + release.base_path + release.entrypoint;
  const report = {ok: true, page, timer_resolution: resolution, release: {id: release.release_id, assets: release.assets.length, manifest_bytes: new TextEncoder().encode(descriptor.manifestText).length, asset_bytes: release.assets.reduce((sum, asset) => sum + asset.size, 0)}};

  // (1) online start: no service worker exists yet, every byte comes from the network.
  const online = [];
  for (let i = 0; i < SAMPLES; i++) online.push(await startRelease(entryUrl));
  report.online = {samples_ms: online.map(item => item.ms), values: online.map(item => item.message?.value ?? (item.timeout ? 'timeout' : item.message?.error?.message)), summary: online.every(item => item.message?.ok) ? summarize(online.map(item => item.ms)) : undefined};

  // (2) registration + staging (the explicit, approved path); first-time register separate from repeated staging.
  if (!navigator.serviceWorker) {
    report.offline = {unavailable: `navigator.serviceWorker is ${typeof navigator.serviceWorker}; registerOfflineRelease would throw OFFLINE_UNAVAILABLE`};
    await post(report);
  } else {
    const stageSamples = []; const registerSamples = []; const serverBytes = [];
    let controller;
    for (let i = 0; i < STAGE_SAMPLES; i++) {
      if (controller) { await controller.unregister(); for (const name of await caches.keys()) await caches.delete(name); }
      await control({mark: `stage-start-${i}`});
      const registerStart = now();
      controller = await registerOfflineRelease({...descriptor, basePath: '/offline/', namespace: 'khan-budgets', workerUrl: '/offline/offline-service-worker.mjs'});
      registerSamples.push(now() - registerStart);
      const stageStart = now();
      const status = await controller.stage();
      stageSamples.push(now() - stageStart);
      await control({mark: `stage-end-${i}`});
      if (status.active !== release.release_id) throw new Error(`stage did not activate ${release.release_id}: ${JSON.stringify(status)}`);
    }
    const storage = navigator.storage?.estimate ? await navigator.storage.estimate() : undefined;
    report.staging = {register_samples_ms: registerSamples, stage_samples_ms: stageSamples, first_register_ms: registerSamples[0], stage: summarize(stageSamples), storage_estimate: storage && {usage: storage.usage, quota: storage.quota, domain: 'storage-estimate (quantized by the engine, includes origin storage other than this cache)'}};

    // (3) offline start: the server now refuses every release URL; any network request is counted.
    await control({refuse: 1});
    const offline = [];
    for (let i = 0; i < SAMPLES; i++) offline.push(await startRelease(entryUrl));
    const refusal = await control({status: 1});
    await control({refuse: 0});
    report.offline = {
      samples_ms: offline.map(item => item.ms), values: offline.map(item => item.message?.value ?? (item.timeout ? 'timeout' : item.message?.error?.message)),
      summary: offline.every(item => item.message?.ok) ? summarize(offline.map(item => item.ms)) : undefined,
      network_requests_to_release_urls: refusal.refused_hits, sw_controlled: Boolean(navigator.serviceWorker.controller),
    };
    await controller.unregister();
    for (const name of await caches.keys()) await caches.delete(name);
    await post(report);
  }
} catch (error) {
  await post({ok: false, error: `${error?.name}${error?.code ? ` ${error.code}` : ''}: ${error?.message}`});
}
