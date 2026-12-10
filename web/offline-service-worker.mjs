import {OfflineReleaseCache, OfflineCacheError} from './offline-cache.mjs';

const script = new URL(self.location.href);
const basePath = new URL(self.registration.scope).pathname;
const releaseRoot = self.location.origin + basePath + 'releases/';
const releases = new OfflineReleaseCache({
  origin: self.location.origin,
  basePath,
  namespace: script.searchParams.get('namespace'),
  maxReleases: Number(script.searchParams.get('maxReleases')),
  liveClientUrls: async () => (await self.clients.matchAll({type: 'all', includeUncontrolled: true})).map(client => client.url),
});

// No install-time downloads, automatic updates, telemetry or skipWaiting takeover.
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));
self.addEventListener('message', event => {
  const port = event.ports[0];
  if (!port) return;
  event.waitUntil((async () => {
    try {
      const source = event.source;
      if (source?.type !== 'window' || !source.url || new URL(source.url).origin !== self.location.origin || !new URL(source.url).pathname.startsWith(basePath)) {
        throw new OfflineCacheError('OFFLINE_POLICY', 'commands require a same-origin scoped window');
      }
      let result;
      switch (event.data?.operation) {
        case 'stage': result = await releases.stage(event.data.manifestText, event.data.approvalText); break;
        case 'rollback': result = await releases.rollback(event.data.releaseId); break;
        case 'status': result = await releases.status(); break;
        default: throw new OfflineCacheError('OFFLINE_REQUEST', 'unknown offline operation');
      }
      port.postMessage({ok: true, result});
    } catch (error) {
      port.postMessage({ok: false, code: error.code || 'OFFLINE_FAILURE', message: error.message,
        cleanupErrors: error.cleanupErrors?.map(failure => ({code: failure.code || failure.name, message: failure.message})) || []});
    }
    finally { port.close(); }
  })());
});
self.addEventListener('fetch', event => {
  const request = event.request;
  // Navigating away is ordinary browsing, not an offline dependency.
  if (request.mode === 'navigate' && !request.url.startsWith(releaseRoot)) return;
  event.respondWith((async () => {
    try {
      const client = event.clientId ? await self.clients.get(event.clientId) : null;
      const clientUrl = client?.url || request.referrer;
      if (clientUrl.startsWith(releaseRoot) && !request.url.startsWith(releaseRoot)) {
        throw new OfflineCacheError('OFFLINE_REQUEST', 'undeclared offline release dependency denied');
      }
      return await releases.respond(request, clientUrl) || await fetch(request);
    } catch (error) {
      return new Response(`${error.code || 'OFFLINE_FAILURE'}: ${error.message}\n`, {
        status: 503, headers: {'content-type': 'text/plain', 'cache-control': 'no-store'},
      });
    }
  })());
});
