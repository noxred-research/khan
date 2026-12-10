import {test} from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {execFile} from 'node:child_process';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {promisify} from 'node:util';

// Opt-in real-browser smoke: KHAN_WASM_FEATURES_BROWSER=/absolute/path/to/chrome. Unset means
// the browser behavior is unmeasured here, not passed. A flagless headless run is not a
// qualification matrix entry (P013-T01/P009-T06).
const browser = process.env.KHAN_WASM_FEATURES_BROWSER;
const web = new URL('../', import.meta.url);
const artifacts = new URL('../../target/wasm-tests/features/', import.meta.url);

const PAGE = `<!doctype html><meta charset=utf8><pre id=out>pending</pre><script type=module>
const out = document.getElementById('out');
try {
  // The loader is found through the manifest; its content-hashed name is not known in advance.
  const base = new URL('/art/add-dist/', location.href);
  const manifest = await (await fetch(new URL('khan.web.json', base))).json();
  const {loadWebPackage} = await import(new URL(manifest.package.loader, base).href);
  let text = '';
  const loaded = await loadWebPackage({baseUrl: base.href, output: t => { text += t; }});
  loaded.instance.call('main', []);
  out.textContent = JSON.stringify({isolated: globalThis.crossOriginIsolated, selected: loaded.selection.feature_set,
    rejected: loaded.selection.rejected, sum: String(loaded.instance.call('add', [40n, 2n])), text});
} catch (error) { out.textContent = 'ERROR ' + error.stack; }
</script>`;

function serve(isolated) {
  const types = {mjs: 'text/javascript', json: 'application/json', wasm: 'application/wasm'};
  const server = http.createServer(async (request, response) => {
    const headers = {'cache-control': 'no-store'};
    if (isolated) Object.assign(headers, {'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'});
    try {
      if (request.url === '/') { response.writeHead(200, {...headers, 'content-type': 'text/html'}); response.end(PAGE); return; }
      const [, prefix, name] = /^\/(web|art)\/((?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_.-]+)$/.exec(request.url) ?? [];
      if (!prefix) { response.writeHead(404, headers); response.end(); return; }
      const bytes = await readFile(new URL(name, prefix === 'web' ? web : artifacts));
      response.writeHead(200, {...headers, 'content-type': types[name.split('.').pop()] ?? 'application/octet-stream'});
      response.end(bytes);
    } catch { response.writeHead(404, headers); response.end(); }
  });
  return new Promise(resolve => server.listen(0, '127.0.0.1', () => resolve(server)));
}

async function run(isolated) {
  const server = await serve(isolated);
  const profile = await mkdtemp(join(tmpdir(), 'khan-features-chrome-'));
  try {
    const {stdout} = await promisify(execFile)(browser, ['--headless=new', '--no-sandbox', '--disable-gpu', `--user-data-dir=${profile}`,
      '--virtual-time-budget=8000', '--dump-dom', `http://127.0.0.1:${server.address().port}/`], {timeout: 60000});
    const match = /<pre id="out">(.*?)<\/pre>/s.exec(stdout);
    assert.ok(match, 'page produced no result');
    const text = match[1].replaceAll('&quot;', '"').replaceAll('&amp;', '&').replaceAll('&lt;', '<').replaceAll('&gt;', '>');
    assert.ok(!text.startsWith('ERROR'), text);
    return JSON.parse(text);
  } finally {
    server.close();
    await rm(profile, {recursive: true, force: true});
  }
}

test('actual browser selects threads only when cross-origin isolated, otherwise simd128', {skip: browser ? false : 'KHAN_WASM_FEATURES_BROWSER unset: browser behavior unmeasured'}, async () => {
  const plain = await run(false);
  assert.equal(plain.isolated, false);
  assert.equal(plain.selected, 'simd128');
  assert.deepEqual(plain.rejected.map(r => r.feature_set), ['threads']);
  assert.ok(plain.rejected[0].missing.includes('cross-origin-isolated'));
  assert.equal(plain.sum, '42');
  assert.equal(plain.text, '42\n');
  const isolated = await run(true);
  assert.equal(isolated.isolated, true);
  assert.equal(isolated.selected, 'threads');
  assert.deepEqual(isolated.rejected, []);
  assert.equal(isolated.sum, '42');
});
