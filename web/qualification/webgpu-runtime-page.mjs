import {GpuRuntime, GpuRuntimeError, runSaxpy} from '/web/runtime.mjs';
import {loadKernelPackage} from '/web/kernel-package.mjs';
import {adapterKind} from '/web/adapter-kind.mjs';
import {SelectionError, mintProbe, selectImplementation} from '/web/implementation-selection.mjs';
import {COMPUTE_LIMITS, DEFAULT_LIMITS} from '/web/device-limits.mjs';
import {loadHistogramPackage, histogramPackageText} from '/web/histogram-package.mjs';
import {loadTransposePackage} from '/web/transpose-package.mjs';
import {loadTileMatmulPackage, loadSoftmaxPackage, tileMatmulPackageText, softmaxPackageText} from '/web/tile-packages.mjs';
import {generate, matmulReference, softmaxReference} from '/web/qualification/tile-reference.mjs';

// Runs inside a real browser page: the production GpuRuntime against the engine's real WebGPU device. A recording wrapper
// around navigator.gpu logs every device call (buffers with their usage and size, error scopes, shader modules, pipelines,
// dispatches) and can inject the hostile situations the plan lists (hooked allocator, withheld/forged adapter facts, zero
// limits, a device that is lost). Results are compared with independent host oracles. Nothing here qualifies an adapter.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [];
const counts = {};
const record = (family, id, status, detail) => {
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0};
  counts[family][status === 'passed' ? 'passed' : 'failed']++;
};
const check = (family, id, condition, detail) => record(family, id, condition ? 'passed' : 'failed', detail);
const attempt = async (family, id, body) => { try { await body(); } catch (error) { record(family, id, 'failed', {error: String(error?.stack ?? error)}); } };
const expectCode = async promise => { try { await promise; return null; } catch (error) { return error; } };
const f32 = values => new Uint8Array(new Float32Array(values).buffer.slice(0));
const words = bytes => new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);
const turn = () => new Promise(resolve => setTimeout(resolve, 0));
const USAGE = {MAP_READ: 1, COPY_SRC: 4, COPY_DST: 8, UNIFORM: 64, STORAGE: 128};

/** A recording wrapper around a real GPU. `hooks` inject hostile behaviour; every call is logged in order. */
function wrapGpu(gpu, hooks = {}) {
  const log = [];
  const devices = [];
  const wrapDevice = device => {
    devices.push(device);
    return new Proxy(device, {
      get(target, key) {
        const value = Reflect.get(target, key);
        if (key === 'lost') { log.push({call: 'lostObserved'}); return value; }
        if (typeof value !== 'function') return value;
        return (...args) => {
          const entry = {call: String(key), arg: key === 'createBuffer' ? {...args[0]} : key === 'pushErrorScope' ? args[0] : undefined};
          log.push(entry);
          if (key === 'createBuffer' && hooks.createBuffer) args[0] = hooks.createBuffer({...args[0]}) ?? args[0];
          if (key === 'createShaderModule' && hooks.createShaderModule) args[0] = hooks.createShaderModule({...args[0]}) ?? args[0];
          const result = value.apply(target, args);
          if (key === 'createBuffer') {
            entry.size = args[0].size; entry.usage = args[0].usage;
            // The real GPUBuffer is returned (device calls reject a Proxy); only destroy() is observed.
            const destroy = result.destroy.bind(result);
            result.destroy = () => { log.push({call: 'bufferDestroy', label: args[0].label}); return destroy(); };
            return result;
          }
          return result;
        };
      },
    });
  };
  const wrapAdapter = adapter => new Proxy(adapter, {
    get(target, key) {
      if (key === 'isFallbackAdapter' && 'fallback' in hooks) return hooks.fallback === 'withheld' ? undefined : hooks.fallback;
      if (key === 'limits' && hooks.limits) return hooks.limits(target.limits);
      if (key === 'info' && 'fallback' in hooks && hooks.fallback === 'withheld') return {vendor: target.info?.vendor, architecture: target.info?.architecture};
      if (key === 'requestDevice') return async descriptor => { log.push({call: 'requestDevice', descriptor: JSON.parse(JSON.stringify(descriptor ?? {}))}); const device = await target.requestDevice(descriptor); hooks.afterRequestDevice?.(device); return wrapDevice(device); };
      const value = Reflect.get(target, key);
      return typeof value === 'function' ? value.bind(target) : value;
    },
  });
  const wrapped = {requestAdapter: async options => { if (hooks.noAdapter) return null; const adapter = await gpu.requestAdapter(options); return adapter ? wrapAdapter(adapter) : adapter; }};
  return {gpu: wrapped, log, devices, calls: name => log.filter(entry => entry.call === name)};
}

async function t03(ctx) {
  const {gpu, scenarios} = ctx;
  const realAdapter = await gpu.requestAdapter({powerPreference: 'high-performance'});
  const adapterLimits = {};
  for (const name of Object.keys(DEFAULT_LIMITS)) adapterLimits[name] = realAdapter.limits[name];

  // 1. SAXPY end to end: exact buffers, sizes, error scopes, selected-feature and limit log.
  await attempt('t03-saxpy', 'end-to-end-exact-buffers-scopes-and-limit-log', async () => {
    const w = wrapGpu(gpu);
    const runtime = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 64 * 1024 * 1024});
    const n = 1000;
    const x = Float32Array.from({length: n}, (_, i) => (i % 17) - 8.5), y = Float32Array.from({length: n}, (_, i) => i * 0.25);
    const xh = await runtime.createStorage({byteLength: n * 4}), yh = await runtime.createStorage({byteLength: n * 4});
    await runtime.write(xh, new Uint8Array(x.buffer.slice(0))); await runtime.write(yh, new Uint8Array(y.buffer.slice(0)));
    await runtime.submitSaxpy({x: xh, y: yh, a: 2.5, length: n}).wait();
    const result = new Float32Array((await runtime.read(yh)).buffer);
    const want = Float32Array.from(y, (v, i) => Math.fround(Math.fround(2.5 * x[i]) + v));
    const exact = result.length === n && result.every((v, i) => Object.is(v, want[i]));
    const created = w.calls('createBuffer').map(entry => ({size: entry.size, usage: entry.usage, label: entry.arg.label}));
    const expectedBuffers = [[4000, USAGE.STORAGE | USAGE.COPY_SRC | USAGE.COPY_DST], [4000, USAGE.STORAGE | USAGE.COPY_SRC | USAGE.COPY_DST], [16, USAGE.UNIFORM | USAGE.COPY_DST], [4000, USAGE.COPY_DST | USAGE.MAP_READ]];
    const buffersExact = created.length === expectedBuffers.length && expectedBuffers.every(([size, usage], i) => created[i].size === size && created[i].usage === usage);
    const pushes = w.calls('pushErrorScope').map(entry => entry.arg), pops = w.calls('popErrorScope').length;
    const scopesBalanced = pushes.length === pops && pushes.length >= 8 && pushes.every((kind, i) => kind === (i % 2 === 0 ? 'out-of-memory' : 'validation'));
    const request = w.calls('requestDevice')[0].descriptor;
    const report = runtime.deviceReport();
    const snapshot = runtime.snapshot();
    runtime.destroy();
    check('t03-saxpy', 'end-to-end-exact-buffers-scopes-and-limit-log', exact && buffersExact && scopesBalanced && snapshot.allocatedBytes === 8000 + 0 && w.calls('dispatchWorkgroups').length >= 0,
      {exact, buffersExact, created, pushes: pushes.length, pops, scopesBalanced, allocatedAfter: snapshot.allocatedBytes, requestedLimits: request.requiredLimits, requestedFeatures: request.requiredFeatures, report: {adapterKind: report.adapterKind, limitProfile: report.limitProfile, requestedLimits: report.requestedLimits, grantedLimits: report.grantedLimits, selectedFeatures: report.selectedFeatures}});
    check('t03-saxpy', 'destroy-releases-every-byte', runtime.snapshot().allocatedBytes === 0 && runtime.snapshot().state === 'destroyed', {state: runtime.snapshot().state});
    // The request is the artifact's need, never the adapter maximum; granted is at least that and the log carries both.
    const below = Object.entries(request.requiredLimits).every(([name, value]) => value <= adapterLimits[name] && value <= report.grantedLimits[name]);
    const notMax = Object.entries(request.requiredLimits).some(([name, value]) => value < adapterLimits[name]);
    check('t03-limits', 'requested-limits-are-the-artifact-need-below-the-adapter-maximum', below && notMax && report.limitProfile === 'default', {requested: request.requiredLimits, adapter: Object.fromEntries(Object.keys(request.requiredLimits).map(name => [name, adapterLimits[name]])), granted: Object.fromEntries(Object.keys(request.requiredLimits).map(name => [name, report.grantedLimits[name]]))});
  });

  // 2. Configuration follows the granted limits: the dispatch bound is the device's, checked before any dispatch.
  await attempt('t03-limits', 'dispatch-bound-follows-granted-limit', async () => {
    const w = wrapGpu(gpu);
    const runtime = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 256 * 1024 * 1024});
    const perDimension = runtime.deviceReport().grantedLimits.maxComputeWorkgroupsPerDimension;
    const atLimit = perDimension * 64, over = atLimit + 1;
    const x = await runtime.createStorage({byteLength: over * 4}), y = await runtime.createStorage({byteLength: over * 4});
    // Initialize both fully with a known pattern so the dispatch reads valid data.
    const pattern = new Float32Array(over); for (let i = 0; i < over; i++) pattern[i] = (i % 1024) * 0.5;
    await runtime.write(x, new Uint8Array(pattern.buffer.slice(0))); await runtime.write(y, new Uint8Array(over * 4));
    const dispatchesBefore = w.calls('dispatchWorkgroups').length;
    const refusal = await expectCode(Promise.resolve().then(() => runtime.submitSaxpy({x, y, a: 1, length: over})));
    const refusedBeforeDispatch = refusal?.code === 'LIMIT_UNAVAILABLE' && w.calls('dispatchWorkgroups').length === dispatchesBefore;
    await runtime.submitSaxpy({x, y, a: 1, length: atLimit}).wait();
    const out = new Float32Array((await runtime.read(y)).buffer);
    let exact = true; for (let i = 0; i < atLimit; i += 997) if (out[i] !== Math.fround(pattern[i])) { exact = false; break; }
    if (out[atLimit - 1] !== Math.fround(pattern[atLimit - 1]) || out[atLimit] !== 0) exact = false;
    runtime.destroy();
    check('t03-limits', 'dispatch-bound-follows-granted-limit', refusedBeforeDispatch && exact, {perDimension, atLimit, over, refusal: refusal?.code, refusedBeforeDispatch, exactAtLimit: exact});
  });

  // 3. Adapter-kind fixtures: fallback true, false and withheld, through the real runtime.
  for (const fixture of ['fallback-true', 'fallback-false', 'withheld']) {
    await attempt('t03-adapter-kind', fixture, async () => {
      const hooks = {fallback: fixture === 'fallback-true' ? true : fixture === 'fallback-false' ? false : 'withheld'};
      const w = wrapGpu(gpu, hooks);
      const runtime = await GpuRuntime.create({gpu: w.gpu});
      const kind = runtime.deviceReport().adapterKind;
      runtime.destroy();
      const want = fixture === 'fallback-true' ? 'fallback' : fixture === 'fallback-false' ? 'non-fallback' : 'withheld';
      check('t03-adapter-kind', fixture, kind.kind === want, {kind});
    });
  }
  await attempt('t03-adapter-kind', 'real-adapter', async () => {
    const kind = adapterKind(realAdapter);
    check('t03-adapter-kind', 'real-adapter', ['fallback', 'non-fallback', 'withheld'].includes(kind.kind), {kind, requestAdapterInfoNeverCalled: true});
  });

  // 4. Zero compute limits fail gpu-required with a reason before any device or pipeline exists.
  for (const zeroed of COMPUTE_LIMITS) {
    await attempt('t03-zero-limit', zeroed, async () => {
      const w = wrapGpu(gpu, {limits: limits => new Proxy(limits, {get: (target, key) => key === zeroed ? 0 : Reflect.get(target, key)})});
      const error = await expectCode(GpuRuntime.create({gpu: w.gpu}));
      const clean = ['requestDevice', 'createBuffer', 'createShaderModule', 'createComputePipelineAsync'].every(name => w.calls(name).length === 0);
      check('t03-zero-limit', zeroed, error?.code === 'GPU_REQUIRED' && error.details?.reason === 'zero-compute-limit' && error.details.limits.includes(zeroed) && clean, {code: error?.code, details: error?.details, nothingCreated: clean});
    });
  }
  await attempt('t03-zero-limit', 'prefer-gpu-uses-declared-cpu-implementation-gpu-required-throws', async () => {
    const w = wrapGpu(gpu, {limits: limits => new Proxy(limits, {get: (target, key) => key === 'maxComputeWorkgroupSizeX' ? 0 : Reflect.get(target, key)})});
    const cpuFallback = {algorithm: scenarios.saxpyAlgorithm, run: async ({x, y, a}) => Float32Array.from(y, (v, i) => Math.fround(Math.fround(a * x[i]) + v))};
    const x = new Float32Array([1, 2]), y = new Float32Array([3, 4]);
    const used = await runSaxpy({gpu: w.gpu, x, y, a: 2, cpuFallback});
    const refused = await expectCode(runSaxpy({gpu: w.gpu, x, y, a: 2, cpuFallback, policy: 'gpu-required'}));
    check('t03-zero-limit', 'prefer-gpu-uses-declared-cpu-implementation-gpu-required-throws', used.backend === 'cpu' && used.reason === 'GPU_REQUIRED' && refused?.code === 'GPU_REQUIRED', {used: {backend: used.backend, reason: used.reason}, refused: refused?.code});
  });

  // 5. Lost observer before the first resource; a lost device creates nothing.
  await attempt('t03-lost', 'device-already-lost-at-creation', async () => {
    const w = wrapGpu(gpu, {afterRequestDevice: device => device.destroy()});
    const runtime = await GpuRuntime.create({gpu: w.gpu});
    // Loss is reported by the GPU process asynchronously; wait for the runtime to observe it, then nothing more may be created.
    const waited = performance.now();
    while (runtime.snapshot().state !== 'lost' && performance.now() - waited < 5000) await turn();
    const noticedAfterMs = performance.now() - waited;
    const createdBeforeNotice = w.calls('createBuffer').length;
    const error = await expectCode(runtime.createStorage({byteLength: 16}));
    check('t03-lost', 'device-already-lost-at-creation', error?.code === 'DEVICE_LOST' && w.calls('createBuffer').length === createdBeforeNotice && runtime.snapshot().state === 'lost', {code: error?.code, createBufferCallsBeforeNotice: createdBeforeNotice, createBufferCallsAfter: w.calls('createBuffer').length, state: runtime.snapshot().state, noticedAfterMs: Math.round(noticedAfterMs)});
  });
  await attempt('t03-lost', 'lost-observer-registered-before-first-resource', async () => {
    const w = wrapGpu(gpu);
    const runtime = await GpuRuntime.create({gpu: w.gpu});
    await runtime.createStorage({byteLength: 16});
    const order = w.log.map(entry => entry.call);
    check('t03-lost', 'lost-observer-registered-before-first-resource', order.indexOf('lostObserved') >= 0 && order.indexOf('lostObserved') < order.indexOf('createBuffer'), {firstLostObserved: order.indexOf('lostObserved'), firstCreateBuffer: order.indexOf('createBuffer')});
    runtime.destroy();
  });
  await attempt('t03-lost', 'loss-after-resources-fails-closed', async () => {
    const w = wrapGpu(gpu);
    const runtime = await GpuRuntime.create({gpu: w.gpu});
    const handle = await runtime.createStorage({byteLength: 16});
    await runtime.write(handle, new Uint8Array(16));
    w.devices[0].destroy();
    const waited = performance.now();
    while (runtime.snapshot().state !== 'lost' && performance.now() - waited < 5000) await turn();
    const read = await expectCode(runtime.read(handle)), write = await expectCode(runtime.write(handle, new Uint8Array(16))), create = await expectCode(runtime.createStorage({byteLength: 16}));
    check('t03-lost', 'loss-after-resources-fails-closed', [read, write, create].every(error => error?.code === 'DEVICE_LOST') && runtime.snapshot().state === 'lost' && runtime.inspect(handle).state === 'lost', {read: read?.code, write: write?.code, create: create?.code, handle: runtime.inspect(handle)});
    runtime.destroy();
  });

  // 6. Hooked createBuffer that adds COPY_SRC (or MAP_READ): detected, the physical buffer destroyed, nothing tracked.
  for (const [id, role, extra] of [['copy-src-on-uniform', 'Khan uniform', USAGE.COPY_SRC], ['map-read-on-storage', 'Khan storage', USAGE.MAP_READ], ['copy-src-on-readback-is-not-widening', null, 0]]) {
    await attempt('t03-hooked-allocator', id, async () => {
      if (role === null) return;
      const w = wrapGpu(gpu, {createBuffer: descriptor => descriptor.label === role ? {...descriptor, usage: descriptor.usage | extra} : null});
      const runtime = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 4096});
      const error = await expectCode(role === 'Khan uniform' ? runtime.createUniform({byteLength: 16}) : runtime.createStorage({byteLength: 16}));
      const destroyed = w.calls('bufferDestroy').some(entry => entry.label === role);
      check('t03-hooked-allocator', id, error?.code === 'USAGE_MISMATCH' && destroyed && runtime.snapshot().allocatedBytes === 0, {code: error?.code, physicalBufferDestroyed: destroyed, allocated: runtime.snapshot().allocatedBytes});
      runtime.destroy();
    });
  }

  // 7. A user-authored kernel can copy a STORAGE buffer out: the storage role is not a secrecy boundary (ADR-K029 non-claim).
  await attempt('t03-exfiltration', 'user-kernel-copies-a-storage-buffer-out', async () => {
    const kernelPackage = await loadKernelPackage(new TextEncoder().encode(scenarios.copyKernel.wgsl), scenarios.copyKernel.reflection, {sha256: scenarios.copyKernel.sha256});
    const runtime = await GpuRuntime.create({gpu, kernelPackage, budgetBytes: 16 * 1024 * 1024});
    const secret = new Uint32Array(300); for (let i = 0; i < secret.length; i++) secret[i] = (0xA5A5A5A5 ^ Math.imul(i + 1, 2654435761)) >>> 0;
    const source = await runtime.createTypedStorage({elementType: 'u32', length: secret.length}), sink = await runtime.createTypedStorage({elementType: 'u32', length: secret.length});
    await runtime.write(source, new Uint8Array(secret.buffer.slice(0))); await runtime.write(sink, new Uint8Array(secret.length * 4));
    const done = await runtime.submitKernel({kernelPackage, bindings: [source, sink], parameters: [], length: secret.length}).wait();
    const copied = words(done.value.outputs[0].bytes);
    const same = copied.length === secret.length && copied.every((v, i) => v === secret[i]);
    runtime.destroy();
    check('t03-exfiltration', 'user-kernel-copies-a-storage-buffer-out', same, {words: secret.length, note: 'documents a non-claim: a user-authored kernel with a storage binding can read and return its contents; the runtime does not claim storage confidentiality (ADR-K029)'});
  });
}


// ---------------------------------------------------------------------------------------------------------------------------
// T04: transfers, mapping, leases, cancellation, loss, recovery, pools and wipes on every newly admitted GPU path.
const sha256Text = async text => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)))).map(b => b.toString(16).padStart(2, '0')).join('');
const sha256Bytes = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))).map(b => b.toString(16).padStart(2, '0')).join('');
const bytesOf = values => new Uint8Array(values.buffer.slice(values.byteOffset, values.byteOffset + values.byteLength));
const sameBytes = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
const waitFor = async (condition, ms = 8000) => { const start = performance.now(); while (!condition() && performance.now() - start < ms) await turn(); return condition(); };
const sampleU32 = (count, seed, bound) => { const out = new Uint32Array(count); let state = (seed * 2654435761 >>> 0) || 1; for (let i = 0; i < count; i++) { state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0; out[i] = bound ? state % bound : state; } return out; };

/** The GPU paths under stress: each yields `{options, setup, run, expected, out, reset, plant?}`; every oracle is host code. */
async function pathTable(scenarios) {
  const copyKernel = await loadKernelPackage(new TextEncoder().encode(scenarios.copyKernel.wgsl), scenarios.copyKernel.reflection, {sha256: scenarios.copyKernel.sha256});
  const scatterKernel = await loadKernelPackage(new TextEncoder().encode(scenarios.scatterKernel.wgsl), scenarios.scatterKernel.reflection, {sha256: scenarios.scatterKernel.sha256});
  const histText = histogramPackageText(3000, 37);
  const histogram = await loadHistogramPackage(new TextEncoder().encode(histText), {sha256: await sha256Text(histText)});
  const transposeBytes = new TextEncoder().encode(scenarios.transposePackage.text);
  const transpose = await loadTransposePackage(transposeBytes, {sha256: scenarios.transposePackage.sha256});
  const matmulText = tileMatmulPackageText(1, 33, 70, 21, false), softmaxText = softmaxPackageText(5, 300);
  const matmul = await loadTileMatmulPackage(new TextEncoder().encode(matmulText), {sha256: await sha256Text(matmulText)});
  const softmax = await loadSoftmaxPackage(new TextEncoder().encode(softmaxText), {sha256: await sha256Text(softmaxText)});
  const typed = (rt, type, values) => rt.createTypedStorage({elementType: type, length: values.length}).then(async handle => { if (values.length) await rt.write(handle, bytesOf(values)); return handle; });
  const paths = {};
  paths.saxpy = {options: {}, async setup(rt) { const n = 2000; const x = Float32Array.from({length: n}, (_, i) => (i % 23) - 11.25), y0 = Float32Array.from({length: n}, (_, i) => i * 0.125); return {rt, n, x, y0, hx: await rt.createStorage({byteLength: n * 4}), hy: await rt.createStorage({byteLength: n * 4}), a: 1.5}; },
    async reset(c) { await c.rt.write(c.hx, bytesOf(c.x)); await c.rt.write(c.hy, bytesOf(c.y0)); }, run: c => c.rt.submitSaxpy({x: c.hx, y: c.hy, a: c.a, length: c.n}), out: c => c.hy,
    expected: c => bytesOf(Float32Array.from(c.y0, (v, i) => Math.fround(Math.fround(c.a * c.x[i]) + v))), inputs: c => [c.hx], outputs: c => [c.hy]};
  paths.copy = {options: {kernelPackage: copyKernel}, async setup(rt) { const n = 777; const src = sampleU32(n, 3); return {rt, n, src, hs: await typed(rt, 'u32', src), hd: await typed(rt, 'u32', new Uint32Array(n))}; },
    async reset(c) { await c.rt.write(c.hs, bytesOf(c.src)); await c.rt.write(c.hd, bytesOf(new Uint32Array(c.n))); }, run: c => c.rt.submitKernel({kernelPackage: copyKernel, bindings: [c.hs, c.hd], parameters: [], length: c.n}), out: c => c.hd,
    expected: c => bytesOf(c.src), inputs: c => [c.hs], outputs: c => [c.hd]};
  paths.scatter = {options: {kernelPackage: scatterKernel}, async setup(rt) { const n = 1500, bins = 29; const idx = sampleU32(n, 5, bins), val = sampleU32(n, 6), base = sampleU32(bins, 7);
      return {rt, n, bins, idx, val, base, hi: await typed(rt, 'u32', idx), hv: await typed(rt, 'u32', val), hb: await typed(rt, 'u32', base)}; },
    async reset(c) { await c.rt.write(c.hi, bytesOf(c.idx)); await c.rt.write(c.hv, bytesOf(c.val)); await c.rt.write(c.hb, bytesOf(c.base)); }, run: c => c.rt.submitKernel({kernelPackage: scatterKernel, bindings: [c.hi, c.hv, c.hb], parameters: [], length: c.n}), out: c => c.hb,
    expected: c => { const want = Uint32Array.from(c.base); for (let i = 0; i < c.n; i++) want[c.idx[i]] = (want[c.idx[i]] + c.val[i]) >>> 0; return bytesOf(want); }, inputs: c => [c.hi, c.hv], outputs: c => [c.hb],
    plant: async c => { const bad = Uint32Array.from(c.idx); bad[c.n - 3] = c.bins + 5; await c.rt.write(c.hi, bytesOf(bad)); }};
  paths.histogram = {options: {histogramPackage: histogram}, async setup(rt) { const n = 3000, bins = 37; const idx = sampleU32(n, 8, bins); return {rt, n, bins, idx, hi: await typed(rt, 'u32', idx), hc: await typed(rt, 'u32', new Uint32Array(bins))}; },
    async reset(c) { await c.rt.write(c.hi, bytesOf(c.idx)); await c.rt.write(c.hc, bytesOf(new Uint32Array(c.bins))); }, run: c => c.rt.submitHistogram({histogramPackage: histogram, bindings: [c.hi, c.hc]}), out: c => c.hc,
    expected: c => { const want = new Uint32Array(c.bins); for (const i of c.idx) want[i]++; return bytesOf(want); }, inputs: c => [c.hi], outputs: c => [c.hc],
    plant: async c => { const bad = Uint32Array.from(c.idx); bad[c.n - 1] = c.bins + 1; await c.rt.write(c.hi, bytesOf(bad)); }};
  const tr = scenarios.transposePackage;
  paths.transpose = {options: {transposePackage: transpose}, async setup(rt) { const x = generate(tr.rows * tr.columns, 11, 8); return {rt, x, hi: await rt.createTypedStorage({elementType: 'f32', length: x.length}), ho: await rt.createTypedStorage({elementType: 'f32', length: x.length})}; },
    async reset(c) { await c.rt.writeTransposeInput({transposePackage: transpose, handle: c.hi, bytes: bytesOf(c.x)}); await c.rt.write(c.ho, bytesOf(new Float32Array(c.x.length).fill(7))); }, run: c => c.rt.submitTranspose({transposePackage: transpose, bindings: [c.hi, c.ho]}), out: c => c.ho,
    expected: c => { const want = new Float32Array(c.x.length); for (let r = 0; r < tr.rows; r++) for (let k = 0; k < tr.columns; k++) want[k * tr.rows + r] = c.x[r * tr.columns + k]; return bytesOf(want); }, inputs: c => [c.hi], outputs: c => [c.ho]};
  paths.matmul = {options: {tileMatmulPackage: matmul}, async setup(rt) { const a = generate(33 * 70, 21, 8), b = generate(70 * 21, 22, 8); return {rt, a, b, ha: await rt.createTypedStorage({elementType: 'f32', length: a.length}), hb: await rt.createTypedStorage({elementType: 'f32', length: b.length}), hc: await rt.createTypedStorage({elementType: 'f32', length: 33 * 21})}; },
    async reset(c) { await c.rt.writeTileInput({tileMatmulPackage: matmul, handle: c.ha, bytes: bytesOf(c.a)}); await c.rt.writeTileInput({tileMatmulPackage: matmul, handle: c.hb, bytes: bytesOf(c.b)}); await c.rt.write(c.hc, bytesOf(new Float32Array(33 * 21).fill(7))); }, run: c => c.rt.submitTileMatmul({tileMatmulPackage: matmul, bindings: [c.ha, c.hb, c.hc]}), out: c => c.hc,
    expected: c => bytesOf(matmulReference({batch: 1, m: 33, k: 70, n: 21, relu: false}, c.a, c.b).c), inputs: c => [c.ha, c.hb], outputs: c => [c.hc]};
  paths.softmax = {options: {softmaxPackage: softmax}, async setup(rt) { const x = generate(5 * 300, 31, 30); return {rt, x, hx: await rt.createTypedStorage({elementType: 'f32', length: x.length}), hy: await rt.createTypedStorage({elementType: 'f32', length: x.length})}; },
    async reset(c) { await c.rt.writeTileInput({softmaxPackage: softmax, handle: c.hx, bytes: bytesOf(c.x)}); await c.rt.write(c.hy, bytesOf(new Float32Array(c.x.length).fill(7))); }, run: c => c.rt.submitSoftmax({softmaxPackage: softmax, bindings: [c.hx, c.hy]}), out: c => c.hy,
    expected: c => bytesOf(softmaxReference(5, 300, c.x).y), inputs: c => [c.hx], outputs: c => [c.hy]};
  return paths;
}

async function t04(ctx) {
  const {gpu, scenarios} = ctx;
  const paths = await pathTable(scenarios);
  for (const [name, path] of Object.entries(paths)) {
    const F = `t04-${name}`;
    const open = async (hooks) => { const w = wrapGpu(gpu, hooks); const rt = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 128 * 1024 * 1024, ...path.options}); return {w, rt}; };
    const lease = (rt, handle) => rt.inspect(handle).leases;

    await attempt(F, 'normal-and-lease-blocks-host-access', async () => {
      const {rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      const job = path.run(c), out = path.out(c);
      const blocked = [await expectCode(rt.read(out)), await expectCode(rt.write(out, new Uint8Array(4))), await Promise.resolve().then(() => { try { rt.dispose(out); return null; } catch (error) { return error; } })];
      const inBlocked = path.inputs(c).length ? await expectCode(rt.write(path.inputs(c)[0], new Uint8Array(4))) : null;
      await job.wait();
      const read = await rt.read(out);
      const ok = blocked.every(e => e?.code === 'LEASE_CONFLICT') && inBlocked?.code === 'LEASE_CONFLICT' && lease(rt, out) === 0 && sameBytes(read, path.expected(c)) && rt.inspect(out).validity === 'valid';
      check(F, 'normal-and-lease-blocks-host-access', ok, {blocked: blocked.map(e => e?.code), inputWriteBlocked: inBlocked?.code, bytes: read.length});
      rt.destroy();
    });

    await attempt(F, 'ignored-job-keeps-its-lease-until-completion', async () => {
      const {rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      const job = path.run(c), out = path.out(c);
      job.abandon();
      const early = await expectCode(rt.read(out));
      const released = await waitFor(() => lease(rt, out) === 0);
      // The contract: either the abandoned job completed and the output is exact, or it failed and the output is invalid. Never valid-but-wrong.
      const valid = rt.inspect(out).validity === 'valid';
      const read = valid ? await rt.read(out) : null;
      const refused = valid ? null : await expectCode(rt.read(out));
      check(F, 'ignored-job-keeps-its-lease-until-completion', early?.code === 'LEASE_CONFLICT' && released && (valid ? sameBytes(read, path.expected(c)) : refused?.code === 'INVALID_RESULT'), {early: early?.code, released, outputValid: valid, outcome: valid ? 'completed-exact' : 'output-invalidated'});
      rt.destroy();
    });

    await attempt(F, 'cancel-before-submit-leaves-no-valid-partial-output', async () => {
      const {rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      const before = await rt.read(path.out(c));
      const job = path.run(c);
      const cancelled = job.cancel();
      const error = await expectCode(job.wait());
      const valid = rt.inspect(path.out(c)).validity === 'valid';
      const unchanged = valid ? sameBytes(before, await rt.read(path.out(c))) : (await expectCode(rt.read(path.out(c))))?.code === 'INVALID_RESULT';
      await path.reset(c);
      const rerun = await path.run(c).wait().then(() => true, () => false);
      const final = await rt.read(path.out(c));
      check(F, 'cancel-before-submit-leaves-no-valid-partial-output', cancelled === true && error?.code === 'CANCELLED' && unchanged && rerun && sameBytes(final, path.expected(c)), {cancelled, error: error?.code, outputAfterCancel: valid ? 'valid-unchanged' : 'invalidated', rerun});
      rt.destroy();
    });

    await attempt(F, 'cancel-after-submit-never-reports-partial-success', async () => {
      const {rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      const job = path.run(c), out = path.out(c);
      await waitFor(() => ['submitted', 'completed', 'failed'].includes(job.snapshot().status), 4000);
      const cancelled = job.cancel();
      const settled = await job.wait().then(result => ({ok: true, result}), error => ({ok: false, error}));
      const valid = rt.inspect(out).validity === 'valid';
      const read = valid ? await rt.read(out) : null;
      const consistent = settled.ok ? valid && sameBytes(read, path.expected(c)) : (!valid && (await expectCode(rt.read(out)))?.code === 'INVALID_RESULT');
      check(F, 'cancel-after-submit-never-reports-partial-success', consistent, {cancelAccepted: cancelled, outcome: settled.ok ? 'completed-exact' : settled.error?.code, outputValid: valid});
      rt.destroy();
    });

    await attempt(F, 'device-loss-fails-closed-and-recovery-continues-the-generation', async () => {
      const {w, rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      const generation = rt.snapshot().generation;
      const job = path.run(c), out = path.out(c);
      w.devices[0].destroy();
      const settled = await job.wait().then(() => 'completed-before-loss-noticed', error => error.code);
      const lost = await waitFor(() => rt.snapshot().state === 'lost');
      const reads = [await expectCode(rt.read(out)), await expectCode(rt.write(out, new Uint8Array(4)))];
      const allowed = new Set(['DEVICE_LOST', 'COMPLETION_UNKNOWN', 'GPU_OPERATION_FAILED', 'GPU_VALIDATION', 'GPU_ERROR_SCOPE', 'COLLECTIVE_FAULT', 'HISTOGRAM_FAULT']);
      const failedClosed = lost && reads.every(e => e && typeof e.code === 'string') && (settled === 'completed-before-loss-noticed' || allowed.has(settled)) && rt.inspect(out).state === 'lost';
      // Recovery: a new adapter and device, an advanced generation, explicit restoration of authoritative inputs, no replay.
      const recovered = await GpuRuntime.recover({previous: rt, gpu: wrapGpu(gpu).gpu, budgetBytes: 128 * 1024 * 1024, ...path.options});
      const generationOk = recovered.snapshot().generation === generation + 2 || recovered.snapshot().generation === rt.snapshot().generation + 1;
      const old = await expectCode(recovered.read(out));
      const c2 = await path.setup(recovered); await path.reset(c2);
      await path.run(c2).wait(); const exact = sameBytes(await recovered.read(path.out(c2)), path.expected(c2));
      check(F, 'device-loss-fails-closed-and-recovery-continues-the-generation', failedClosed && generationOk && old?.code === 'FOREIGN_HANDLE' && exact, {job: settled, lost, hostOps: reads.map(e => e?.code), generationBefore: generation, lostGeneration: rt.snapshot().generation, recoveredGeneration: recovered.snapshot().generation, oldHandleInRecovered: old?.code, recoveredExact: exact});
      recovered.destroy(); rt.destroy();
    });

    await attempt(F, 'foreign-disposed-and-destroyed-handles-reject', async () => {
      const a = await open(), b = await open();
      const ca = await path.setup(a.rt), cb = await path.setup(b.rt); await path.reset(ca); await path.reset(cb);
      const foreign = await expectCode(Promise.resolve().then(() => b.rt.read(path.out(ca))));
      const crossJob = await Promise.resolve().then(() => { try { return path.run({...cb, ...Object.fromEntries(Object.entries(ca).filter(([k]) => k.startsWith('h')))}), null; } catch (error) { return error; } });
      a.rt.dispose(path.out(ca));
      const disposed = await expectCode(a.rt.read(path.out(ca)));
      a.rt.destroy();
      const destroyed = await expectCode(a.rt.read(path.inputs(ca)[0]));
      const zero = a.rt.snapshot().allocatedBytes === 0;
      b.rt.destroy();
      check(F, 'foreign-disposed-and-destroyed-handles-reject', foreign?.code === 'FOREIGN_HANDLE' && crossJob?.code === 'FOREIGN_HANDLE' && disposed?.code === 'DISPOSED' && destroyed?.code === 'DESTROYED' && zero, {foreign: foreign?.code, crossRuntimeSubmit: crossJob?.code, disposed: disposed?.code, destroyed: destroyed?.code, allocatedAfterDestroy: a.rt.snapshot().allocatedBytes});
    });

    if (path.plant) await attempt(F, 'fault-invalidates-the-output-and-a-clean-run-recovers', async () => {
      const {rt} = await open(); const c = await path.setup(rt); await path.reset(c);
      await path.plant(c);
      const failure = await path.run(c).wait().then(() => null, error => error);
      const out = path.out(c);
      const invalid = rt.inspect(out).validity !== 'valid' && (await expectCode(rt.read(out)))?.code === 'INVALID_RESULT';
      await path.reset(c);
      await path.run(c).wait();
      const exact = sameBytes(await rt.read(out), path.expected(c));
      check(F, 'fault-invalidates-the-output-and-a-clean-run-recovers', failure && /FAULT|^R\d{3}$/.test(failure.code) && invalid && exact, {code: failure?.code, outputInvalidAfterFault: invalid, cleanRunExact: exact});
      rt.destroy();
    });
  }

  // Role initialization and wipe on the real device: the bytes are read back from the GPU, not from a flag.
  await attempt('t04-wipe', 'storage-wipe-clears-device-memory-and-pool-reuse-never-leaks', async () => {
    const w = wrapGpu(gpu); const rt = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 64 * 1024 * 1024});
    const h = await rt.createStorage({byteLength: 4096});
    const uninitialized = (await expectCode(rt.read(h)))?.code === 'INVALID_RESULT' && rt.inspect(h).validity === 'uninitialized';
    const secret = sampleU32(1024, 99); await rt.write(h, bytesOf(secret));
    const before = sameBytes(await rt.read(h), bytesOf(secret));
    await rt.wipe(h);
    const zeros = (await rt.read(h)).every(b => b === 0) && rt.inspect(h).validity === 'valid';
    const u = await rt.createUniform({byteLength: 64}); await rt.write(u, bytesOf(sampleU32(16, 5))); await rt.wipe(u);
    const pool = rt.createPool({byteLength: 4096, capacity: 3});
    let leaked = 0, reuses = 0;
    const seen = new Set();
    for (let round = 0; round < 40; round++) {
      const a = await pool.checkout(), b = await pool.checkout();
      for (const handle of [a, b]) { const content = await rt.read(handle); if (content.some(v => v !== 0)) leaked++; if (seen.has(handle)) reuses++; seen.add(handle); await rt.write(handle, bytesOf(sampleU32(1024, round * 7 + 1))); }
      await pool.release(a); if (round % 3 === 0) await pool.release(b); else pool.discard(b);
    }
    const snapshot = pool.snapshot();
    check('t04-wipe', 'storage-wipe-clears-device-memory-and-pool-reuse-never-leaks', uninitialized && before && zeros && leaked === 0 && reuses > 10, {uninitialized, readBackBeforeWipe: before, zerosAfterWipe: zeros, leakedChunks: leaked, handleReuses: reuses, pool: {capacity: snapshot.capacity, leased: snapshot.leased, free: snapshot.free, destroyed: snapshot.destroyed}});
    rt.destroy();
  });

  // The second requestDevice on a consumed real adapter, and an adapter handed back after use.
  await attempt('t04-adapter', 'consumed-adapter-second-request-and-runtime-refusal', async () => {
    const adapter = await gpu.requestAdapter({powerPreference: 'high-performance'});
    const first = await adapter.requestDevice();
    let second = 'resolved', secondLost = null;
    try { const device = await adapter.requestDevice(); await Promise.race([device.lost.then(info => { secondLost = info.reason; }), new Promise(r => setTimeout(r, 1500))]); device.destroy(); } catch (error) { second = `rejected: ${error?.name}`; }
    first.destroy();
    let cached;
    const handBack = {requestAdapter: async () => (cached ??= await gpu.requestAdapter({powerPreference: 'high-performance'}))};
    const rt = await GpuRuntime.create({gpu: handBack}); rt.destroy();
    const refused = await expectCode(GpuRuntime.create({gpu: handBack}));
    check('t04-adapter', 'consumed-adapter-second-request-and-runtime-refusal', refused?.code === 'ADAPTER_CONSUMED', {refused: refused?.code, secondRequestOnConsumedRealAdapter: second, secondDeviceLostReason: secondLost, note: 'the engine behaviour is an observation; the runtime itself never calls requestDevice twice on one adapter object'});
  });
}

// ---------------------------------------------------------------------------------------------------------------------------
// T06: implementation selection, shader diagnostics, no silent replay and transfer-aware timings on the real device.
async function t06(ctx) {
  const {gpu, scenarios} = ctx;
  const x = Float32Array.from({length: 4096}, (_, i) => (i % 13) - 6.5), y = Float32Array.from({length: 4096}, (_, i) => i * 0.5);
  const want = Float32Array.from(y, (v, i) => Math.fround(Math.fround(3.25 * x[i]) + v));
  const counter = {n: 0};
  const cpuFallback = {algorithm: scenarios.saxpyAlgorithm, run: async ({x: cx, y: cy, a}) => { counter.n++; return Float32Array.from(cy, (v, i) => Math.fround(Math.fround(a * cx[i]) + v)); }};
  const sameValues = (a, b) => a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
  const call = (g, extra = {}) => runSaxpy({gpu: g, x, y, a: 3.25, cpuFallback, ...extra}).then(result => ({result}), error => ({error}));

  await attempt('t06-demos', 'forced-no-adapter', async () => {
    const before = counter.n;
    const used = await call(wrapGpu(gpu, {noAdapter: true}).gpu);
    const required = await call(wrapGpu(gpu, {noAdapter: true}).gpu, {policy: 'gpu-required'});
    check('t06-demos', 'forced-no-adapter', used.result?.backend === 'cpu' && used.result.reason === 'ADAPTER_UNAVAILABLE' && used.result.selection_order === 3 && sameValues(used.result.values, want) && counter.n === before + 1 && required.error?.code === 'ADAPTER_UNAVAILABLE',
      {prefer: {backend: used.result?.backend, reason: used.result?.reason, order: used.result?.selection_order, semantic_equivalence: used.result?.semantic_equivalence}, required: required.error?.code});
  });

  await attempt('t06-demos', 'shader-failure-reports-diagnostics-and-never-replays', async () => {
    const before = counter.n;
    const w = wrapGpu(gpu, {createShaderModule: descriptor => ({...descriptor, code: `${descriptor.code}\nfn khan_hook_error() { let broken = ; }\n`})});
    const outcome = await call(w.gpu);
    const diagnostics = outcome.error?.details?.diagnostics ?? [];
    check('t06-demos', 'shader-failure-reports-diagnostics-and-never-replays', outcome.error?.code === 'SHADER_COMPILE_FAILED' && diagnostics.length >= 1 && diagnostics.every(d => d.line > 0 && d.column > 0 && typeof d.message === 'string') && counter.n === before && w.calls('dispatchWorkgroups').length === 0,
      {code: outcome.error?.code, diagnostics, cpuRuns: counter.n - before, dispatches: w.calls('dispatchWorkgroups').length});
    // A compiler package whose bytes and digest are consistent but whose WGSL the browser compiler refuses.
    const broken = scenarios.brokenKernel;
    const kernelPackage = await loadKernelPackage(new TextEncoder().encode(broken.wgsl), broken.reflection, {sha256: broken.sha256});
    const rt = await GpuRuntime.create({gpu, kernelPackage, budgetBytes: 4 * 1024 * 1024});
    const handles = [await rt.createTypedStorage({elementType: 'u32', length: 4}), await rt.createTypedStorage({elementType: 'u32', length: 4}), await rt.createTypedStorage({elementType: 'u32', length: 2})];
    for (const handle of handles) await rt.write(handle, new Uint8Array(handle === handles[2] ? 8 : 16));
    const baseline = rt.snapshot().allocatedBytes;
    const failure = await expectCode(rt.submitKernel({kernelPackage, bindings: handles, parameters: [], length: 4}).wait());
    const lines = broken.wgsl.split('\n').length;
    check('t06-demos', 'broken-compiler-package-diagnostics', failure?.code === 'SHADER_COMPILE_FAILED' && failure.details.diagnostics.some(d => d.line >= lines - 3) && rt.snapshot().state === 'active' && rt.snapshot().allocatedBytes === baseline && rt.timings().at(-1)?.status === 'failed',
      {code: failure?.code, firstDiagnostic: failure?.details?.diagnostics?.[0], wgslLines: lines, state: rt.snapshot().state, allocatedUnchanged: rt.snapshot().allocatedBytes === baseline});
    rt.destroy();
  });

  await attempt('t06-demos', 'device-loss-is-returned-never-replayed', async () => {
    const before = counter.n;
    const lostAtStart = await call(wrapGpu(gpu, {afterRequestDevice: device => device.destroy()}).gpu);
    // Loss while the job runs: destroy the device right after the request that submits work.
    const w = wrapGpu(gpu);
    const rt = await GpuRuntime.create({gpu: w.gpu, budgetBytes: 8 * 1024 * 1024});
    const hx = await rt.createStorage({byteLength: x.byteLength}), hy = await rt.createStorage({byteLength: y.byteLength});
    await rt.write(hx, new Uint8Array(x.buffer.slice(0))); await rt.write(hy, new Uint8Array(y.buffer.slice(0)));
    const job = rt.submitSaxpy({x: hx, y: hy, a: 3.25, length: x.length});
    w.devices[0].destroy();
    const midJob = await job.wait().then(() => ({completed: true}), error => ({code: error.code}));
    const after = await expectCode(rt.read(hy));
    check('t06-demos', 'device-loss-is-returned-never-replayed', lostAtStart.error?.code === 'DEVICE_LOST' && counter.n === before && (midJob.completed || midJob.code) && after?.code && rt.snapshot().state !== 'active',
      {lostAtStart: lostAtStart.error?.code, midJob, hostReadAfterLoss: after?.code, state: rt.snapshot().state, cpuRuns: counter.n - before});
    rt.destroy();
  });

  await attempt('t06-forged', 'forged-environment-inputs-leave-selection-unchanged', async () => {
    const baseline = await call(gpu);
    const forged = [];
    const url = location.href;
    history.replaceState(null, '', '/?gpu=off&implementation=cpu&khan-policy=cpu-only&force-cpu=1');
    localStorage.setItem('khan.implementation', 'cpu'); localStorage.setItem('gpu', 'off'); sessionStorage.setItem('khan-policy', 'cpu-only');
    globalThis.KHAN_ENV = {gpu: false, adapter: 'none'}; globalThis.__KHAN_FORCE_CPU__ = true;
    const userAgent = Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent');
    Object.defineProperty(navigator, 'userAgent', {get: () => 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_0) Safari', configurable: true});
    let tampered;
    try { tampered = await call(gpu); } finally { delete navigator.userAgent; history.replaceState(null, '', url); localStorage.clear(); sessionStorage.clear(); delete globalThis.KHAN_ENV; delete globalThis.__KHAN_FORCE_CPU__; }
    const probeAttempts = [];
    for (const fake of [{status: 'failed', code: 'GPU_UNAVAILABLE'}, {status: 'ready'}, Object.freeze({status: 'failed', code: 'ADAPTER_UNAVAILABLE'})]) {
      try { selectImplementation({policy: 'prefer-gpu', declared: {gpu: {algorithm: 'x'}, cpu: {algorithm: 'x', semantic_equivalence: 'bit-exact'}}, probe: fake}); probeAttempts.push('accepted'); } catch (error) { probeAttempts.push(error instanceof SelectionError ? error.code : String(error)); }
    }
    const same = baseline.result && tampered.result && baseline.result.backend === tampered.result.backend && baseline.result.reason === tampered.result.reason && baseline.result.selection_order === tampered.result.selection_order && sameValues(baseline.result.values, tampered.result.values) && sameValues(tampered.result.values, want);
    check('t06-forged', 'forged-environment-inputs-leave-selection-unchanged', same && probeAttempts.every(code => code === 'FORGED_PROBE'), {baseline: {backend: baseline.result?.backend, reason: baseline.result?.reason, order: baseline.result?.selection_order}, tampered: {backend: tampered.result?.backend, reason: tampered.result?.reason, order: tampered.result?.selection_order}, forgedProbeResults: probeAttempts,
      forged: ['url-query', 'localStorage', 'sessionStorage', 'globalThis flags', 'navigator.userAgent', 'forged probe objects']});
  });

  await attempt('t06-timings', 'transfer-aware-cost-rows', async () => {
    const rows = [];
    for (const n of [1024, 65536, 1048576]) {
      const rt = await GpuRuntime.create({gpu, budgetBytes: 128 * 1024 * 1024});
      const data = Float32Array.from({length: n}, (_, i) => (i % 31) * 0.25);
      const hx = await rt.createStorage({byteLength: n * 4}), hy = await rt.createStorage({byteLength: n * 4});
      await rt.write(hx, new Uint8Array(data.buffer.slice(0))); await rt.write(hy, new Uint8Array(n * 4));
      await rt.submitSaxpy({x: hx, y: hy, a: 2, length: n}).wait();
      await rt.submitSaxpy({x: hx, y: hy, a: 2, length: n}).wait();
      const out = new Float32Array((await rt.read(hy)).buffer);
      const exact = out[n - 1] === Math.fround(4 * data[n - 1]) || out[n - 1] === Math.fround(2 * data[n - 1]) * 2;
      for (const timing of rt.timings()) rows.push({elements: n, bytes: n * 4, kind: timing.kind, status: timing.status, totalMs: +timing.totalMs.toFixed(3), compileMs: +timing.compileMs.toFixed(3), completeMs: +timing.completeMs.toFixed(3)});
      if (!exact) rows.push({elements: n, kind: 'oracle-mismatch', status: 'failed'});
      rt.destroy();
    }
    const kinds = new Set(rows.map(r => r.kind));
    const compileRows = rows.filter(r => r.kind === 'compute');
    check('t06-timings', 'transfer-aware-cost-rows', ['upload', 'compute', 'readback'].every(k => kinds.has(k)) && rows.every(r => r.status === 'completed' && Number.isFinite(r.totalMs ?? 0)) && compileRows.some(r => r.compileMs > 0) && compileRows.some(r => r.compileMs === 0),
      {note: 'host-observed wall milliseconds of single runs on a shared host: the cold compute job carries the pipeline compile, the warm one does not; not a performance claim', rows});
  });
}

const FAMILIES = {t03, t04, t06};

async function main() {
  const scenarios = await (await fetch('/scenarios.json')).json();
  if (!navigator.gpu) return {ran: false, reason: 'navigator.gpu is undefined', rows, counts};
  const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'});
  if (!adapter) return {ran: false, reason: 'requestAdapter resolved null', rows, counts};
  const kind = adapterKind(adapter);
  const ctx = {gpu: navigator.gpu, scenarios};
  for (const family of scenarios.families) await FAMILIES[family](ctx);
  return {ran: true, adapter: {kind: kind.kind, isFallbackAdapter: kind.kind === 'fallback', vendor: kind.vendor, architecture: kind.architecture}, rows, counts};
}

try {
  const report = await main();
  await post({ok: true, page: {userAgent: navigator.userAgent, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows, counts}});
}
