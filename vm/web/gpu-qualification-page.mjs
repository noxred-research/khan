// Runs inside a real browser page served by gpu-qualification-run.mjs and posts one report back (P012-T04).
// Both WGSL dispatch forms of every corpus case run through the production GPU VM host (createGpuVmSession on a GpuRuntime);
// nothing here qualifies an adapter. Engines without navigator.gpu post the typed refusal and run nothing.
import {GpuRuntime, FORMS, adapterReport, hostRefusalRow, launchShapeCases, rawProbeRows, scenarioRow, staticRows} from '/vm/web/gpu-qualification-lib.mjs';
import {runGpuVmDifferential} from '/vm/web/gpu-differential.mjs';
import {loadGpuVmPackage} from '/vm/web/gpu-host.mjs';

const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const fetchBytes = async name => new Uint8Array(await (await fetch(`/corpus-qual/${name}`)).arrayBuffer());
const rows = [], runtimeLog = [];
const add = row => { rows.push(row); return row; };

async function main() {
  const adapter = await adapterReport();
  if (!adapter.available) return {ok: true, ran: false, adapter, rows: [], baseline: null};
  const manifest = await (await fetch('/corpus-qual/gpu-qualification-corpus.json')).json();
  if (manifest.kind !== 'khan-gpu-vm-qualification-corpus') throw new Error('Unexpected qualification corpus identity');
  const first = await loadGpuVmPackage(await fetchBytes(manifest.cases[0].packages[0].artifact), {sha256: manifest.cases[0].packages[0].sha256});
  const runtime = await GpuRuntime.create({vmPackage: first, maxKernelPackages: 128});
  const codes = [];
  try {
    for (const c of manifest.cases) for (const info of c.packages) {
      const row = add(await scenarioRow(c, info, runtime, fetchBytes));
      if (row.status !== 'passed') runtimeLog.push(`${c.name}/${info.form}: ${row.detail.error}`);
    }
    // Static structure of every WGSL module actually dispatched above (same bytes the host compiled).
    const dispatched = [];
    for (const c of manifest.cases) for (const info of c.packages) {
      const bytes = await fetchBytes(info.artifact), code = JSON.parse(new TextDecoder().decode(bytes)).code;
      dispatched.push({id: `${c.name}/${info.form}`, form: info.form, code});
    }
    staticRows(dispatched).forEach(add);
    // Production-host refusals of under-dispatched / colliding launch shapes, with the real runtime attached.
    for (const name of ['same-pc-memory-64', 'distinct-pc-branch-64']) {
      const base = manifest.cases.find(c => c.name === name);
      for (const info of base.packages) {
        const vmPackage = await loadGpuVmPackage(await fetchBytes(info.artifact), {sha256: info.sha256});
        for (const shape of launchShapeCases(base.options)) { const row = await hostRefusalRow(shape, base, vmPackage, runtime); add({...row, form: info.form}); codes.push(row.detail.observedCode); }
      }
    }
    // Raw-device controls on a lockstep memory case (under-dispatch detection) and a contention case (collision hazard).
    const device = await (await navigator.gpu.requestAdapter({powerPreference: 'high-performance'})).requestDevice();
    try {
      for (const name of ['same-pc-memory-64', 'same-pc-atomic-65']) {
        const base = manifest.cases.find(c => c.name === name);
        for (const info of base.packages) (await rawProbeRows(device, base, info, fetchBytes)).forEach(add);
      }
    } finally { device.destroy(); }
  } finally { runtime.destroy(); }
  // The pre-existing differential corpus (59 cases) through the same host, as recorded by gpu-differential.mjs.
  let baseline;
  try { baseline = await runGpuVmDifferential({baseUrl: new URL('/corpus-base/', location.href)}); }
  catch (error) { baseline = {ok: false, error: String(error?.stack ?? error).slice(0, 600)}; }
  return {ok: true, ran: true, adapter, rows, baseline, runtimeLog, refusalCodes: [...new Set(codes)].sort()};
}
try {
  const report = await main();
  await post({ok: true, report: {...report, rows: report.rows.length ? rows : []}, page: {userAgent: navigator.userAgent}});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows}});
}
document.getElementById('status').textContent = 'done';
