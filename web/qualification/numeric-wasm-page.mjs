import {instantiatePackage} from '/web/wasm-runtime.mjs';

// Runs inside a real browser page served by run-numeric-wasm.mjs: executes every program the Python adapter (khan/tools/cts_wasm.py)
// built and recorded, through the production Wasm host, and posts the raw lines and terminating trap code. Nothing is judged here.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const sha256Hex = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), byte => byte.toString(16).padStart(2, '0')).join('');

async function main() {
  const index = await (await fetch('/artifacts/index.json')).json();
  const programs = [];
  for (const entry of index.programs) {
    const bytes = new Uint8Array(await (await fetch(`/artifacts/${entry.module}`)).arrayBuffer());
    const manifest = await (await fetch(`/artifacts/${entry.manifest}`)).json();
    let stdout = '', error = null;
    try {
      const runtime = await instantiatePackage(manifest, bytes, {output: text => { stdout += text; }});
      try { runtime.call('main', []); } finally { runtime.dispose(); }
    } catch (caught) {
      error = {code: typeof caught?.code === 'string' ? caught.code : 'HOST_ERROR', message: String(caught?.message ?? caught).slice(0, 200)};
    }
    programs.push({index: entry.index, module_sha256: await sha256Hex(bytes), stdout, error});
  }
  return {ok: true, userAgent: navigator.userAgent, webAssembly: typeof WebAssembly, programs};
}

try { await post(await main()); }
catch (error) { await post({ok: false, error: `${error?.name}: ${error?.message}`, userAgent: navigator.userAgent}); }
document.getElementById('status').textContent = 'done';
