// Runs inside a real browser page served by gpu-resilience-run.mjs and posts one report back (P012-T04).
// Device loss and memory pressure through the production GPU VM host and the P010 runtime recovery; nothing here qualifies an adapter.
// Engines without navigator.gpu post the typed refusal and run nothing.
import {adapterReport} from '/vm/web/gpu-qualification-lib.mjs';
import {resilienceRows} from '/vm/web/gpu-resilience-lib.mjs';

const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const fetchBytes = async name => new Uint8Array(await (await fetch(`/corpus-qual/${name}`)).arrayBuffer());
const CASES = {small: 'same-pc-affine-64', wide: 'same-pc-affine-4096', resumed: 'distinct-pc-countdown-256-resumed-wide', fault: 'fault-after-resume-16-q7'};
const stage = name => fetch(`/__stage/${name}`);

try {
  const adapter = await adapterReport();
  if (!adapter.available) await post({ok: true, ran: false, adapter, rows: [], page: {userAgent: navigator.userAgent}});
  else {
    const manifest = await (await fetch('/corpus-qual/gpu-qualification-corpus.json')).json();
    if (manifest.kind !== 'khan-gpu-vm-qualification-corpus') throw new Error('Unexpected qualification corpus identity');
    const cases = Object.fromEntries(Object.entries(CASES).map(([role, name]) => { const c = manifest.cases.find(candidate => candidate.name === name); if (!c) throw new Error(`corpus case ${name} is missing`); return [role, c]; }));
    await stage('baseline');
    const rows = await resilienceRows({gpu: navigator.gpu, cases, fetchBytes, markers: {begin: () => stage('loops-begin'), end: () => stage('loops-end')}, progress: stage});
    await stage('done');
    await post({ok: true, ran: true, adapter, rows, cases: CASES, page: {userAgent: navigator.userAgent}});
  }
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
document.getElementById('status').textContent = 'done';
