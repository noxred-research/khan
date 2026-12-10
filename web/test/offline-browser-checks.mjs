import {OfflineReleaseCache} from '/offline/offline-cache.mjs';
import {registerOfflineRelease} from '/offline/offline-client.mjs';

/** Inspect an actual top-level fixture page, not manually fetched/preloaded Wasm. */
export async function checkBrowserOfflineEntrypoint(applicationWindow, expectedUrl, expectedRelease) {
  if (!applicationWindow || applicationWindow.closed) throw new Error('actual fixture application window required');
  return new Promise((resolve, reject) => {
    const deadline = setTimeout(() => finish(new Error('actual fixture entrypoint did not execute its JS/Wasm within 15 seconds')), 15000);
    let poll;
    const finish = error => {
      clearTimeout(deadline); clearInterval(poll);
      if (error) reject(error);
      else resolve({entrypoint: expectedUrl, release: expectedRelease, output: '42', evidence: 'actual-browser-document-module-fetch-and-wasm-execution'});
    };
    // A navigation initially exposes about:blank. Inspect the real target document after arrival.
    const inspect = () => {
      try {
        if (applicationWindow.closed) return finish(new Error('fixture application window closed before execution'));
        if (applicationWindow.location.href !== expectedUrl) return;
        const document = applicationWindow.document;
        if (document.querySelector('#result')?.textContent === '42' && document.body.dataset.release === expectedRelease) finish();
      } catch (error) { finish(error); }
    };
    poll = setInterval(inspect, 25); inspect();
  });
}

// Runs only against this synthetic loopback fixture; uses the browser's real CacheStorage and fetch.
export async function runBrowserOfflineChecks() {
  if (location.hostname !== '127.0.0.1' || location.pathname !== '/offline/') throw new Error('synthetic loopback control page required');
  const namespace = 'synthetic-browser-checks';
  const cache = new OfflineReleaseCache({origin: location.origin, basePath: '/offline/', namespace});
  const results = [];
  const descriptor = async id => (await fetch('/offline/descriptor/' + id)).json();
  const assert = (condition, message) => {if (!condition) throw new Error(message);};
  const denied = async (operation, code) => {
    try { await operation(); } catch (error) { assert(!code || error.code === code, `wrong denial: ${error.code}`); return; }
    throw new Error('expected denial did not occur');
  };
  const stage = async id => { const data = await descriptor(id); return cache.stage(data.manifestText, data.approvalText); };
  const clean = async () => {
    for (const name of await caches.keys()) if (name.startsWith(cache.prefix)) await caches.delete(name);
  };
  await clean();
  try {
    const before = (await navigator.serviceWorker.getRegistrations()).length;
    for (const id of ['private', 'access-policy']) {
      const data = await descriptor(id);
      await denied(() => registerOfflineRelease({...data, basePath: '/offline/', namespace, workerUrl: '/offline/offline-service-worker.mjs'}), 'OFFLINE_POLICY');
    }
    assert((await navigator.serviceWorker.getRegistrations()).length === before, 'denied policy changed worker registration');
    results.push('private-and-access-registration-denied');
    await stage('r1'); await stage('r2');
    for (const id of ['corrupt', 'incomplete', 'access']) {
      await denied(() => stage(id));
      assert((await cache.status()).active === 'r2', 'failed update changed active release');
    }
    results.push('corrupt-incomplete-access-updates-retain-last-good');
    const first = JSON.parse((await descriptor('r1')).manifestText);
    const second = JSON.parse((await descriptor('r2')).manifestText);
    const firstEntry = location.origin + first.base_path + first.entrypoint;
    const moduleUrl = location.origin + first.base_path + first.assets[2].path;
    const response = await cache.respond(new Request(moduleUrl), firstEntry);
    assert((await WebAssembly.instantiate(await response.arrayBuffer())).instance.exports.answer() === 42, 'cached synthetic Wasm answer mismatch');
    await denied(() => cache.respond(new Request(location.origin + second.base_path + second.assets[1].path), firstEntry), 'OFFLINE_MIXED');
    results.push('cached-wasm-executes-and-cross-release-fetch-denied');
    const applicationWindow = window.open(firstEntry, '_blank');
    assert(applicationWindow, 'actual entrypoint check requires loopback popup permission in the browser harness');
    try { await checkBrowserOfflineEntrypoint(applicationWindow, firstEntry, 'r1'); }
    finally { applicationWindow.close(); }
    results.push('actual-entrypoint-module-relative-wasm-fetch-executes');
    const secondItem = (await cache.state()).releases.find(item => item.release_id === 'r2');
    const secondCache = await caches.open(cache.cacheName(secondItem.digest));
    await secondCache.delete(cache.markerUrl);
    await denied(() => cache.rollback('r2'), 'OFFLINE_INCOMPLETE');
    await cache.rollback('r1');
    results.push('missing-complete-marker-denies-rollback');
    await stage('r3');
    await denied(() => cache.rollback('r2'), 'OFFLINE_INCOMPLETE');
    assert((await cache.status()).releases.length === 2, 'retention exceeded bound');
    await cache.rollback('r1');
    results.push('bounded-eviction-and-explicit-rollback');
    return {executed: results.length, cases: results, result: 'passed', evidence: 'real-browser-cache-storage-and-synthetic-loopback-http'};
  } finally { await clean(); }
}
