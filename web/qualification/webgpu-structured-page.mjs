import {GpuRuntime} from '/web/runtime.mjs';
import {loadKernelPackage} from '/web/kernel-package.mjs';

// Runs inside a real browser page served by run-webgpu-structured.mjs and posts one report back. Every GPU result is
// compared with an independent CPU oracle written here from the documented semantics (plain loops over zero-padded
// tiles, never the shader's algorithm and never a port of the Rust evaluator). Nothing here qualifies an adapter.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const rows = [];
const refusals = [];
const counts = {};
const progress = text => fetch('/progress', {method: 'POST', body: text}).catch(() => {});
const record = (family, id, status, detail) => {
  progress(`${rows.length + 1} ${family} ${id} ${status}`);
  rows.push({family, id, status, ...(detail ?? {})});
  counts[family] ??= {passed: 0, failed: 0, skipped: 0, observed: 0};
  counts[family][status === 'passed' ? 'passed' : status === 'skipped' ? 'skipped' : status === 'observed' ? 'observed' : 'failed']++;
};
const PAD = 256;                       // guard words after the logical extent, filled with a sentinel
const SENTINEL = 0x5eed5eec;           // even, so no |1 input value can equal it
const NONE = 0xffffffff;
const hex = value => `0x${(value >>> 0).toString(16).padStart(8, '0')}`;

const mix = (i, seed) => {
  let h = (Math.imul((i ^ seed) >>> 0, 0x9e3779b1) + 0x7f4a7c15) >>> 0;
  h ^= h >>> 15; h = Math.imul(h, 0x85ebca6b) >>> 0; h ^= h >>> 13; h = Math.imul(h, 0xc2b2ae35) >>> 0; h ^= h >>> 16;
  return h >>> 0;
};
/** Deterministic nonzero-biased data that still contains 0 and 0xFFFFFFFF; words past the logical end are a nonzero poison. */
function inputPattern(length, seed) {
  const out = new Uint32Array(length + PAD);
  for (let i = 0; i < out.length; i++) {
    if (i >= length) { out[i] = ((0xa5a5a5a5 ^ Math.imul(i + 1, 0x01000193)) | 1) >>> 0; continue; }
    let v = (mix(i, seed) | 1) >>> 0;
    if (i % 61 === 2 || i === length - 2) v = 0;
    else if (i % 67 === 3 || i === length - 1) v = NONE;
    out[i] = v;
  }
  return out;
}
/** In-range gather indices for active lanes; every word past the logical end (tail lanes and guard) is out of range on purpose. */
function pickPattern(length, wg, seed) {
  const out = new Uint32Array(length + PAD).fill(NONE);
  for (let i = 0; i < length; i++) out[i] = mix(i, seed ^ 0x5bd1e995) % wg;
  return out;
}
const asWords = bytes => new Uint32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4);
const u32Bytes = values => new Uint8Array(new Uint32Array(values).buffer.slice(0));
const sameWords = (a, b, from = 0, to = Math.min(a.length, b.length)) => { for (let i = from; i < to; i++) if (a[i] !== b[i]) return false; return true; };
function compare(got, want) {
  let mismatches = 0, first = null;
  for (let i = 0; i < want.length; i++) if (got[i] !== want[i]) { mismatches++; first ??= {index: i, got: hex(got[i]), want: hex(want[i])}; }
  return {mismatches, first, lengthsEqual: got.length === want.length};
}

/** The oracle. Workgroup w owns x[w*wg .. w*wg+wg) zero-padded past the logical length; every lane of every workgroup takes part. */
function oracle(kind, {wg, length, x, pick, twice}) {
  const y = new Uint32Array(length), groups = Math.ceil(length / wg), tile = new Uint32Array(wg);
  let fault = NONE;
  for (let w = 0; w < groups; w++) {
    const base = w * wg;
    for (let l = 0; l < wg; l++) tile[l] = base + l < length ? x[base + l] : 0;
    if (kind === 'tile_sum') { let total = 0; for (let l = 0; l < wg; l++) total = (total + tile[l]) >>> 0; for (let l = 0; l < wg && base + l < length; l++) y[base + l] = total; }
    else if (kind === 'tile_scan') { let run = 0; for (let l = 0; l < wg; l++) { run = (run + tile[l]) >>> 0; if (base + l < length) y[base + l] = run; } }
    else for (let l = 0; l < wg && base + l < length; l++) {
      const g = base + l;
      if (kind === 'tile_reverse') y[g] = tile[wg - 1 - l];
      else if (kind === 'tile_phases') y[g] = twice ? (tile[wg - 1 - l] + 1) >>> 0 : tile[l];
      else if (kind === 'tile_phase_first') y[g] = w === 0 ? Math.imul(tile[wg - 1 - l], 3) >>> 0 : tile[l];
      else if (kind === 'tile_gather') { if (pick[g] >= wg) { fault = Math.min(fault, g); y[g] = 0; } else y[g] = tile[pick[g]]; }
      else throw new Error(`no oracle for ${kind}`);
    }
  }
  return {y, fault: fault === NONE ? null : fault};
}

const KERNELS = [
  {id: 'tile_reverse', label: 'tile-reverse', inputs: ['x']},
  {id: 'tile_sum', label: 'tile-sum', inputs: ['x']},
  {id: 'tile_scan', label: 'tile-scan', inputs: ['x']},
  {id: 'tile_phases', label: 'tile-phases', inputs: ['x'], twice: [false, true]},
  {id: 'tile_phase_first', label: 'tile-phase-workgroup', inputs: ['x']},
  {id: 'tile_gather', label: 'tile-gather', inputs: ['pick', 'x']},
];
const PRIME = 1048573;
const lengthsFor = wg => [...new Set([0, 1, 2, wg - 1, wg, wg + 1, 3 * wg + 5, 1025, 4099, ...(wg === 64 || wg === 256 ? [PRIME] : [])])].filter(n => n >= 0);

async function adapterReport() {
  if (!navigator.gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'}); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: 'requestAdapter resolved null'};
  const info = adapter.info ?? {};
  const limits = {};
  for (const name of ['maxStorageBufferBindingSize', 'maxBufferSize', 'maxComputeWorkgroupsPerDimension', 'maxComputeInvocationsPerWorkgroup', 'maxStorageBuffersPerShaderStage', 'maxComputeWorkgroupSizeX', 'maxComputeWorkgroupStorageSize']) limits[name] = adapter.limits[name];
  return {available: true, isFallbackAdapter: adapter.isFallbackAdapter === true, vendor: info.vendor ?? '', architecture: info.architecture ?? '', device: info.device ?? '', description: info.description ?? '', driver: info.driver ?? '', features: [...adapter.features].sort(), limits};
}

const errorText = error => `${error?.code ?? error?.name}: ${error?.message}`;
const faultOf = async promise => { try { await promise; return null; } catch (error) { return error; } };

async function storage(runtime, words) {
  const handle = await runtime.createTypedStorage({elementType: 'u32', length: words.length});
  await runtime.write(handle, u32Bytes(words));
  return handle;
}

/** One full cell: logical extent, guard region, inputs and (for faults) the invalidation of every output. */
async function runCell(runtime, pkg, kernel, wg, length, {twice, seed, plants, family, id, expectFault}) {
  progress(`start ${id}`);
  const x = inputPattern(length, seed);
  const gather = kernel.id === 'tile_gather';
  const pick = gather ? pickPattern(length, wg, seed) : undefined;
  if (pick) for (const [position, value] of plants ?? []) pick[position] = value;
  const y = new Uint32Array(length + PAD).fill(SENTINEL);
  const handles = {};
  for (const name of kernel.inputs) handles[name] = await storage(runtime, name === 'pick' ? pick : x);
  handles.y = await storage(runtime, y);
  const reflection = pkg.reflection;
  const bindings = reflection.bindings.slice(0, -2).map(binding => handles[binding.name]);
  const parameters = reflection.parameters.length ? [twice] : [];
  const want = oracle(kernel.id, {wg, length, x, pick, twice});
  const start = performance.now();
  let outcome;
  try { outcome = {result: await runtime.submitKernel({kernelPackage: pkg.kernelPackage, bindings, parameters, length}).wait()}; } catch (error) { outcome = {error}; }
  const ms = performance.now() - start;
  const detail = {kernel: kernel.label, workgroupSize: wg, length, groups: Math.ceil(length / wg), ms: Math.round(ms * 100) / 100, ...(kernel.twice ? {twice} : {})};
  let status = 'failed';
  const checkInputs = async () => {
    const unchanged = {};
    for (const name of kernel.inputs) unchanged[name] = sameWords(await runtime.readTyped(handles[name]), name === 'pick' ? pick : x);
    return unchanged;
  };
  try {
    if (want.fault !== null || expectFault !== undefined) {
      const error = outcome.error;
      let invalid = false;
      try { await runtime.readTyped(handles.y); } catch (readError) { invalid = readError.code === 'INVALID_RESULT'; }
      const wantLane = want.fault;
      status = wantLane === expectFault && error?.code === 'R005' && error.lane === wantLane && error.hostResolved === undefined && invalid ? 'passed' : 'failed';
      Object.assign(detail, {wantLane, expectedByPlan: expectFault, gotCode: error?.code ?? null, gotLane: error?.lane ?? null, outputsInvalidAfterFault: invalid, ...(outcome.result ? {unexpectedSuccess: true} : {})});
      detail.inputsUnchanged = await checkInputs();
      if (!Object.values(detail.inputsUnchanged).every(Boolean)) status = 'failed';
      // The runtime must stay usable: a clean follow-up dispatch on fresh buffers succeeds and matches the oracle.
      const small = 3 * wg + 5, sx = inputPattern(small, seed ^ 0x77), sp = pickPattern(small, wg, seed ^ 0x77);
      const follow = {};
      if (kernel.inputs.includes('pick')) follow.pick = await storage(runtime, sp);
      follow.x = await storage(runtime, sx); follow.y = await storage(runtime, new Uint32Array(small + PAD).fill(SENTINEL));
      const after = await runtime.submitKernel({kernelPackage: pkg.kernelPackage, bindings: reflection.bindings.slice(0, -2).map(binding => follow[binding.name]), parameters, length: small}).wait();
      const wantAfter = oracle(kernel.id, {wg, length: small, x: sx, pick: sp, twice}).y;
      detail.followUpMatches = compare(asWords(after.value.outputs[0].bytes), wantAfter).mismatches === 0;
      if (!detail.followUpMatches) status = 'failed';
      Object.values(follow).forEach(handle => runtime.dispose(handle));
    } else if (outcome.error) {
      Object.assign(detail, {error: errorText(outcome.error), ...(outcome.error.lane !== undefined ? {gotLane: outcome.error.lane} : {})});
    } else {
      const output = outcome.result.value.outputs;
      const bytes = output[0].bytes;
      const got = asWords(bytes), diff = compare(got, want.y);
      const fullY = await runtime.readTyped(handles.y);
      const guardUntouched = sameWords(fullY, y, length, length + PAD);
      const logicalMatchesReadback = sameWords(fullY, got, 0, length);
      const inputsUnchanged = await checkInputs();
      Object.assign(detail, {outputBindings: output.length, outputBytes: bytes.byteLength, mismatches: diff.mismatches, ...(diff.first ? {firstDiff: diff.first} : {}), guardUntouched, logicalMatchesReadback, inputsUnchanged});
      status = output.length === 1 && bytes.byteLength === length * 4 && diff.mismatches === 0 && guardUntouched && logicalMatchesReadback && Object.values(inputsUnchanged).every(Boolean) ? 'passed' : 'failed';
    }
  } catch (error) { Object.assign(detail, {error: errorText(error)}); status = 'failed'; }
  record(family, id, status, detail);
  for (const handle of Object.values(handles)) { try { runtime.dispose(handle); } catch { /* invalidated outputs are released with the runtime */ } }
}

function faultPlans(wg) {
  const plans = [
    {id: 'single-failing-lane', length: 3 * wg + 5, plants: [[3 * wg + 2, wg]], expect: 3 * wg + 2},
    {id: 'first-lane', length: wg + 1, plants: [[0, wg]], expect: 0},
    {id: 'u32-max-index', length: 1025, plants: [[700, NONE]], expect: 700},
    {id: 'several-failing-minimum-reported', length: 4099, plants: [[4098, wg + 5], [2733, NONE], [1366, wg], [3000, 0x80000000]], expect: 1366},
    {id: 'last-active-lane-with-failing-tail', length: 2 * wg + 1, plants: [[2 * wg, wg + 1]], expect: 2 * wg},
  ];
  if (wg >= 2) plans.push({id: 'failing-tail-only-no-fault', length: wg + 1, plants: [], expect: null});
  if (wg === 64 || wg === 256) plans.push({id: 'prime-three-failing-minimum', length: PRIME, plants: [[900000, wg], [524287, NONE], [PRIME - 1, 999999]], expect: 524287});
  return plans;
}

/** Raw WebGPU execution of an arbitrary WGSL text (controls only: the runtime refuses any package whose digest no longer matches). */
async function rawHarness(reflection) {
  const adapter = await navigator.gpu.requestAdapter({powerPreference: 'high-performance'});
  const device = await adapter.requestDevice({requiredLimits: {maxComputeWorkgroupSizeX: 256, maxComputeInvocationsPerWorkgroup: 256, maxComputeWorkgroupStorageSize: 1024}, label: 'khan structured control'});
  const uncaptured = [];
  device.addEventListener('uncapturederror', event => uncaptured.push(String(event.error?.message ?? event.error)));
  const compile = async code => {
    const module = device.createShaderModule({code});
    const info = await module.getCompilationInfo();
    const messages = info.messages.map(({type, message, lineNum, linePos, offset, length}) => ({type, message, lineNum, linePos, offset, length}));
    device.pushErrorScope('validation');
    let pipeline = null, pipelineError = null;
    try { pipeline = await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint: reflection.entryPoint}}); } catch (error) { pipelineError = `${error?.name}: ${error?.message}`; }
    const scope = await device.popErrorScope();
    return {module, pipeline, messages, pipelineError, validationError: scope ? scope.message : null};
  };
  const run = async (pipeline, x, length, wg) => {
    const make = (size, usage) => device.createBuffer({size: Math.max(16, size), usage});
    const S = GPUBufferUsage;
    const bx = make(x.byteLength, S.STORAGE | S.COPY_DST), by = make((length + PAD) * 4, S.STORAGE | S.COPY_SRC | S.COPY_DST), bp = make(16, S.UNIFORM | S.COPY_DST), bf = make(4, S.STORAGE | S.COPY_SRC | S.COPY_DST);
    const rb = make(length * 4, S.MAP_READ | S.COPY_DST), rf = make(4, S.MAP_READ | S.COPY_DST);
    device.queue.writeBuffer(bx, 0, x); device.queue.writeBuffer(by, 0, new Uint32Array(length + PAD).fill(SENTINEL)); device.queue.writeBuffer(bp, 0, new Uint32Array([length, 0, 0, 0])); device.queue.writeBuffer(bf, 0, new Uint32Array([NONE]));
    const group = device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: [bx, by, bp, bf].map((buffer, binding) => ({binding, resource: {buffer}}))});
    const encoder = device.createCommandEncoder(), pass = encoder.beginComputePass();
    pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(Math.ceil(length / wg), 1, 1); pass.end();
    encoder.copyBufferToBuffer(by, 0, rb, 0, length * 4); encoder.copyBufferToBuffer(bf, 0, rf, 0, 4);
    device.queue.submit([encoder.finish()]);
    await rb.mapAsync(GPUMapMode.READ); await rf.mapAsync(GPUMapMode.READ);
    const out = new Uint32Array(rb.getMappedRange().slice(0)), fault = new Uint32Array(rf.getMappedRange().slice(0))[0];
    rb.unmap(); rf.unmap(); [bx, by, bp, bf, rb, rf].forEach(buffer => buffer.destroy());
    return {out, fault};
  };
  return {device, compile, run, uncaptured, destroy: () => device.destroy()};
}

async function controls(adapterInfo, scenarios) {
  const controlLimits = adapterInfo.limits;
  if (controlLimits.maxComputeInvocationsPerWorkgroup < 256 || controlLimits.maxComputeWorkgroupSizeX < 256) {
    record('control-no-barrier', 'workgroup-256-unavailable', 'skipped', {reason: `adapter maxComputeInvocationsPerWorkgroup=${controlLimits.maxComputeInvocationsPerWorkgroup} < 256`});
    return;
  }
  const wg = 256;
  for (const control of scenarios.controls) {
    const kernel = KERNELS.find(candidate => candidate.id === control.kernel);
    const reflection = control.reflection, original = await (await fetch(control.original)).text(), noBarrier = await (await fetch(control.noBarrier)).text(), divergent = await (await fetch(control.divergent)).text();
    const harness = await rawHarness(reflection);
    try {
      // Positive control + race observation: the same harness runs the unmodified output (must match) and the barrier-free text (observed).
      const compiled = {original: await harness.compile(original), noBarrier: await harness.compile(noBarrier)};
      for (const [name, c] of Object.entries(compiled)) if (!c.pipeline) { record(name === 'original' ? 'control-positive' : 'control-no-barrier', `${control.label}/${name}`, 'failed', {messages: c.messages, pipelineError: c.pipelineError, validationError: c.validationError}); }
      for (const length of [1025, 4099, 262144, PRIME]) {
        const reps = length > 100000 ? 6 : 12;
        for (const [name, c] of Object.entries(compiled)) {
          if (!c.pipeline) continue;
          let runsWithMismatch = 0, mismatchedCells = 0, totalCells = 0, first = null, faults = 0;
          for (let rep = 0; rep < reps; rep++) {
            const x = inputPattern(length, 0xc0de + rep * 131 + length);
            const {out, fault} = await harness.run(c.pipeline, x, length, wg);
            const diff = compare(out, oracle(kernel.id, {wg, length, x}).y);
            if (diff.mismatches) { runsWithMismatch++; mismatchedCells += diff.mismatches; first ??= {rep, ...diff.first}; }
            totalCells += length; if (fault !== NONE) faults++;
          }
          const detail = {kernel: control.label, workgroupSize: wg, length, runs: reps, runsWithMismatch, mismatchedCells, totalCells, firstDiff: first, faultWordsSet: faults, barriersRemoved: name === 'noBarrier' ? control.barriersRemoved : 0};
          if (name === 'original') record('control-positive', `${control.label}/unmodified/n${length}`, runsWithMismatch === 0 && faults === 0 ? 'passed' : 'failed', detail);
          else record('control-no-barrier', `${control.label}/no-barrier/n${length}`, 'observed', {...detail, note: 'a missing barrier is a data race; a run with zero mismatches proves nothing about the race'});
        }
      }
      // Divergent barrier: the browser's own shader compiler must refuse it; the unmodified text is the positive control.
      const bad = await harness.compile(divergent);
      const rejected = bad.messages.some(message => message.type === 'error') || bad.pipelineError !== null || bad.validationError !== null;
      record('control-divergent', `${control.label}/divergent-barrier-compile`, rejected && compiled.original.messages.every(message => message.type !== 'error') ? 'passed' : 'failed', {
        kernel: control.label, edit: control.divergentEdit, compilationMessages: bad.messages, pipelineError: bad.pipelineError, validationError: bad.validationError, pipelineCreated: bad.pipeline !== null,
        unmodifiedCompilationMessages: compiled.original.messages, uncapturedErrors: harness.uncaptured.slice(),
      });
    } finally { harness.destroy(); }
  }
}

async function main() {
  const scenarios = await (await fetch('/scenarios.json')).json();
  const adapter = await adapterReport();
  const refuse = async (id, expectedCodes, options) => {
    try { const runtime = await GpuRuntime.create(options); runtime.destroy(); refusals.push({id, status: 'failed', observed: 'created a runtime', expected: expectedCodes}); }
    catch (error) { refusals.push({id, status: expectedCodes.includes(error.code) ? 'passed' : 'failed', observed: error.code ?? `${error?.name}: ${error?.message}`, expected: expectedCodes}); }
  };
  if (!adapter.available) {
    await refuse('no-adapter-typed-refusal', ['GPU_UNAVAILABLE', 'ADAPTER_UNAVAILABLE'], {});
    return {adapter, rows, counts, refusals, ran: false};
  }
  const budgetBytes = 512 * 1024 * 1024;
  const maxWorkgroup = Math.min(adapter.limits.maxComputeInvocationsPerWorkgroup, adapter.limits.maxComputeWorkgroupSizeX);
  for (const wg of scenarios.workgroupSizes) {
    if (wg > maxWorkgroup) { record('skipped', `workgroup-${wg}`, 'skipped', {workgroupSize: wg, reason: `workgroup size ${wg} exceeds the adapter's maxComputeInvocationsPerWorkgroup=${adapter.limits.maxComputeInvocationsPerWorkgroup} / maxComputeWorkgroupSizeX=${adapter.limits.maxComputeWorkgroupSizeX}`}); continue; }
    for (const kernel of KERNELS) {
      const entry = scenarios.packages[`${kernel.id}/${wg}`];
      let runtime;
      try {
        const wgsl = new Uint8Array(await (await fetch(entry.wgsl)).arrayBuffer());
        const reflection = await (await fetch(entry.reflection)).json();
        const kernelPackage = await loadKernelPackage(wgsl, reflection, {sha256: entry.sha256});
        const pkg = {kernelPackage, reflection};
        runtime = await GpuRuntime.create({kernelPackage, budgetBytes});
        const variants = kernel.twice ?? [undefined];
        for (const twice of variants) {
          const suffix = twice === undefined ? '' : `-${twice ? 'twice' : 'once'}`;
          for (const length of lengthsFor(wg)) {
            const id = `${kernel.label}${suffix}/wg${wg}/n${length}`;
            await runCell(runtime, pkg, kernel, wg, length, {twice, seed: (KERNELS.indexOf(kernel) * 1000003 + wg * 7919 + length) >>> 0, family: 'structured', id});
          }
        }
        if (kernel.id === 'tile_gather') {
          for (const plan of faultPlans(wg)) {
            const id = `${kernel.label}/wg${wg}/fault/${plan.id}`;
            await runCell(runtime, pkg, kernel, wg, plan.length, {seed: (wg * 31 + plan.length) >>> 0, plants: plan.plants, family: 'structured-fault', id, expectFault: plan.expect === null ? undefined : plan.expect});
          }
          if (wg === 1) record('skipped', `${kernel.label}/wg1/fault/failing-tail-only-no-fault`, 'skipped', {workgroupSize: 1, reason: 'a workgroup of one invocation has no tail invocations'});
        }
      } catch (error) { record('structured', `${kernel.label}/wg${wg}/package`, 'failed', {error: errorText(error), stack: String(error?.stack ?? '').slice(0, 600)}); }
      finally { runtime?.destroy(); }
    }
  }
  await controls(adapter, scenarios);
  return {adapter, rows, counts, refusals, ran: true};
}

try {
  const report = await main();
  await post({ok: true, page: {userAgent: navigator.userAgent, secureContext: globalThis.isSecureContext}, report});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error), partial: {rows, counts, refusals}});
}
