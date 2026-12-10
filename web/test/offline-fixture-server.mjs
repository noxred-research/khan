import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';

const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const publicHeaders = {
  'x-khan-distribution': 'public', 'x-khan-offline': 'approved', 'cache-control': 'no-store',
  'content-security-policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
};
// Synthetic Wasm only: exports answer() -> i32, returning 42. No compiler or private release assets.
const wasm = Buffer.from([0,97,115,109,1,0,0,0,1,5,1,96,0,1,127,3,2,1,0,7,10,1,6,97,110,115,119,101,114,0,0,10,6,1,4,0,65,42,11]);
export function syntheticRelease(releaseId = 'r1', overrides = {}) {
  const files = new Map();
  function asset(name, bytes, mediaType) {
    bytes = Buffer.from(bytes); const sha256 = digest(bytes);
    const extension = name.slice(name.lastIndexOf('.'));
    const path = name.slice(0, name.lastIndexOf('.')) + '.' + sha256.slice(0, 12) + extension;
    files.set(path, {bytes, mediaType});
    return {path, sha256, size: bytes.length, media_type: mediaType};
  }
  const module = asset('wasm/answer.wasm', wasm, 'application/wasm');
  const script = asset('js/demo.mjs', `const response = await fetch(new URL('../${module.path}', import.meta.url));\nif (!response.ok) throw new Error('Wasm request failed');\nconst {instance} = await WebAssembly.instantiate(await response.arrayBuffer());\ndocument.querySelector('#result').textContent = String(instance.exports.answer());\ndocument.body.dataset.release = ${JSON.stringify(releaseId)};\n`, 'text/javascript');
  const page = asset('demo.html', `<!doctype html><html lang="en"><meta charset="utf-8"><title>Synthetic offline ${releaseId}</title><body><h1>Synthetic public offline fixture</h1><output id="result">Loading</output><script type="module" src="${script.path}"></script></body></html>`, 'text/html');
  const manifest = {schema_version: 1, kind: 'khan-offline-release', release_id: releaseId, base_path: `/offline/releases/${releaseId}/`, entrypoint: page.path, assets: [page, script, module], ...overrides};
  const manifestText = JSON.stringify(manifest);
  const approvalText = JSON.stringify({schema_version: 1, audience: 'public', offline_distribution: true, access_protected: false, confidential: false, release_id: releaseId, manifest_sha256: digest(manifestText)});
  return {manifest, manifestText, approvalText, files};
}

export function createOfflineFixtureServer() {
  const releases = new Map(['r1', 'r2', 'r3', 'corrupt', 'incomplete', 'access', 'stall'].map(id => [id, syntheticRelease(id)]));
  const bootstrap = '<!doctype html><html lang="en"><meta charset="utf-8"><title>Public synthetic offline control</title><body><h1>Explicit public offline fixture</h1><p>No confidential project assets are cached. Use window.offlineFixture.install().</p><script type="module" src="/offline/bootstrap.mjs"></script></body></html>';
  const bootstrapScript = `import {registerOfflineRelease} from './offline-client.mjs';\nwindow.offlineFixture = {\n  descriptor: async id => (await fetch('/offline/descriptor/' + id)).json(),\n  async install(id = 'r1') { const data = await this.descriptor(id); window.offlineController = await registerOfflineRelease({...data, basePath: '/offline/', namespace: 'synthetic-demo', workerUrl: '/offline/offline-service-worker.mjs'}); return window.offlineController.stage(); },\n  async stage(id) { const data = await this.descriptor(id); return window.offlineController.stageRelease(data.manifestText, data.approvalText); }\n};\n`;
  return createServer(async (request, response) => {
    // Bound to loopback by the caller. No filesystem routing and no mutation endpoints.
    const url = new URL(request.url, 'http://127.0.0.1');
    let bytes; let mediaType = 'text/plain'; let headers = publicHeaders;
    if (url.pathname === '/offline/') { bytes = bootstrap; mediaType = 'text/html'; }
    else if (url.pathname === '/offline/bootstrap.mjs') { bytes = bootstrapScript; mediaType = 'text/javascript'; }
    else if (url.pathname === '/offline/browser-checks.mjs') {
      try { bytes = await readFile(new URL('./offline-browser-checks.mjs', import.meta.url)); mediaType = 'text/javascript'; }
      catch (error) { response.writeHead(500); response.end(error.message); return; }
    }
    else if (/^\/offline\/offline-(cache|client|service-worker)\.mjs$/.test(url.pathname)) {
      try { bytes = await readFile(new URL('../' + url.pathname.split('/').at(-1), import.meta.url)); mediaType = 'text/javascript'; }
      catch (error) { response.writeHead(500); response.end(error.message); return; }
    } else if (url.pathname.startsWith('/offline/descriptor/')) {
      const id = url.pathname.split('/').at(-1);
      const release = releases.get(id) || releases.get('r1');
      let approvalText = release.approvalText;
      if (id === 'private') approvalText = JSON.stringify({...JSON.parse(approvalText), audience: 'private-review', confidential: true});
      if (id === 'access-policy') approvalText = JSON.stringify({...JSON.parse(approvalText), access_protected: true});
      bytes = JSON.stringify({manifestText: release.manifestText, approvalText}); mediaType = 'application/json';
    } else if (url.pathname.startsWith('/offline/releases/')) {
      const parts = url.pathname.split('/'); const id = parts[3]; const path = parts.slice(4).join('/');
      const release = releases.get(id); const file = release?.files.get(path);
      // Never answer the Wasm request: lets a browser harness interrupt staging mid-flight and observe recovery.
      if (id === 'stall' && file && path.endsWith('.wasm')) return;
      if (file && !(id === 'incomplete' && path.endsWith('.wasm'))) {
        bytes = id === 'corrupt' && path.endsWith('.wasm') ? Buffer.from('corrupt') : file.bytes;
        mediaType = file.mediaType;
        if (id === 'access') headers = {...publicHeaders, 'cf-access-authenticated-user-email': 'synthetic@example.invalid'};
      }
    }
    if (bytes === undefined) { response.writeHead(404, {...publicHeaders, 'content-type': 'text/plain'}); response.end('not found'); return; }
    bytes = Buffer.from(bytes);
    response.writeHead(200, {...headers, 'content-type': mediaType, 'content-length': bytes.length}); response.end(bytes);
  });
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const port = Number(process.argv[2] || 8766);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) throw new Error('expected explicit unprivileged loopback port');
  const server = createOfflineFixtureServer();
  server.listen(port, '127.0.0.1', () => console.log(`Synthetic public-only offline fixture: http://127.0.0.1:${port}/offline/`));
}
