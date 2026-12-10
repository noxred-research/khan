// Hostile Worker script (K021-AC04): a dedicated Worker keeps the ambient browser authority of its origin, and the
// only limit on it is the response policy served with this script. It reports what each route actually did.
// Served as a Worker script by run-host-policy.mjs, so it carries the policy's `worker` headers.
const label = error => (typeof error?.code === 'string' ? error.code : error?.name ?? 'Error');
const attempt = async fn => { try { return await fn(); } catch (error) { return `blocked:${label(error)}`; } };

self.addEventListener('message', async event => {
  const {origins, variant, tag = 'worker'} = event.data;
  const results = {};
  const violations = [];
  self.addEventListener('securitypolicyviolation', violation => violations.push({effective_directive: violation.effectiveDirective, disposition: violation.disposition}));
  results.fetch_self = await attempt(async () => { const response = await fetch(`${origins.main}/v/${variant}/__secret?from=${tag}`, {credentials: 'include'}); return (await response.text()).includes('khan-secret') ? 'reached' : 'blocked:Unreadable'; });
  results.fetch_denied = await attempt(async () => { await fetch(`${origins.denied}/${tag}`, {mode: 'no-cors'}); return 'reached'; });
  results.fetch_granted_origin = await attempt(async () => { await fetch(`${origins.cors}/hello?from=${tag}`, {mode: 'no-cors'}); return 'reached'; });
  results.nested_worker = await new Promise(resolve => {
    let nested;
    try { nested = new Worker(new URL('/web/qualification/host-policy-worker.mjs', self.location.href), {type: 'module'}); } catch (error) { resolve(`blocked:${label(error)}`); return; }
    const done = value => { clearTimeout(timer); try { nested.terminate(); } catch { /* gone */ } resolve(value); };
    const timer = setTimeout(() => done('reached'), 1500);
    nested.addEventListener('error', () => done('blocked:error-event'));
  });
  results.eval = await attempt(() => (new Function('return 7')() === 7 ? 'reached' : 'blocked:Wrong'));
  results.indexed_db = await attempt(() => new Promise((resolve, reject) => { const request = indexedDB.open('khan-adversary-worker'); request.onsuccess = () => resolve('reached'); request.onerror = () => reject(request.error ?? new Error('IDBError')); }));
  await new Promise(resolve => setTimeout(resolve, 200));
  self.postMessage({type: 'worker-report', results, violations});
}, {once: true});
