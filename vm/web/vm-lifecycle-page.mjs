import { runVmLifecycle } from './vm-lifecycle-scenarios.mjs';

// Runs inside a real browser page served by vm-lifecycle-run.mjs; progress is posted after every scenario so a hang keeps its partial rows.
const post = (path, body) => fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
try {
  const [manifest, corpus] = await Promise.all(['/vm/target/common32-wasm-v1.json', '/vm/target/wasm-corpus.json'].map(async url => (await fetch(url)).json()));
  const moduleBytes = new Uint8Array(await (await fetch(`/vm/${manifest.artifact}`)).arrayBuffer());
  const report = await runVmLifecycle({
    manifest, corpus, moduleBytes,
    mark: name => fetch(`/__phase/${name}`),
    now: () => performance.now(),
    progress: rows => post('/progress', rows),
    probeUrl: new URL('/vm/web/vm-lifecycle-probe-worker.mjs', location.href).href,
  });
  await post('/report', { ok: true, page: { userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext, hardwareConcurrency: navigator.hardwareConcurrency }, report });
} catch (error) {
  await post('/report', { ok: false, error: String(error?.stack ?? error) });
}
