import {runCpuCorpus} from './cpu-corpus-runner.mjs';

// Runs inside a real browser page served by run-browsers.mjs and posts one JSON report back.
// Nothing here is read from the URL: engine facts come from the engine, the corpus from the server.
const post = async body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

try {
  const corpus = await (await fetch('/corpus/corpus.json')).json();
  const fetchBytes = async path => new Uint8Array(await (await fetch(`/corpus/${path}`)).arrayBuffer());
  const report = await runCpuCorpus(corpus, fetchBytes, {platform: 'browser'});
  await post({ok: true, page: {
    userAgent: navigator.userAgent,
    crossOriginIsolated: globalThis.crossOriginIsolated,
    secureContext: globalThis.isSecureContext,
    sharedArrayBuffer: typeof SharedArrayBuffer,
    worker: typeof Worker,
  }, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
