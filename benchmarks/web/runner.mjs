// P013-T04 in-engine runner. Executes the preregistered web benchmark protocol in Node or a real browser and
// emits raw rows only; preregistration, admission, statistics and verdicts belong to khan/tools/web_bench.py.
// Every invocation is checked against an independent oracle (Python, computed at preparation); a wrong or
// incomplete result becomes a failed row, never a timing. Verification is outside every timed region.
import {GpuRuntime} from '../../web/runtime.mjs';
import {loadKernelPackage} from '../../web/kernel-package.mjs';
import {probeTimer, probeWebGpu} from '../../vm/web/promotion-runner.mjs';

const now = () => Math.round(performance.now() * 1e6);
// Synchronous CPU regions chain through microtasks without ever returning to the event loop; a browser page
// then cannot answer the driver's drain request. Yielding happens only between timed regions, never inside one.
const yieldToEventLoop = () => new Promise(resolve => setTimeout(resolve, 0));
const hex = buffer => Array.from(new Uint8Array(buffer), b => b.toString(16).padStart(2, '0')).join('');
const sha256 = async bytes => hex(await crypto.subtle.digest('SHA-256', bytes));
class Unsupported extends Error {}

// ---------------------------------------------------------------- frozen data formulas (mirrored in web_bench.py)
export function makeInputs(kernel, n) {
  if (kernel === 'vector-add-f32') {
    const a = new Float32Array(n), b = new Float32Array(n);
    for (let i = 0; i < n; i++) { a[i] = i % 1021; b[i] = (i * 7) % 509; }
    return {inputs: [a, b], scalar: null};
  }
  if (kernel === 'vector-add-u32') {
    const a = new Uint32Array(n), b = new Uint32Array(n);
    for (let i = 0; i < n; i++) { a[i] = Math.imul(i, -1640531535) >>> 0; b[i] = (4294967295 - i) >>> 0; }
    return {inputs: [a, b], scalar: null};
  }
  if (kernel === 'saxpy-relu-f32') {
    const x = new Float32Array(n), y = new Float32Array(n);
    for (let i = 0; i < n; i++) { x[i] = i % 1021; y[i] = (i % 613) - 300; }
    return {inputs: [x, y], scalar: 3};
  }
  throw new Error(`unknown kernel ${kernel}`);
}
function checksum(bytes) {
  const words = new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength >>> 2);
  let s = 0, w = 0;
  for (let i = 0; i < words.length; i++) { const bits = words[i]; s = (s + bits) >>> 0; w = (w + Math.imul(bits, i + 1)) >>> 0; }
  return `${s}:${w}`;
}

// ---------------------------------------------------------------- corpus loading
export async function loadCorpus(fetchBytes) {
  const decode = new TextDecoder();
  const json = async name => JSON.parse(decode.decode(await fetchBytes(name)));
  return {cpu: await json('cpu-manifest.json'), gpu: await json('gpu-manifest.json'), oracle: await json('oracle.json'), fetchBytes, decode};
}

// ---------------------------------------------------------------- CPU arms (plain WebAssembly API for every language)
async function bindCpu(corpus, arm, workload) {
  const entry = corpus.cpu.modules[`${arm}|${workload}`];
  if (!entry) throw new Unsupported(`no ${arm} module for ${workload}`);
  const bytes = await corpus.fetchBytes(entry.file);
  if (await sha256(bytes) !== entry.sha256) throw new Error(`module digest mismatch for ${entry.file}`);
  const t0 = now(); const module = await WebAssembly.compile(bytes); const t1 = now();
  const imports = {};
  for (const imp of WebAssembly.Module.imports(module)) {
    (imports[imp.module] ??= {})[imp.name] = imp.name === 'khan_fail' ? code => { throw new Error(`khan_fail ${code}`); } : () => 0;
  }
  const instance = await WebAssembly.instantiate(module, imports); const t2 = now();
  if (typeof instance.exports._initialize === 'function') instance.exports._initialize();
  const run = instance.exports[entry.export];
  const memory = instance.exports.memory;
  return {
    entry, instance, memory,
    timings: {compile_ns: t1 - t0, instantiate_ns: t2 - t1},
    memoryBytes: () => memory ? memory.buffer.byteLength : null,
    invoke(n) { const s = now(); const value = run(n); const e = now(); return {value: value >>> 0, phases: {execute_ns: e - s}, work: {outer_iterations: n}}; },
  };
}

// ---------------------------------------------------------------- GPU arms
const STORAGE = 0x80, COPY_SRC = 0x4, COPY_DST = 0x8, UNIFORM = 0x40, MAP_READ = 0x1;
const bytesOf = typed => new Uint8Array(typed.buffer, typed.byteOffset, typed.byteLength);

async function rawDevice(gpu) {
  const adapter = await gpu.requestAdapter({powerPreference: 'high-performance'});
  if (!adapter) throw new Unsupported('requestAdapter returned null');
  return adapter.requestDevice({label: 'Khan benchmark raw device'});
}

/** Raw WebGPU arm: identical harness for hand-written and Khan-compiled WGSL. */
async function buildRaw({device, kernelInfo, n, which, wgsl, reflection, timings}) {
  const t0 = now();
  const module = device.createShaderModule({code: wgsl});
  const info = await module.getCompilationInfo();
  if (info.messages.some(m => m.type === 'error')) throw new Error(`WGSL compile error: ${info.messages.map(m => m.message).join('; ')}`);
  const t1 = now();
  const entryPoint = which === 'khan' ? reflection.entryPoint : 'main';
  const pipeline = await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint}});
  const t2 = now();
  const elementBytes = 4, size = n * elementBytes;
  const names = kernelInfo.data_buffers;            // in binding order
  const buffers = names.map(() => device.createBuffer({size, usage: STORAGE | COPY_DST | COPY_SRC}));
  const staging = device.createBuffer({size, usage: MAP_READ | COPY_DST});
  const entries = buffers.map((buffer, binding) => ({binding, resource: {buffer}}));
  let requested = size * (buffers.length + 1);
  if (which === 'khan') {
    const params = device.createBuffer({size: 16, usage: UNIFORM | COPY_DST}); requested += 16;
    const image = new ArrayBuffer(16), view = new DataView(image);
    view.setUint32(0, n, true);
    if (kernelInfo.scalar !== null) view.setFloat32(4, kernelInfo.scalar, true);
    device.queue.writeBuffer(params, 0, image);
    const fault = device.createBuffer({size: 4, usage: STORAGE | COPY_DST}); requested += 4;
    device.queue.writeBuffer(fault, 0, new Uint32Array([0xffffffff]));
    const paramBinding = reflection.bindings.find(b => b.role === 'uniform').binding, faultBinding = reflection.bindings.find(b => b.role === 'fault').binding;
    entries.push({binding: paramBinding, resource: {buffer: params}}, {binding: faultBinding, resource: {buffer: fault}});
  } else if (kernelInfo.scalar !== null) {
    const params = device.createBuffer({size: 16, usage: UNIFORM | COPY_DST}); requested += 16;
    device.queue.writeBuffer(params, 0, new Float32Array([kernelInfo.scalar, 0, 0, 0]));
    entries.push({binding: names.length, resource: {buffer: params}});
  }
  const group = device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries});
  await device.queue.onSubmittedWorkDone();
  const t3 = now();
  const {inputs} = makeInputs(kernelInfo.kernel, n);
  const outputIndex = kernelInfo.output_index, workgroups = Math.ceil(n / 64);
  const arm = {
    timings: {module_ns: t1 - t0, pipeline_ns: t2 - t1, alloc_ns: t3 - t2},
    requestedBytes: requested,
    async invoke() {
      const a = now();
      inputs.forEach((typed, i) => device.queue.writeBuffer(buffers[i], 0, typed.buffer, typed.byteOffset, typed.byteLength));
      await device.queue.onSubmittedWorkDone();
      const b = now();
      const encoder = device.createCommandEncoder(); const pass = encoder.beginComputePass();
      pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(workgroups); pass.end();
      device.queue.submit([encoder.finish()]);
      await device.queue.onSubmittedWorkDone();
      const c = now();
      const copy = device.createCommandEncoder();
      copy.copyBufferToBuffer(buffers[outputIndex], 0, staging, 0, size);
      device.queue.submit([copy.finish()]);
      await staging.mapAsync(1);
      const out = new Uint8Array(staging.getMappedRange().slice(0));
      staging.unmap();
      const d = now();
      return {check: () => checksum(out), phases: {upload_ns: b - a, dispatch_ns: c - b, readback_ns: d - c},
        work: {elements: n, bytes_uploaded: inputs.reduce((s, t) => s + t.byteLength, 0), bytes_read_back: size}};
    },
    dispose() { buffers.forEach(b => b.destroy()); staging.destroy(); },
  };
  if (timings) Object.assign(timings, arm.timings);
  return arm;
}

/** Production Khan runtime arm: typed storage, packed parameters, fault word, finite-float domain grant. */
async function buildRuntime({gpu, kernelInfo, n, wgslBytes, reflection, wgslSha256}) {
  const t0 = now();
  const kernelPackage = await loadKernelPackage(wgslBytes, reflection, {sha256: wgslSha256});
  const runtime = await GpuRuntime.create({gpu, kernelPackage, budgetBytes: 512 * 1024 * 1024});
  const t1 = now();
  const elementType = kernelInfo.element_type, {inputs, scalar} = makeInputs(kernelInfo.kernel, n);
  const zero = new Uint8Array(n * 4);
  const arm = {
    timings: {package_runtime_ns: t1 - t0}, runtime,
    requestedBytes: n * 4 * kernelInfo.data_buffers.length,
    async invoke() {
      const a = now();
      const handles = [];
      for (let i = 0; i < kernelInfo.data_buffers.length; i++) {
        const handle = await runtime.createTypedStorage({elementType, length: n});
        await runtime.write(handle, i < inputs.length ? bytesOf(inputs[i]) : zero);
        handles.push(handle);
      }
      const b = now();
      const request = {kernelPackage, bindings: handles, parameters: scalar === null ? [] : [scalar], length: n};
      if (elementType === 'f32') request.numericDomain = {mode: 'caller-assumed-finite'};
      const result = await runtime.submitKernel(request).wait();
      const c = now();
      const raw = result.value.outputs[0].bytes;
      const out = new Uint8Array(raw.byteLength); out.set(raw);
      handles.forEach(h => runtime.dispose(h));
      const d = now();
      return {check: () => checksum(out), phases: {alloc_upload_ns: b - a, dispatch_readback_combined_ns: c - b, dispose_ns: d - c},
        work: {elements: n, bytes_uploaded: kernelInfo.data_buffers.length * n * 4, bytes_read_back: n * 4}};
    },
    dispose() { runtime.destroy(); },
  };
  return arm;
}

async function gpuMaterials(corpus, kernel) {
  const info = corpus.gpu.kernels[kernel];
  const khanWgsl = await corpus.fetchBytes(info.khan.wgsl);
  if (await sha256(khanWgsl) !== info.khan.wgsl_sha256) throw new Error(`Khan WGSL digest mismatch for ${kernel}`);
  const handWgsl = await corpus.fetchBytes(info.hand.wgsl);
  if (await sha256(handWgsl) !== info.hand.wgsl_sha256) throw new Error(`hand WGSL digest mismatch for ${kernel}`);
  return {info, khanWgsl, handWgsl, reflection: JSON.parse(corpus.decode.decode(await corpus.fetchBytes(info.khan.reflection)))};
}

async function bindGpu(corpus, arm, workload, env) {
  if (!env.gpu) throw new Unsupported(`WebGPU unavailable: ${env.webgpuReason}`);
  const spec = corpus.gpu.workloads[workload], {info, khanWgsl, handWgsl, reflection} = await gpuMaterials(corpus, spec.kernel);
  const kernelInfo = {...info.layout, kernel: spec.kernel, scalar: info.scalar};
  if (arm === 'hand-raw' || arm === 'khan-raw') {
    env.rawDevice ??= await rawDevice(env.gpu);
    const which = arm === 'hand-raw' ? 'hand' : 'khan';
    const built = await buildRaw({device: env.rawDevice, kernelInfo, n: spec.n, which, wgsl: which === 'khan' ? corpus.decode.decode(khanWgsl) : corpus.decode.decode(handWgsl), reflection});
    return {...built, elements: spec.n};
  }
  if (arm === 'khan-runtime') {
    const built = await buildRuntime({gpu: env.gpu, kernelInfo, n: spec.n, wgslBytes: khanWgsl, reflection, wgslSha256: info.khan.wgsl_sha256});
    return {...built, elements: spec.n};
  }
  throw new Error(`unknown GPU arm ${arm}`);
}

export async function bindArm(corpus, arm, workload, env) {
  try {
    const spec = corpus.oracle.workloads[workload];
    if (spec.kind === 'cpu') {
      const built = await bindCpu(corpus, arm, workload);
      return {supported: true, kind: 'cpu', ...built};
    }
    const built = await bindGpu(corpus, arm, workload, env);
    return {supported: true, kind: 'gpu', ...built};
  } catch (error) {
    if (error instanceof Unsupported) return {supported: false, reason: error.message};
    throw error;
  }
}

// ---------------------------------------------------------------- timed regions
function spin(ns) { const end = performance.now() + ns / 1e6; const start = performance.now(); while (performance.now() < end); return Math.round((performance.now() - start) * 1e6); }

/** `batch` invocations (x2 for the double control) plus an optional measured busy-wait; verification is untimed. */
export async function timeRegion(binding, argument, expected, {batch, transform = 'single', delay_ns = 0}) {
  const phases = {}, work = {}, pending = [];
  const repeat = transform === 'double' ? 2 : 1;
  const start = now();
  for (let i = 0; i < batch; i++) for (let r = 0; r < repeat; r++) {
    const outcome = binding.kind === 'cpu' ? binding.invoke(argument) : await binding.invoke();
    pending.push(outcome);
    for (const [key, value] of Object.entries(outcome.phases)) phases[key] = (phases[key] ?? 0) + value;
    for (const [key, value] of Object.entries(outcome.work)) work[key] = (work[key] ?? 0) + value;
  }
  const actualDelay = delay_ns > 0 ? spin(delay_ns) : 0;
  const end = now();
  await yieldToEventLoop();
  for (const outcome of pending) {
    const value = outcome.check ? outcome.check() : outcome.value;
    if (value !== expected) return {ok: false, failure: `wrong result ${value}; expected ${expected}`, batch};
  }
  return {ok: true, elapsed_ns: end - start, batch, transform, phases, work, injected_delay_ns: actualDelay};
}

export async function pilot(binding, argument, expected, {minimum_region_ns, maximum_batch, pilots, region_timeout_ns}) {
  const attempts = [];
  for (let batch = 1; batch <= maximum_batch; batch *= 2) {
    const regions = [];
    for (let i = 0; i < pilots; i++) {
      const region = await timeRegion(binding, argument, expected, {batch});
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

// ---------------------------------------------------------------- memory domains (each separately labelled)
function jsHeap() {
  if (typeof process !== 'undefined' && process.memoryUsage) {
    const m = process.memoryUsage();
    return {domain: 'node-process', available: true, heap_used_bytes: m.heapUsed, rss_bytes: m.rss, method: 'process.memoryUsage()'};
  }
  const m = globalThis.performance?.memory;
  return m ? {domain: 'js-heap', available: true, heap_used_bytes: m.usedJSHeapSize, method: 'performance.memory.usedJSHeapSize (Chrome, coarse and quantized)'}
           : {domain: 'js-heap', available: false, reason: 'performance.memory is not exposed'};
}

// ---------------------------------------------------------------- startup (cold) samples
async function startupSample(corpus, arm, workload, env) {
  const spec = corpus.oracle.workloads[workload];
  if (spec.kind === 'cpu') {
    const bytesEntry = corpus.cpu.modules[`${arm}|${workload}`];
    if (!bytesEntry) return {ok: false, failure: `unsupported: no ${arm} module for ${workload}`};
    const binding = await bindCpu(corpus, arm, workload);
    const s = now(); const first = binding.invoke(spec.n); const e = now();
    if (first.value !== spec.expected) return {ok: false, failure: `wrong result ${first.value}`};
    return {ok: true, ...binding.timings, first_call_ns: e - s, total_ns: binding.timings.compile_ns + binding.timings.instantiate_ns + (e - s), module_bytes: bytesEntry.bytes};
  }
  if (!env.gpu) return {ok: false, failure: `unsupported: WebGPU unavailable: ${env.webgpuReason}`};
  const gspec = corpus.gpu.workloads[workload], {info, khanWgsl, handWgsl, reflection} = await gpuMaterials(corpus, gspec.kernel);
  const kernelInfo = {...info.layout, kernel: gspec.kernel, scalar: info.scalar};
  if (arm === 'khan-runtime') {
    const t0 = now();
    const arm_ = await buildRuntime({gpu: env.gpu, kernelInfo, n: gspec.n, wgslBytes: khanWgsl, reflection, wgslSha256: info.khan.wgsl_sha256});
    const t1 = now();
    try {
      const first = await arm_.invoke(); const t2 = now();
      if (first.check() !== spec.expected) return {ok: false, failure: 'wrong result'};
      return {ok: true, package_runtime_ns: arm_.timings.package_runtime_ns, first_invoke_combined_ns: t2 - t1, total_ns: t2 - t0, first_phases: first.phases,
        note: 'device creation, shader/pipeline compilation, allocation, upload, dispatch and readback are not separable inside GpuRuntime'};
    } finally { arm_.dispose(); }
  }
  const t0 = now();
  const device = await rawDevice(env.gpu); const t1 = now();
  const timings = {};
  const built = await buildRaw({device, kernelInfo, n: gspec.n, which: arm === 'hand-raw' ? 'hand' : 'khan', wgsl: corpus.decode.decode(arm === 'hand-raw' ? handWgsl : khanWgsl), reflection, timings});
  const t2 = now();
  try {
    const first = await built.invoke(); const t3 = now();
    if (first.check() !== spec.expected) return {ok: false, failure: 'wrong result'};
    return {ok: true, device_ns: t1 - t0, ...timings, first_invoke_ns: t3 - t2, total_ns: t3 - t0, first_phases: first.phases};
  } finally { built.dispose(); device.destroy(); }
}

// ---------------------------------------------------------------- protocol execution
export async function runProtocol(corpus, protocol, {gpu, emit}) {
  const started = Date.now(), deadline = started + protocol.max_collection_seconds * 1000;
  const probe = {timer: probeTimer(), webgpu: await probeWebGpu(gpu), heap: jsHeap()};
  emit({kind: 'probe', ...probe});
  const env = {gpu: probe.webgpu.available ? gpu : null, webgpuReason: probe.webgpu.reason ?? 'adapter missing'};
  const bindings = new Map(), unsupported = new Map(), batches = new Map();
  const used = new Set();
  for (const s of protocol.series) for (const role of ['baseline', 'candidate']) used.add(`${s[role].arm}|${s.workload}`);
  for (const s of protocol.startup.schedule) used.add(`${s.arm}|${s.workload}`);
  const minimumRegion = Math.max(protocol.minimum_region_floor_ns, protocol.minimum_timer_multiples * probe.timer.effective_resolution_ns);
  const expectedOf = w => corpus.oracle.workloads[w].expected;
  const argOf = w => corpus.oracle.workloads[w].n;
  try {
    for (const key of [...used].sort()) {
      const [arm, workload] = key.split('|');
      const before = jsHeap();
      const binding = await bindArm(corpus, arm, workload, env);
      if (!binding.supported) { unsupported.set(key, binding.reason); emit({kind: 'binding', arm, workload, supported: false, reason: binding.reason}); continue; }
      bindings.set(key, binding);
      emit({kind: 'binding', arm, workload, supported: true, timings: binding.timings ?? null});
      emit({kind: 'memory', phase: 'bind', arm, workload, wasm_linear_memory_bytes: binding.memoryBytes ? binding.memoryBytes() : null,
        module_bytes: binding.entry?.bytes ?? null, gpu_requested_allocation_bytes: binding.requestedBytes ?? null, js_before: before, js_after: jsHeap()});
      const warm = await timeRegion(binding, argOf(workload), expectedOf(workload), {batch: 1});
      emit({kind: 'pilot-warmup', arm, workload, ...warm});
      const result = await pilot(binding, argOf(workload), expectedOf(workload), {minimum_region_ns: minimumRegion, maximum_batch: protocol.maximum_batch,
        pilots: protocol.pilots_per_batch, region_timeout_ns: protocol.region_timeout_seconds * 1e9});
      emit({kind: 'pilot', arm, workload, minimum_region_ns: minimumRegion, ...result});
      if (result.status === 'calibrated') batches.set(key, result);
    }
    // Loop-elimination probe: do regions at n/2 and n scale? Informational, not a gate.
    for (const probeSpec of protocol.scale_probes) {
      const key = `${probeSpec.arm}|${probeSpec.workload}`, binding = bindings.get(key), calibration = batches.get(key);
      if (!binding || !calibration) { emit({kind: 'scale', ...probeSpec, ok: false, failure: 'arm unsupported or uncalibrated'}); continue; }
      const spec = corpus.oracle.workloads[probeSpec.workload];
      for (let r = 0; r < protocol.scale_repetitions; r++) {
        for (const variant of r % 2 ? ['full', 'half'] : ['half', 'full']) {
          const argument = variant === 'half' ? spec.n_half : spec.n, expected = variant === 'half' ? spec.expected_half : spec.expected;
          const region = await timeRegion(binding, argument, expected, {batch: calibration.batch});
          emit({kind: 'scale', ...probeSpec, repetition: r, variant, argument, ...region});
        }
      }
    }
    for (const entry of protocol.schedule) {
      if (Date.now() > deadline) { emit({kind: 'budget', exhausted_before: entry, elapsed_ms: Date.now() - started}); break; }
      const series = protocol.series.find(s => s.id === entry.series);
      for (const role of entry.order) {
        const variant = series[role], key = `${variant.arm}|${series.workload}`, binding = bindings.get(key), calibration = batches.get(key);
        const base = {series: series.id, workload: series.workload, repetition: entry.repetition, role, arm: variant.arm, transform: variant.transform};
        if (!binding || !calibration) { emit({kind: 'measurement', ...base, ok: false, failure: unsupported.has(key) ? `unsupported: ${unsupported.get(key)}` : 'arm uncalibrated'}); continue; }
        const warmTransform = variant.transform === 'delay' ? 'single' : variant.transform;
        let reference = null;
        for (let w = 0; w < protocol.warmups; w++) {
          const warm = await timeRegion(binding, argOf(series.workload), expectedOf(series.workload), {batch: calibration.batch, transform: warmTransform});
          emit({kind: 'warmup', ...base, ...warm});
          reference = warm.ok ? warm.elapsed_ns : null;
        }
        const delay_ns = variant.transform === 'delay' && reference !== null ? Math.round(variant.delay_fraction * reference) : 0;
        const region = await timeRegion(binding, argOf(series.workload), expectedOf(series.workload), {batch: calibration.batch, transform: variant.transform, delay_ns});
        emit({kind: 'measurement', ...base, planned_delay_ns: delay_ns, reference_region_ns: reference, ...region});
      }
    }
    emit({kind: 'memory', phase: 'after-schedule', wasm_linear_memory_bytes_by_binding: Object.fromEntries([...bindings].filter(([, b]) => b.memoryBytes).map(([k, b]) => [k, b.memoryBytes()])), js: jsHeap()});
    for (const sample of protocol.startup.schedule) {
      if (Date.now() > deadline) { emit({kind: 'budget', exhausted_before: sample, elapsed_ms: Date.now() - started}); break; }
      const key = `${sample.arm}|${sample.workload}`;
      if (unsupported.has(key)) { emit({kind: 'startup', ...sample, ok: false, failure: `unsupported: ${unsupported.get(key)}`}); continue; }
      let row;
      try { row = await startupSample(corpus, sample.arm, sample.workload, env); } catch (error) { row = {ok: false, failure: `error: ${String(error?.message ?? error)}`}; }
      emit({kind: 'startup', ...sample, ...row});
    }
  } finally {
    for (const binding of bindings.values()) { try { binding.dispose?.(); } catch { /* best effort */ } }
    try { env.rawDevice?.destroy(); } catch { /* best effort */ }
  }
  emit({kind: 'done', elapsed_ms: Date.now() - started});
}
