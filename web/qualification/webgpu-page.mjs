import {GpuRuntime} from '/web/runtime.mjs';
import {loadHistogramPackage} from '/web/histogram-package.mjs';
import {loadKernelPackage} from '/web/kernel-package.mjs';

// Runs inside a real browser page served by run-webgpu.mjs and posts one report back. Every GPU result is compared
// with an independent CPU reference computed here (a plain counting loop, never the shader's algorithm); the dist's
// kernels reach the device only through the manifest-verified loader. Nothing here qualifies an adapter.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [];
const refusals = [];
const counts = {};
const record = (family, id, status, detail) => {
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0};
  counts[family][status === 'passed' ? 'passed' : 'failed']++;
};
const equalArrays = (a, b) => a.length === b.length && a.every((value, i) => value === b[i]);
const firstDifference = (a, b) => { for (let i = 0; i < Math.max(a.length, b.length); i++) if (a[i] !== b[i]) return {index: i, got: a[i], want: b[i]}; return null; };

function prng(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const DISTRIBUTIONS = {
  'all-on-one': (random, bins) => () => 0,
  'two-hot': (random, bins) => () => random() < 0.99 ? Math.floor(random() * Math.min(2, bins)) : Math.floor(random() * bins),
  'skewed': (random, bins) => () => Math.min(bins - 1, Math.floor(random() ** 4 * bins)),
  'uniform': (random, bins) => () => Math.floor(random() * bins),
  'round-robin': (random, bins) => { let i = -1; return () => ++i % bins; },
};
function indicesFor(distribution, length, bins, seed) {
  const random = prng(seed), draw = DISTRIBUTIONS[distribution](random, bins), out = new Uint32Array(length);
  for (let i = 0; i < length; i++) out[i] = draw();
  return out;
}
const u32Bytes = values => new Uint8Array(new Uint32Array(values).buffer.slice(0));
const i32Bytes = values => new Uint8Array(new Int32Array(values).buffer.slice(0));
const asWords = bytes => new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);
const asSigned = bytes => new Int32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);

async function storage(runtime, elementType, values) {
  const handle = await runtime.createTypedStorage({elementType, length: values.length});
  if (values.length) await runtime.write(handle, elementType === 'i32' ? i32Bytes(values) : u32Bytes(values));
  return handle;
}
const faultOf = async promise => { try { await promise; return null; } catch (error) { return error; } };

async function timed(fn) { const start = performance.now(); const value = await fn(); return {value, ms: performance.now() - start}; }

async function adapterReport() {
  if (!navigator.gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'}); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: 'requestAdapter resolved null'};
  // Only isFallbackAdapter and coarse user-agent fields are read; description and device are never touched.
  const info = adapter.info ?? {};
  const limits = {};
  for (const name of ['maxStorageBufferBindingSize', 'maxBufferSize', 'maxComputeWorkgroupsPerDimension', 'maxComputeInvocationsPerWorkgroup', 'maxStorageBuffersPerShaderStage', 'maxComputeWorkgroupSizeX']) limits[name] = adapter.limits[name];
  return {available: true, isFallbackAdapter: adapter.isFallbackAdapter === true, vendor: info.vendor ?? '', architecture: info.architecture ?? '', features: [...adapter.features].sort(), limits};
}

async function main() {
  const scenarios = await (await fetch('/scenarios.json')).json();
  const adapter = await adapterReport();
  // --- typed refusals (run whether or not an adapter exists) ---
  const refuse = async (id, expectedCodes, options) => {
    try { const runtime = await GpuRuntime.create(options); runtime.destroy(); refusals.push({id, status: 'failed', observed: 'created a runtime', expected: expectedCodes}); }
    catch (error) { refusals.push({id, status: expectedCodes.includes(error.code) ? 'passed' : 'failed', observed: error.code ?? `${error?.name}: ${error?.message}`, expected: expectedCodes}); }
  };
  if (!adapter.available) {
    await refuse('no-adapter-typed-refusal', ['GPU_UNAVAILABLE', 'ADAPTER_UNAVAILABLE'], {});
    return {adapter, rows, counts, refusals, ran: false};
  }
  for (const feature of ['shader-f16', 'subgroups', 'khan-absent-feature']) {
    if (adapter.features.includes(feature)) refusals.push({id: `feature-${feature}`, status: 'skipped', observed: 'the adapter has this feature; refusal not applicable', expected: []});
    else await refuse(`feature-${feature}-refused`, ['FEATURE_UNAVAILABLE'], {requiredFeatures: [feature]});
  }
  await refuse('limits-impossible-refused', ['INVALID_LIMIT', 'INVALID_SIZE'], {budgetBytes: 1});

  // --- the dist: kernels only through the manifest-verified loader ---
  const base = new URL('/dist/', location.href);
  const manifest = await (await fetch(new URL('khan.web.json', base))).json();
  const {loadWebPackage} = await import(new URL(manifest.package.loader, base).href);
  const loaded = await loadWebPackage({baseUrl: base.href, output() {}});
  const kernels = {};
  // The dist's loader verifies size, digest, reflection and manifest row; the runtime's own module re-verifies the same bytes.
  for (const shader of loaded.gpu.shaders) {
    const verified = await loaded.gpu.loadKernel(shader.entry);
    kernels[shader.entry] = {...verified, kernelPackage: await loadKernelPackage(verified.wgsl, verified.reflection, {sha256: verified.sha256})};
  }
  record('dist', 'gpu-section-kernels-load', Object.keys(kernels).length === scenarios.expectedKernels.length && scenarios.expectedKernels.every(name => kernels[name]) ? 'passed' : 'failed', {kernels: Object.keys(kernels)});

  // --- user-written atomic kernels ---
  const budgetBytes = 512 * 1024 * 1024;
  for (const family of scenarios.atomic) {
    const kernel = kernels[family.kernel];
    const runtime = await GpuRuntime.create({kernelPackage: kernel.kernelPackage, budgetBytes});
    try {
      for (const spec of family.cases) {
        const id = `${family.kernel}/${spec.id}`;
        try {
          const indices = indicesFor(spec.distribution, spec.length, spec.bins, spec.seed);
          const signed = family.kernel.endsWith('i32');
          const random = prng(spec.seed ^ 0x9e3779b9);
          const payload = family.kernel === 'atomic_histogram' ? null : Array.from({length: spec.length}, () => signed ? ((random() * 4294967296) | 0) : Math.floor(random() * 4294967296) >>> 0);
          const base = Array.from({length: spec.bins}, (_, i) => signed ? (i * 1000003 - 7) | 0 : (0xfffffff0 + i * 3) >>> 0);
          const want = (signed ? Int32Array : Uint32Array).from(base);
          for (let i = 0; i < spec.length; i++) { const add = payload ? payload[i] : 1; want[indices[i]] = signed ? (want[indices[i]] + add) | 0 : (want[indices[i]] + add) >>> 0; }
          const handles = [await storage(runtime, 'u32', indices)];
          if (payload) handles.push(await storage(runtime, signed ? 'i32' : 'u32', payload));
          handles.push(await storage(runtime, signed ? 'i32' : 'u32', base));
          const {value: result, ms} = await timed(() => runtime.submitKernel({kernelPackage: kernel.kernelPackage, bindings: handles, parameters: [], length: spec.length}).wait());
          const bytes = result.value.outputs[0].bytes;
          if (spec.length === 0) {
            const untouched = await runtime.readTyped(handles.at(-1));
            record('atomic', id, bytes.byteLength === 0 && equalArrays([...untouched], [...want]) ? 'passed' : 'failed', {length: 0, bins: spec.bins, ms});
          } else {
            const got = signed ? asSigned(bytes) : asWords(bytes);
            const diff = firstDifference([...got], [...want]);
            record('atomic', id, bytes.byteLength === spec.bins * 4 && !diff ? 'passed' : 'failed', {length: spec.length, bins: spec.bins, distribution: spec.distribution, ms, ...(diff ? {diff, outputBytes: bytes.byteLength} : {})});
          }
          handles.forEach(handle => runtime.dispose(handle));
        } catch (error) { record('atomic', id, 'failed', {error: `${error?.code ?? error?.name}: ${error?.message}`}); }
      }
      for (const spec of family.faults) {
        const id = `${family.kernel}/fault/${spec.id}`;
        try {
          const indices = Array.from(indicesFor('uniform', spec.length, Math.max(1, spec.bins), spec.seed));
          for (const [position, value] of spec.plant) indices[position] = value;
          const handles = [await storage(runtime, 'u32', indices)];
          if (family.kernel !== 'atomic_histogram') handles.push(await storage(runtime, family.kernel.endsWith('i32') ? 'i32' : 'u32', new Array(spec.length).fill(1)));
          const destination = await storage(runtime, family.kernel.endsWith('i32') ? 'i32' : 'u32', new Array(spec.bins).fill(0));
          handles.push(destination);
          const error = await faultOf(runtime.submitKernel({kernelPackage: kernel.kernelPackage, bindings: handles, parameters: [], length: spec.length}).wait());
          const wantLane = spec.expectLane;
          let invalid = false;
          try { await runtime.readTyped(destination); } catch (readError) { invalid = readError.code === 'INVALID_RESULT'; }
          const ok = error?.code === 'R005' && error.lane === wantLane && invalid && (spec.hostResolved ? error.hostResolved === true : error.hostResolved === undefined);
          record('atomic-fault', id, ok ? 'passed' : 'failed', {wantLane, gotCode: error?.code, gotLane: error?.lane, outputsInvalidAfterFault: invalid, hostResolved: error?.hostResolved === true});
          handles.forEach(handle => { try { runtime.dispose(handle); } catch { /* quarantined or invalid handles are released with the runtime */ } });
          // The runtime must remain usable: a clean follow-up submission succeeds.
          if (spec.bins > 0) {
            const clean = [await storage(runtime, 'u32', [0, 0, 0])];
            if (family.kernel !== 'atomic_histogram') clean.push(await storage(runtime, family.kernel.endsWith('i32') ? 'i32' : 'u32', [1, 2, 3]));
            clean.push(await storage(runtime, family.kernel.endsWith('i32') ? 'i32' : 'u32', [0, 0]));
            const after = await runtime.submitKernel({kernelPackage: kernel.kernelPackage, bindings: clean, parameters: [], length: 3}).wait();
            const wantAfter = family.kernel === 'atomic_histogram' ? [3, 0] : [6, 0];
            record('atomic-fault', `${id}/followup`, equalArrays([...(family.kernel.endsWith('i32') ? asSigned(after.value.outputs[0].bytes) : asWords(after.value.outputs[0].bytes))], wantAfter) ? 'passed' : 'failed', {});
          }
        } catch (error) { record('atomic-fault', id, 'failed', {error: `${error?.code ?? error?.name}: ${error?.message}`}); }
      }
    } finally { runtime.destroy(); }
  }

  // --- canaries: each comparison must be able to fail on the real device ---
  {
    const kernel = kernels.atomic_histogram, runtime = await GpuRuntime.create({kernelPackage: kernel.kernelPackage, budgetBytes});
    try {
      const length = 4099, bins = 7, indices = indicesFor('uniform', length, bins, 99);
      const want = new Uint32Array(bins); for (const index of indices) want[index]++;
      const handles = [await storage(runtime, 'u32', indices), await storage(runtime, 'u32', new Array(bins).fill(0))];
      // Dropped-lane canary: one lane fewer than the data holds must leave exactly the last index's bin one short.
      const dropped = await runtime.submitKernel({kernelPackage: kernel.kernelPackage, bindings: handles, parameters: [], length: length - 1}).wait();
      const diff = firstDifference([...asWords(dropped.value.outputs[0].bytes)], [...want]);
      record('canary', 'dropped-lane-detected', diff && diff.index === indices[length - 1] && diff.want - diff.got === 1 ? 'passed' : 'failed', {diff});
      // Corrupted-reference canary: a reference off by one in one bin must be reported as a difference.
      const tampered = want.slice(); tampered[0]++;
      record('canary', 'tampered-reference-detected', firstDifference([...asWords(dropped.value.outputs[0].bytes)], [...tampered]) !== null ? 'passed' : 'failed', {});
    } finally { runtime.destroy(); }
  }

  // --- tensor.histogram packages ---
  let runtime;
  try {
    for (const spec of scenarios.histogram) {
      const id = `tensor.histogram/${spec.id}`;
      try {
        const bytes = new Uint8Array(await (await fetch(spec.package)).arrayBuffer());
        const histogramPackage = await loadHistogramPackage(bytes, {sha256: spec.sha256});
        runtime ??= await GpuRuntime.create({histogramPackage, budgetBytes, maxKernelPackages: 128});
        const indices = Array.from(indicesFor(spec.distribution, spec.length, Math.max(1, spec.bins), spec.seed));
        for (const [position, value] of spec.plant ?? []) indices[position] = value;
        const indexHandle = await storage(runtime, 'u32', indices);
        const countsHandle = await storage(runtime, 'u32', new Array(spec.bins).fill(0xdeadbeef));
        const {value: outcome, ms} = await timed(async () => { try { return {result: await runtime.submitHistogram({histogramPackage, bindings: [indexHandle, countsHandle]}).wait()}; } catch (caught) { return {error: caught}; } });
        const {result, error} = outcome;
        let wantFault = null;
        for (let i = 0; i < indices.length; i++) if (indices[i] >= spec.bins) { wantFault = i; break; }
        if (wantFault !== null) {
          let invalid = false;
          try { await runtime.readTyped(countsHandle); } catch (readError) { invalid = readError.code === 'INVALID_RESULT' || spec.bins === 0; }
          record('histogram-fault', id, error?.code === 'HISTOGRAM_FAULT' && error.logicalIndex === wantFault && error.faultClass === 'BinOutOfRange' && (spec.bins === 0 ? error.hostResolved === true : error.hostResolved === undefined) && invalid ? 'passed' : 'failed',
            {wantFault, gotCode: error?.code, gotIndex: error?.logicalIndex, hostResolved: error?.hostResolved === true, outputsInvalidAfterFault: invalid, length: spec.length, bins: spec.bins});
        } else {
          const want = new Uint32Array(spec.bins); for (const index of indices) want[index]++;
          const got = result ? asWords(result.value.outputs[0].bytes) : new Uint32Array();
          const diff = firstDifference([...got], [...want]);
          record('histogram', id, !error && !diff && got.length === spec.bins ? 'passed' : 'failed', {length: spec.length, bins: spec.bins, distribution: spec.distribution, ms, ...(diff ? {diff} : {}), ...(error ? {error: `${error.code}: ${error.message}`} : {})});
        }
        runtime.dispose(indexHandle); try { runtime.dispose(countsHandle); } catch { /* invalid after a fault */ }
      } catch (error) { record('histogram', id, 'failed', {error: `${error?.code ?? error?.name}: ${error?.message}`}); }
    }
  } finally { runtime?.destroy(); }
  return {adapter, rows, counts, refusals, ran: true};
}

try {
  const report = await main();
  await post({ok: true, page: {userAgent: navigator.userAgent, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows, counts, refusals}});
}
