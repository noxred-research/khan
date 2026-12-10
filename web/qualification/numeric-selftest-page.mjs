import {encodeRun, runKhanOperation, runOperation, toBase64} from '/lib.mjs';

// Runs inside a real browser page served by run-numeric-selftest.mjs: one session = `runs_per_session` complete passes over the
// pinned corpus on one WebGPU device, then one JSON report. No result is judged here; analysis is khan/tools/numeric_selftest.py.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});

async function adapterReport(options) {
  if (!navigator.gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await navigator.gpu.requestAdapter(options); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: `requestAdapter(${JSON.stringify(options)}) resolved null`};
  const info = adapter.info ?? {};
  const infoFields = {};
  for (const key of ['vendor', 'architecture', 'device', 'description', 'subgroupMinSize', 'subgroupMaxSize', 'isFallbackAdapter']) if (info[key] !== undefined) infoFields[key] = info[key];
  return {available: true, adapter, report: {available: true, requestOptions: options ?? null, isFallbackAdapter: adapter.isFallbackAdapter === true || info.isFallbackAdapter === true, ...infoFields, features: [...adapter.features].sort()}};
}

async function main() {
  const config = await (await fetch('/config.json')).json();
  const corpus = await (await fetch('/corpus.json')).json();
  const found = await adapterReport(config.adapterMode === 'fallback-software' ? {forceFallbackAdapter: true} : undefined);
  const base = {userAgent: navigator.userAgent};
  if (!found.available) return {...base, ok: true, ran: false, adapter: found};
  const hasF16 = found.adapter.features.has('shader-f16');
  const device = await found.adapter.requestDevice({requiredFeatures: hasF16 ? ['shader-f16'] : []});
  let lost = null;
  device.lost.then(info => { lost = `${info.reason}: ${info.message}`; });
  const uncaptured = [];
  device.addEventListener('uncapturederror', event => uncaptured.push(event.error.message));
  const skipped = {};
  const operations = corpus.operations.filter(spec => {
    if (spec.format === 'f16' && !hasF16) { skipped[spec.id] = 'adapter does not grant shader-f16'; return false; }
    return true;
  });
  const cache = new Map();
  const runs = [];
  let first = null;
  for (let run = 0; run < corpus.stability.runs_per_session; run++) {
    const results = {};
    for (const spec of operations) results[spec.id] = spec.source === 'khan-emitted' ? await runKhanOperation(device, spec, config.kernels[spec.id], cache) : await runOperation(device, spec, cache);
    if (lost) throw new Error(`device lost: ${lost}`);
    if (first === null) {
      first = results;
      runs.push({results: Object.fromEntries(Object.entries(results).map(([id, words]) => [id, toBase64(words)]))});
    } else {
      runs.push(await encodeRun(first, results));
    }
  }
  return {...base, ok: true, ran: true, adapter: found.report, runs, skipped_operations: skipped, uncaptured_errors: uncaptured.slice(0, 5), device_features: [...device.features].sort()};
}

try { await post(await main()); }
catch (error) { await post({ok: false, error: `${error?.name}: ${error?.message}`, userAgent: navigator.userAgent}); }
document.getElementById('status').textContent = 'done';
