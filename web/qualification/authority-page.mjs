import {runHostAuthorityScenarios} from './host-authority-runner.mjs';

// Runs inside a real browser page served by run-browsers.mjs --suite authority and posts one report back.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

try {
  const corpus = await (await fetch('/corpus/corpus.json')).json();
  const origins = await (await fetch('/__origins')).json();
  const fetchBytes = async path => new Uint8Array(await (await fetch(`/corpus/${path}`)).arrayBuffer());
  const output = document.createElement('pre');
  output.id = 'khan-output';
  document.body.append(output);
  const report = await runHostAuthorityScenarios({
    corpus, fetchBytes, origins,
    dom: (id, text) => { document.getElementById(id).textContent = text; },
    domElement: id => document.getElementById(id),
  });
  await post({ok: true, page: {userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
