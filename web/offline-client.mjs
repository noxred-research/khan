import {OfflineCacheError, validateOfflineRelease, requirePublicOfflineResponse} from './offline-cache.mjs';

/** Call only after an owner approves public offline distribution of these exact release bytes. */
export async function registerOfflineRelease({manifestText, approvalText, basePath, namespace, workerUrl, maxReleases = 2}) {
  const origin = location.origin;
  // Validate policy before making requests or touching ServiceWorkerContainer.
  await validateOfflineRelease(manifestText, approvalText, {origin, basePath});
  if (!navigator.serviceWorker) throw new OfflineCacheError('OFFLINE_UNAVAILABLE', 'optional service workers are unavailable; ordinary runtime remains usable');
  const script = new URL(workerUrl, origin);
  if (script.origin !== origin || !script.pathname.startsWith(basePath) || script.search || script.hash || typeof namespace !== 'string' || !/^[A-Za-z0-9_-]{1,64}$/.test(namespace) || !Number.isSafeInteger(maxReleases) || maxReleases < 2 || maxReleases > 4) {
    throw new OfflineCacheError('OFFLINE_POLICY', 'invalid explicit worker scope or retention');
  }
  script.searchParams.set('namespace', namespace);
  script.searchParams.set('maxReleases', String(maxReleases));
  const documentUrl = new URL(location.href); documentUrl.hash = '';
  for (const url of [documentUrl.href, script.href, new URL('./offline-cache.mjs', script).href]) {
    const response = await fetch(url, {credentials: 'omit', redirect: 'error', cache: 'no-store'});
    requirePublicOfflineResponse(response, url);
    await response.body?.cancel();
  }
  const registration = await navigator.serviceWorker.register(script.href, {type: 'module', scope: basePath, updateViaCache: 'none'});
  const worker = registration.installing || registration.waiting || registration.active;
  if (!worker) throw new OfflineCacheError('OFFLINE_UNAVAILABLE', 'registration has no worker');
  if (worker.state !== 'activated') await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      worker.removeEventListener('statechange', changed);
      reject(new OfflineCacheError('OFFLINE_TIMEOUT', 'worker activation timed out; stale control was not overridden'));
    }, 60000);
    const changed = () => {
      if (worker.state === 'activated' || worker.state === 'redundant') {
        clearTimeout(timer);
        worker.removeEventListener('statechange', changed);
        if (worker.state === 'activated') resolve();
        else reject(new OfflineCacheError('OFFLINE_UNAVAILABLE', 'worker activation failed'));
      }
    };
    worker.addEventListener('statechange', changed); changed();
  });
  function command(operation, payload = {}) {
    return new Promise((resolve, reject) => {
      const channel = new MessageChannel();
      const timer = setTimeout(() => { channel.port1.close(); reject(new OfflineCacheError('OFFLINE_TIMEOUT', 'offline command timed out; no retry was made')); }, 60000);
      channel.port1.onmessage = ({data}) => {
        clearTimeout(timer); channel.port1.close();
        if (data.ok) resolve(data.result);
        else {
          const error = new OfflineCacheError(data.code, data.message);
          error.cleanupErrors = data.cleanupErrors || [];
          reject(error);
        }
      };
      worker.postMessage({operation, ...payload}, [channel.port2]);
    });
  }
  return Object.freeze({
    stage: () => command('stage', {manifestText, approvalText}),
    stageRelease: (nextManifestText, nextApprovalText) => command('stage', {manifestText: nextManifestText, approvalText: nextApprovalText}),
    rollback: releaseId => command('rollback', {releaseId}),
    status: () => command('status'),
    unregister: () => registration.unregister(),
  });
}
