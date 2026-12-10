import { createSourceWorker } from './source-worker-host.mjs';
import { SOURCE_PROFILE } from './source-contract.mjs';

const status = document.getElementById('status');
let worker = null;
const compilerRoot = new URL('../../browser-compiler/', import.meta.url), vmRoot = new URL('../', import.meta.url);
async function preload(root, manifestName) {
  const manifest = await fetch(new URL(manifestName, root)).then(r => { if (!r.ok) throw new Error('artifact manifest load'); return r.json(); });
  const moduleBytes = new Uint8Array(await fetch(new URL(manifest.artifact, root)).then(r => { if (!r.ok) throw new Error('artifact load'); return r.arrayBuffer(); }));
  return { manifest, moduleBytes };
}
try {
  const [compiler, vm] = await Promise.all([preload(compilerRoot, 'target/khan-source-common32-v1.json'), preload(vmRoot, 'target/common32-wasm-v1.json')]);
  worker = createSourceWorker({ compiler: { moduleBytes: compiler.moduleBytes, moduleSha256: compiler.manifest.module_sha256,
    producerSha256: compiler.manifest.producer_sha256 }, vm: { moduleBytes: vm.moduleBytes, moduleSha256: vm.manifest.module_sha256 } });
  const ready = await worker.ready;
  // Harness sets browser network offline after sourceSmokeReady and before invoking runSourceSmoke.
  globalThis.runSourceSmoke = async () => {
    const text = 'fn main(x i32)->i32{x 3i32 * 7i32 +}';
    const compiled = await worker.compile({ source: text, entry: 'main', profile: SOURCE_PROFILE });
    if (!compiled.ok) throw new Error(compiled.diagnostic.message);
    const result = await worker.run({ arguments: [10], fuel: 256, quantum: 256 });
    if (result.observation.outputs.length !== 1 || result.observation.outputs[0] !== 37) throw new Error('independent arithmetic oracle');
    const rejected = await worker.compile({ source: 'fn main()->f32{2f32}', entry: 'main', profile: SOURCE_PROFILE });
    if (rejected.ok || rejected.diagnostic.code !== 'unsupported_source') throw new Error('unsupported source diagnostic');
    const evidence = { status: 'passed', identity: result.identity, expected: 37, actual: result.observation.outputs,
      compilerRawBytes: compiler.moduleBytes.length, compilerGzipBytes: compiler.manifest.gzip_bytes,
      compilerPeakLinearMemoryBytes: compiled.peakLinearMemoryBytes,
      compilerMemoryMaximumBytes: ready.compiler.memoryMaximumBytes,
      initializationMs: ready.initializationMs, compileMs: compiled.compileMs, runMs: result.runMs,
      evidenceScope: 'source-to-cpu-arithmetic-and-diagnostics', offlineEvidence: 'external-harness-required',
      qualification: 'experimental-unqualified' };
    status.textContent = JSON.stringify(evidence); document.body.dataset.result = 'passed';
    worker.dispose(); return evidence;
  };
  globalThis.sourceSmokeReady = true;
  status.textContent = 'Preloaded. Disable browser network, then call runSourceSmoke().';
  document.body.dataset.ready = 'true';
} catch (error) {
  worker?.dispose(); status.textContent = String(error.stack ?? error); document.body.dataset.result = 'failed';
}
