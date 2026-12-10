// P012-T06 measurement runner. Runs the frozen promotion workloads through every execution
// mode that supports them, in Node or a real browser, and returns raw observations only.
// It decides nothing: preregistration, admission, bootstrap statistics and verdicts belong to
// khan/tools/vm_promotion.py. Every invocation is checked against the independent oracle in the
// corpus manifest; a wrong or incomplete result becomes a failed row, never a timing.
import {GpuRuntime} from '../../web/runtime.mjs';
import {loadKernelPackage} from '../../web/kernel-package.mjs';
import {createSession} from './loader.mjs';
import {createGpuVmSession, loadGpuVmPackage} from './gpu-host.mjs';

export const ARMS = Object.freeze(['compiled-wasm', 'cpu-vm', 'compiled-wgsl', 'gpu-vm-switch', 'gpu-vm-select']);

const now = () => Math.round(performance.now() * 1e6);
const sum32 = values => values.reduce((total, value) => (total + value) >>> 0, 0);
const hex = buffer => Array.from(new Uint8Array(buffer), b => b.toString(16).padStart(2, '0')).join('');
const sha256 = async bytes => hex(await crypto.subtle.digest('SHA-256', bytes));

/** Timer facts, measured in the running engine. */
export function probeTimer() {
  const steps = []; let last = performance.now();
  for (let i = 0; i < 20000; i++) { const t = performance.now(); if (t > last) steps.push(t - last); last = t; }
  if (!steps.length) throw new Error('timer did not advance');
  const minimum = Math.min(...steps) * 1e6;
  return {clock: 'performance.now', observed_min_positive_step_ns: Math.round(minimum), effective_resolution_ns: Math.max(1, Math.round(minimum)),
    positive_steps: steps.length, method: 'minimum positive observed step of consecutive performance.now() calls; includes clock-call cost'};
}

/** WebGPU availability is a measured fact of this environment, not an assumption. */
export async function probeWebGpu(gpu = globalThis.navigator?.gpu) {
  if (!gpu) return {available: false, reason: 'navigator.gpu is undefined in this engine'};
  let adapter;
  try { adapter = await gpu.requestAdapter({powerPreference: 'high-performance'}); }
  catch (error) { return {available: false, reason: `requestAdapter rejected: ${error}`}; }
  if (!adapter) return {available: false, reason: 'requestAdapter returned null'};
  const info = adapter.info ?? {};
  const limits = {}; for (const key of ['maxStorageBufferBindingSize', 'maxBufferSize', 'maxComputeWorkgroupsPerDimension', 'maxComputeInvocationsPerWorkgroup', 'maxStorageBuffersPerShaderStage'])
    if (key in adapter.limits) limits[key] = adapter.limits[key];
  return {available: true, isFallbackAdapter: adapter.isFallbackAdapter === true || info.isFallbackAdapter === true,
    vendor: info.vendor ?? '', architecture: info.architecture ?? '', device: info.device ?? '', description: info.description ?? '',
    features: [...adapter.features].sort(), limits};
}

class Unsupported extends Error {}

/** Loads every artifact once. `fetchBytes(name)` is the only I/O the runner performs. */
export async function loadCorpus(fetchBytes) {
  const decode = new TextDecoder();
  const manifest = JSON.parse(decode.decode(await fetchBytes('promotion-corpus.json')));
  const host = JSON.parse(decode.decode(await fetchBytes('common32-wasm-v1.json')));
  const wgsl = JSON.parse(decode.decode(await fetchBytes('compiled-wgsl.json')));
  const wasm = JSON.parse(decode.decode(await fetchBytes('compiled-wasm.json')));
  return {manifest, host, wgsl, wasm, fetchBytes, decode};
}

const program = (corpus, workload, shape) => corpus.manifest.programs.find(p => p.workload === workload && p.shape === shape);
const workloadInfo = (corpus, workload) => corpus.manifest.workloads.find(w => w.id === workload);

/** Compiled Wasm: the Khan scalar program built by `khan build --target wasm32-web`. */
async function bindCompiledWasm(corpus, workload) {
  const info = workloadInfo(corpus, workload), entry = corpus.wasm.modules[workload];
  const bytes = await corpus.fetchBytes(entry.file);
  if (await sha256(bytes) !== entry.sha256) throw new Error(`compiled Wasm digest mismatch for ${workload}`);
  const module = await WebAssembly.compile(bytes);
  const instance = await WebAssembly.instantiate(module, {env: {khan_print_i64() {}, khan_fail(code) { throw new Error(`khan_fail ${code}`); }}});
  const main = instance.exports[entry.export];
  return {
    elements: info.n,
    async invoke() {
      const start = now(); const value = main(info.n); const end = now();
      return {value: value >>> 0, phases: {execute_ns: end - start}, work: {elements: info.n}};
    },
  };
}

/** CPU VM: verified common32 image run by the production Wasm host (one session per instance). */
async function bindCpuVm(corpus, workload) {
  const info = workloadInfo(corpus, workload), p = program(corpus, workload, 'serial');
  const moduleBytes = await corpus.fetchBytes(corpus.host.artifact);
  const bytecode = await corpus.fetchBytes(p.image);
  if (await sha256(moduleBytes) !== corpus.host.module_sha256 || await sha256(bytecode) !== p.image_sha256) throw new Error('CPU VM artifact digest mismatch');
  return {
    elements: info.n,
    async invoke() {
      const options = {moduleBytes: new Uint8Array(moduleBytes), moduleSha256: corpus.host.module_sha256, bytecode: new Uint8Array(bytecode),
        trustedBytecodeSha256: p.image_sha256, launch: structuredClone(p.launch), memory: structuredClone(p.memory), initial: structuredClone(p.initial)};
      const t0 = now(); const session = await createSession(options); const t1 = now();
      try {
        let result = session.run(), resumes = 0;
        while (result.continuation) { result = session.resume(result.continuation, 0); resumes++; }
        const t2 = now(); const observation = result.observation;
        if (observation.status !== 'Complete') return {failure: `CPU VM ended ${observation.status}`};
        return {value: observation.outputs[0] >>> 0, phases: {admit_ns: t1 - t0, execute_ns: t2 - t1},
          work: {elements: info.n, vm_instructions: observation.executed, vm_padding: observation.padding, vm_resumes: resumes}};
      } finally { session.dispose(); }
    },
  };
}

async function makeWgslRuntime(corpus, gpu) {
  const wgslBytes = await corpus.fetchBytes(corpus.wgsl.wgsl);
  const reflection = JSON.parse(corpus.decode.decode(await corpus.fetchBytes(corpus.wgsl.reflection)));
  const kernelPackage = await loadKernelPackage(wgslBytes, reflection, {sha256: corpus.wgsl.wgsl_sha256});
  return {kernelPackage, runtime: await GpuRuntime.create({gpu, kernelPackage})};
}

/** Compiled WGSL: the `khan build --target webgpu-wgsl` elementwise kernel, dispatched by GpuRuntime. */
async function bindCompiledWgsl(corpus, workload, gpu, shared) {
  if (workload !== 'square-sum') throw new Unsupported(corpus.wgsl.unsupported[workload] ?? 'kernel profile cannot express this workload');
  if (!gpu) throw new Unsupported('WebGPU unavailable');
  const info = workloadInfo(corpus, workload);
  shared.wgsl ??= await makeWgslRuntime(corpus, gpu);
  const {kernelPackage, runtime} = shared.wgsl;
  const input = new Uint32Array(info.n); for (let i = 0; i < info.n; i++) input[i] = i + 1;
  const zeros = new Uint8Array(info.n * 4);
  const invoke = async () => {
    const t0 = now();
    const x = await runtime.createTypedStorage({elementType: 'u32', length: info.n});
    const y = await runtime.createTypedStorage({elementType: 'u32', length: info.n});
    try {
      await runtime.write(x, new Uint8Array(input.buffer.slice(0))); await runtime.write(y, zeros.slice());
      const t1 = now();
      const result = await runtime.submitKernel({kernelPackage, bindings: [x, y], parameters: [], length: info.n}).wait();
      const t2 = now();
      const bytes = result.value.outputs[0].bytes;
      const squares = new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);
      if (squares.length !== info.n) return {failure: `compiled WGSL returned ${squares.length} elements`};
      const value = sum32(squares); const t3 = now();
      return {value, phases: {alloc_upload_ns: t1 - t0, dispatch_readback_ns: t2 - t1, host_reduce_ns: t3 - t2}, work: {elements: info.n}};
    } finally { runtime.dispose(x); runtime.dispose(y); }
  };
  return {elements: info.n, invoke};
}

/** GPU VM: verified common32 image interpreted by the generated WGSL VM (two dispatch forms). */
async function bindGpuVm(corpus, workload, form, gpu, shared) {
  if (!gpu) throw new Unsupported('WebGPU unavailable');
  const info = workloadInfo(corpus, workload);
  const p = program(corpus, workload, workload === 'square-sum' ? 'kernel' : 'lanes');
  const packageInfo = p.gpu_packages.find(entry => entry.form === form);
  const bytes = await corpus.fetchBytes(packageInfo.artifact);
  const vmPackage = await loadGpuVmPackage(bytes, {sha256: packageInfo.sha256});
  shared.vm ??= await GpuRuntime.create({gpu, vmPackage, maxKernelPackages: 32});
  const runtime = shared.vm;
  return {
    elements: info.n,
    async invoke() {
      const options = {vmPackage, runtime, launch: structuredClone(p.launch), memory: structuredClone(p.memory), initial: structuredClone(p.initial)};
      const t0 = now(); const session = await createGpuVmSession(options); const t1 = now();
      try {
        const result = await session.run(); const t2 = now();
        const observation = result.observation;
        if (observation.status !== 'Complete') return {failure: `GPU VM ended ${observation.status}`};
        const cells = p.shape === 'kernel' ? observation.memory.lane_partitioned : observation.outputs;
        const value = sum32(cells); const t3 = now();
        return {value, phases: {create_ns: t1 - t0, dispatch_readback_ns: t2 - t1, host_reduce_ns: t3 - t2},
          work: {elements: info.n, vm_instructions: observation.executed, vm_padding: observation.padding}};
      } finally { session.dispose(); }
    },
  };
}

/** Arm/workload binding with exact unsupported reasons. */
export async function bindArm(corpus, arm, workload, {gpu, shared}) {
  try {
    if (arm === 'compiled-wasm') return {supported: true, ...await bindCompiledWasm(corpus, workload)};
    if (arm === 'cpu-vm') return {supported: true, ...await bindCpuVm(corpus, workload)};
    if (arm === 'compiled-wgsl') return {supported: true, ...await bindCompiledWgsl(corpus, workload, gpu, shared)};
    if (arm === 'gpu-vm-switch') return {supported: true, ...await bindGpuVm(corpus, workload, 'switch', gpu, shared)};
    if (arm === 'gpu-vm-select') return {supported: true, ...await bindGpuVm(corpus, workload, 'select-chain', gpu, shared)};
    throw new Error(`unknown arm ${arm}`);
  } catch (error) {
    if (error instanceof Unsupported) return {supported: false, reason: error.message};
    throw error;
  }
}

function spin(ns) { const end = performance.now() + ns / 1e6; const start = performance.now(); while (performance.now() < end); return Math.round((performance.now() - start) * 1e6); }

/**
 * One timed region: `batch` complete invocations (times `repeat` for the doubled control) plus an optional
 * measured busy-wait. Every result is compared with the independent oracle after its own invocation; one
 * wrong or incomplete result voids the region.
 */
export async function timeRegion(binding, expected, {batch, transform = 'single', delay_ns = 0}) {
  const phases = {}, work = {};
  const repeat = transform === 'double' ? 2 : 1;
  let failure = null;
  const start = now();
  for (let i = 0; i < batch && !failure; i++) {
    for (let r = 0; r < repeat && !failure; r++) {
      const outcome = await binding.invoke();
      if (outcome.failure) { failure = outcome.failure; break; }
      if (outcome.value !== expected) { failure = `wrong result ${outcome.value}; expected ${expected}`; break; }
      for (const [key, value] of Object.entries(outcome.phases)) phases[key] = (phases[key] ?? 0) + value;
      for (const [key, value] of Object.entries(outcome.work)) work[key] = (work[key] ?? 0) + value;
    }
  }
  const actualDelay = !failure && delay_ns > 0 ? spin(delay_ns) : 0;
  const end = now();
  return failure ? {ok: false, failure, batch} : {ok: true, elapsed_ns: end - start, batch, transform, phases, work, injected_delay_ns: actualDelay};
}

/**
 * Pilot calibration. Doubles the batch until every one of `pilots` regions is at least the registered
 * multiple of the timer resolution. All attempts are retained; a failed attempt is never erased by a later
 * success, and calibration stops once the requirement is met.
 */
export async function pilot(binding, expected, {minimum_region_ns, maximum_batch, pilots, region_timeout_ns}) {
  const attempts = [];
  for (let batch = 1; batch <= maximum_batch; batch *= 2) {
    const regions = [];
    for (let i = 0; i < pilots; i++) {
      const region = await timeRegion(binding, expected, {batch});
      regions.push(region);
      if (!region.ok || region.elapsed_ns > region_timeout_ns) break;
    }
    attempts.push({batch, regions});
    if (regions.some(r => !r.ok)) return {status: 'failed', attempts};
    if (regions.some(r => r.elapsed_ns > region_timeout_ns)) return {status: 'region_timeout', attempts};
    if (regions.length === pilots && regions.every(r => r.elapsed_ns >= minimum_region_ns)) {
      const median = [...regions.map(r => r.elapsed_ns)].sort((a, b) => a - b)[Math.floor(pilots / 2)];
      return {status: 'calibrated', batch, median_region_ns: median, attempts};
    }
  }
  return {status: 'batch_limit', attempts};
}

/** Startup regions: construct the engine from nothing, then run the first invocation. */
export async function startupSample(corpus, arm, workload, expected, gpu) {
  const shared = {};
  const t0 = now();
  const binding = await bindArm(corpus, arm, workload, {gpu, shared});
  if (!binding.supported) return {ok: false, failure: `unsupported: ${binding.reason}`};
  const t1 = now();
  const first = await timeRegion(binding, expected, {batch: 1});
  const t2 = now();
  for (const runtime of [shared.wgsl?.runtime, shared.vm]) runtime?.destroy();
  if (!first.ok) return {ok: false, failure: first.failure};
  return {ok: true, bind_ns: t1 - t0, first_invoke_ns: t2 - t1, total_ns: t2 - t0, first_phases: first.phases};
}

/**
 * Executes one preregistered protocol and streams raw rows through `emit`. Row kinds: probe, binding,
 * pilot, warmup, measurement, startup, budget. No statistic is computed here.
 */
export async function runProtocol(corpus, protocol, {gpu, emit}) {
  const started = Date.now(), deadline = started + protocol.max_collection_seconds * 1000;
  const probe = {timer: probeTimer(), webgpu: await probeWebGpu(gpu)};
  emit({kind: 'probe', ...probe});
  const available = probe.webgpu.available ? gpu : null;
  const shared = {}, bindings = new Map(), unsupported = new Map(), expected = Object.fromEntries(corpus.manifest.workloads.map(w => [w.id, w.expected]));
  const used = new Set();
  for (const series of protocol.series) for (const role of ['baseline', 'candidate']) used.add(`${series[role].arm}|${series.workload}`);
  for (const sample of protocol.startup.schedule) used.add(`${sample.arm}|${sample.workload}`);
  const minimumRegion = Math.max(protocol.minimum_region_floor_ns, protocol.minimum_timer_multiples * probe.timer.effective_resolution_ns);
  const batches = new Map();
  try {
    for (const key of [...used].sort()) {
      const [arm, workload] = key.split('|');
      const binding = await bindArm(corpus, arm, workload, {gpu: available, shared});
      if (!binding.supported) {
        const reason = binding.reason === 'WebGPU unavailable' ? `WebGPU unavailable: ${probe.webgpu.reason ?? 'adapter missing'}` : binding.reason;
        unsupported.set(key, reason);
        emit({kind: 'binding', arm, workload, supported: false, reason}); continue;
      }
      emit({kind: 'binding', arm, workload, supported: true});
      bindings.set(key, binding);
      const warm = await timeRegion(binding, expected[workload], {batch: 1});
      emit({kind: 'pilot-warmup', arm, workload, ...warm});
      const result = await pilot(binding, expected[workload], {minimum_region_ns: minimumRegion, maximum_batch: protocol.maximum_batch,
        pilots: protocol.pilots_per_batch, region_timeout_ns: protocol.region_timeout_seconds * 1e9});
      emit({kind: 'pilot', arm, workload, minimum_region_ns: minimumRegion, ...result});
      if (result.status === 'calibrated') batches.set(key, result);
    }
    for (const entry of protocol.schedule) {
      if (Date.now() > deadline) { emit({kind: 'budget', exhausted_before: entry, elapsed_ms: Date.now() - started}); break; }
      const series = protocol.series.find(s => s.id === entry.series);
      for (const role of entry.order) {
        const variant = series[role], key = `${variant.arm}|${series.workload}`, binding = bindings.get(key), calibration = batches.get(key);
        const base = {series: series.id, workload: series.workload, repetition: entry.repetition, role, arm: variant.arm, transform: variant.transform};
        if (!binding || !calibration) { emit({kind: 'measurement', ...base, ok: false, failure: 'arm unsupported or uncalibrated'}); continue; }
        // The 3% sensitivity delay is sized from this repetition's own undelayed warmup region, so the injected
        // fraction tracks the speed the measured region actually runs at; a pilot taken minutes earlier may not.
        const warmTransform = variant.transform === 'delay' ? 'single' : variant.transform;
        let reference = null;
        for (let w = 0; w < protocol.warmups; w++) {
          const warm = await timeRegion(binding, expected[series.workload], {batch: calibration.batch, transform: warmTransform});
          emit({kind: 'warmup', ...base, ...warm});
          reference = warm.ok ? warm.elapsed_ns : null;
        }
        const delay_ns = variant.transform === 'delay' && reference !== null ? Math.round(variant.delay_fraction * reference) : 0;
        const region = await timeRegion(binding, expected[series.workload], {batch: calibration.batch, transform: variant.transform, delay_ns});
        emit({kind: 'measurement', ...base, planned_delay_ns: delay_ns, reference_region_ns: reference, ...region});
      }
    }
    for (const sample of protocol.startup.schedule) {
      if (Date.now() > deadline) { emit({kind: 'budget', exhausted_before: sample, elapsed_ms: Date.now() - started}); break; }
      if (!bindings.has(`${sample.arm}|${sample.workload}`)) { emit({kind: 'startup', ...sample, ok: false, failure: unsupported.has(`${sample.arm}|${sample.workload}`) ? `unsupported: ${unsupported.get(`${sample.arm}|${sample.workload}`)}` : 'arm uncalibrated'}); continue; }
      emit({kind: 'startup', ...sample, ...await startupSample(corpus, sample.arm, sample.workload, expected[sample.workload], available)});
    }
  } finally { for (const runtime of [shared.wgsl?.runtime, shared.vm]) runtime?.destroy(); }
  emit({kind: 'done', elapsed_ms: Date.now() - started});
}
