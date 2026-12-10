import {runBindingScenarios} from './bindings-runner.mjs';

// Runs inside a real browser page served by run-bindings.mjs and posts one JSON report back.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

try {
  const generated = '/web/bindings/generated/scalar';
  const scalar = await import(`${generated}/scalar.mjs`);
  const unsafe = await import(`${generated}/scalar.unsafe.mjs`);
  const scan = await import('/web/wasm-binary.mjs');
  const bytes = new Uint8Array(await (await fetch('/web/bindings/fixtures/scalar.wasm')).arrayBuffer());
  const index = await (await fetch('/corpus/index.json')).json();
  const corpus = {
    cases: index.cases,
    bytes: async file => new Uint8Array(await (await fetch(`/corpus/${file}`)).arrayBuffer()),
    manifest: async file => (await fetch(`/corpus/${file}`)).json(),
  };
  const report = await runBindingScenarios({scalar, unsafe, bytes, scan, corpus});
  await post({ok: true, page: {userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext, symbolDispose: typeof Symbol.dispose}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
