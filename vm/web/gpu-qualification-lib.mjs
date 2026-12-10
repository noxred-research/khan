// Shared scenario logic for the production GPU VM host qualification (P012-T04). Imported by the browser page and by Node tests.
// Every GPU result flows through the production host (createGpuVmSession + GpuRuntime private brand); the oracle is the native CPU
// VM and the independent Python reference, both recorded in the generated corpus. Raw-device probes are labelled negative controls
// and never substitute for host evidence.
import {GpuRuntime} from '../../web/runtime.mjs';
import {GpuVmError, createGpuVmSession, loadGpuVmPackage, validateGpuVmControlWords} from './gpu-host.mjs';
import {gpuVmPackageData} from './gpu-package.mjs';
import {checkVmWgsl, staticCheckMutations} from './gpu-static-check.mjs';

export const FORMS = ['switch', 'select-chain'];
export const FAMILIES = ['same-pc', 'distinct-pc', 'continuation-fault', 'under-dispatch', 'lane-collision', 'static-wgsl'];

export function ordered(value) {
  if (Array.isArray(value)) return value.map(ordered);
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).sort().map(key => [key, ordered(value[key])]));
  return value;
}
export function sameJson(a, b) { return JSON.stringify(ordered(a)) === JSON.stringify(ordered(b)); }
export function firstDifference(a, b, path = '') {
  if (sameJson(a, b)) return null;
  if (Array.isArray(a) && Array.isArray(b) && a.length === b.length) {
    for (let i = 0; i < a.length; i++) { const inner = firstDifference(a[i], b[i], `${path}[${i}]`); if (inner) return inner; }
  } else if (a && b && typeof a === 'object' && typeof b === 'object' && !Array.isArray(a) && !Array.isArray(b)) {
    for (const key of Object.keys(a)) { const inner = firstDifference(a[key], b[key], `${path}.${key}`); if (inner) return inner; }
  }
  return {path, got: JSON.stringify(a)?.slice(0, 120), want: JSON.stringify(b)?.slice(0, 120)};
}
async function rejection(operation) {
  try { await operation(); return null; } catch (error) { return error; }
}

/** Launch shapes the production host must refuse before any device access. `lanes` is the case's lane count. */
export function launchShapeCases(options) {
  const lanes = options.launch.lanes, hasPartitions = options.memory.lane_partitioned.length > 0, hasInitial = options.initial !== null;
  const shape = (family, id, mutate, codes) => ({family, id, mutate, codes});
  const rows = [
    shape('under-dispatch', 'workgroups-x-one-short', o => { o.launch.workgroups[0] = lanes - 1; }, ['VM_LAUNCH']),
    shape('under-dispatch', 'workgroups-x-single-group', o => { o.launch.workgroups[0] = 1; }, ['VM_LAUNCH']),
    shape('under-dispatch', 'workgroups-x-zero', o => { o.launch.workgroups[0] = 0; }, ['VM_LAUNCH']),
    shape('under-dispatch', 'workgroups-x-half', o => { o.launch.workgroups[0] = Math.floor(lanes / 2); }, ['VM_LAUNCH']),
    shape('under-dispatch', 'workgroups-all-zero', o => { o.launch.workgroups = [0, 0, 0]; }, ['VM_LAUNCH']),
    shape('under-dispatch', 'declared-lanes-one-short-dispatch-full', o => { o.launch.lanes = lanes - 1; }, ['VM_LAUNCH']),
    shape('under-dispatch', 'dispatch-two-dimensional-product-short', o => { o.launch.workgroups = [Math.floor(lanes / 2), 1, 1]; o.launch.lanes = lanes; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroups-x-over-by-one', o => { o.launch.workgroups[0] = lanes + 1; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroups-x-double', o => { o.launch.workgroups[0] = lanes * 2; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroup-size-two-same-count', o => { o.launch.workgroup_size = 2; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroup-size-lanes-single-group', o => { o.launch.workgroup_size = lanes; o.launch.workgroups = [1, 1, 1]; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroups-y-two-duplicates-x-ids', o => { o.launch.workgroups = [lanes, 2, 1]; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroups-z-two-duplicates-x-ids', o => { o.launch.workgroups = [lanes, 1, 2]; }, ['VM_LAUNCH']),
    shape('lane-collision', 'workgroups-2d-split-half-x', o => { o.launch.workgroups = [Math.floor(lanes / 2), 2, 1]; }, ['VM_LAUNCH']),
    shape('lane-collision', 'lanes-zero', o => { o.launch.lanes = 0; o.launch.workgroups = [0, 1, 1]; }, ['VM_LAUNCH']),
    shape('lane-collision', 'lanes-over-canonical-limit', o => { o.launch.lanes = 4097; o.launch.workgroups = [4097, 1, 1]; }, ['VM_LAUNCH']),
  ];
  if (hasPartitions) {
    rows.push(
      shape('lane-collision', 'partitions-fewer-than-invocations', o => { o.launch.lanes = lanes + 1; o.launch.workgroups = [lanes + 1, 1, 1]; o.memory.lane_partitioned.push(0, 0); }, ['VM_LAUNCH']),
      shape('lane-collision', 'partitions-more-than-invocations', o => { o.launch.lanes = lanes - 1; o.launch.workgroups = [lanes - 1, 1, 1]; }, ['VM_LAUNCH']),
      shape('under-dispatch', 'lane-partitioned-backing-one-word-short', o => { o.memory.lane_partitioned.pop(); }, ['VM_BOUNDS']),
    );
  }
  if (hasInitial) {
    rows.push(
      shape('lane-collision', 'initial-rows-duplicate-extra-lane', o => { o.initial.push([...o.initial.at(-1)]); }, ['VM_INPUT', 'VM_QUOTA']),
      shape('under-dispatch', 'initial-rows-one-short', o => { o.initial.pop(); }, ['VM_INPUT', 'VM_QUOTA']),
    );
  }
  return rows;
}

export async function loadCasePackage(fetchBytes, info) { return loadGpuVmPackage(await fetchBytes(info.artifact), {sha256: info.sha256}); }

/** One host-refusal row: the host must throw GpuVmError with an allowed code and leave the runtime untouched. */
export async function hostRefusalRow(shapeCase, base, vmPackage, runtime) {
  const options = {vmPackage, runtime, ...structuredClone(base.options)};
  shapeCase.mutate(options);
  const before = runtime?.snapshot() ?? null;
  let session = null;
  const error = await rejection(async () => { session = await createGpuVmSession(options); });
  const after = runtime?.snapshot() ?? null;
  session?.dispose();
  const untouched = runtime === null || (before.allocatedBytes === after.allocatedBytes && before.pendingJobs === after.pendingJobs && after.pendingJobs === 0);
  const refused = error instanceof GpuVmError && shapeCase.codes.includes(error.code);
  return {family: shapeCase.family, id: `${base.name}/${shapeCase.id}`, status: refused && untouched ? 'passed' : 'failed',
    detail: {mutation: shapeCase.id, expectedCodes: shapeCase.codes, observedCode: error?.code ?? null, observedClass: error?.constructor?.name ?? null,
      message: error?.message?.slice(0, 120) ?? null, deviceUntouched: untouched, sessionCreated: session !== null}};
}

export function staticRows(packages) {
  const rows = [];
  for (const form of FORMS) {
    const selected = packages.filter(entry => entry.form === form);
    const failures = selected.map(entry => ({id: entry.id, result: checkVmWgsl(entry.code)})).filter(entry => !entry.result.ok);
    const sample = selected.length ? checkVmWgsl(selected[0].code) : null;
    rows.push({family: 'static-wgsl', id: `all-dispatched-packages-${form}`, form, status: failures.length === 0 && selected.length > 0 ? 'passed' : 'failed',
      detail: {packagesChecked: selected.length, failures: failures.slice(0, 5).map(entry => ({id: entry.id, findings: entry.result.findings})), facts: sample?.facts ?? null}});
  }
  return rows;
}
export function staticMutationRows(templates) {
  return Object.entries(templates).flatMap(([form, source]) => {
    const clean = checkVmWgsl(source);
    const rows = [{family: 'static-wgsl', id: `generated-${form}-template`, form, status: clean.ok ? 'passed' : 'failed', detail: {findings: clean.findings, facts: clean.facts}}];
    for (const mutation of staticCheckMutations(source)) {
      const result = checkVmWgsl(mutation.code), hit = result.findings.some(finding => finding.rule === mutation.rule);
      rows.push({family: 'static-wgsl', id: `negative-control/${form}/${mutation.id}`, form, status: !result.ok && hit ? 'passed' : 'failed',
        detail: {expectedRule: mutation.rule, observedRules: [...new Set(result.findings.map(finding => finding.rule))]}});
    }
    return rows;
  });
}

/** Runs one corpus case/form through the real production host; returns a row. */
export async function scenarioRow(c, info, runtime, fetchBytes) {
  const row = {family: c.family ?? 'baseline', id: c.name, form: info.form, status: 'failed', detail: {lanes: c.options.launch.lanes}};
  const live = [], started = performance.now();
  try {
    const vmPackage = await loadCasePackage(fetchBytes, info);
    const options = () => ({vmPackage, runtime, ...structuredClone(c.options)});
    const session = await createGpuVmSession(options()); live.push(session);
    if (!Object.isFrozen(session) || 'device' in session || 'buffer' in session) throw new Error('GPU session leaks raw authority');
    let result = await session.run();
    const steps = [result.observation.status], negatives = {};
    const compare = (index) => { const diff = firstDifference(result.observation, c.cpu[index]); if (diff) throw new Error(`step ${index}: GPU differs from CPU oracle at ${diff.path}: got ${diff.got} want ${diff.want}`); };
    compare(0);
    for (const [index, refill] of c.refills.entries()) {
      if (index === 0) {
        // Authenticated checkpoint tamper, copied authority and u32 refill overflow must be refused while the ticket stays live.
        const checkpoint = session.snapshot();
        for (const at of [0, 12, 28, 60, 64, 68, 72, 128]) {
          const altered = new Uint8Array(checkpoint); altered[at] ^= 1;
          const error = await rejection(() => session.resume(result.continuation, 0, altered));
          if (error?.code !== 'VM_CONTINUATION') throw new Error(`tampered checkpoint byte ${at} was not refused (${error?.code})`);
        }
        const copied = await rejection(() => session.resume({...result.continuation}, 0));
        if (copied?.code !== 'VM_CONTINUATION') throw new Error(`copied continuation authority not refused (${copied?.code})`);
        negatives.tamperedCheckpointBytes = 8; negatives.copiedAuthority = copied.code;
      }
      const previous = result.continuation; result = await session.resume(previous, refill);
      compare(index + 1); steps.push(result.observation.status);
      const replay = await rejection(() => session.resume(previous, 0));
      if (replay?.code !== 'VM_CONTINUATION') throw new Error(`consumed continuation replay not refused (${replay?.code})`);
      negatives.consumedReplay = replay.code;
    }
    const finalStatus = result.observation.status;
    if (finalStatus === 'Faulted') {
      // Faulted sessions hold no continuation and refuse any further quantum; the first fault code stays observable and stable.
      const again = await rejection(() => session.run()), resume = await rejection(() => session.resume(result.continuation, 0));
      const first = session.observation(), second = session.observation();
      if (again?.code !== 'VM_ORDER' || resume?.code !== 'VM_CONTINUATION' || result.continuation !== null) throw new Error(`faulted session accepted more work (${again?.code}/${resume?.code})`);
      if (!sameJson(first, second) || !sameJson(first.lanes.map(lane => lane.fault), c.cpu.at(-1).lanes.map(lane => lane.fault))) throw new Error('first fault codes changed after the faulting dispatch');
      if (session.inspect().state !== 'Faulted') throw new Error('inspect() does not report Faulted');
      negatives.faultedRunRefused = again.code; negatives.faultedResumeRefused = resume.code;
    }
    for (const [key, value] of Object.entries(c.manual)) {
      const actual = key === 'faults' ? result.observation.lanes.map(lane => lane.fault) : key === 'zero_flags' ? result.observation.lanes.map(lane => lane.zero)
        : key === 'lane_executed' ? result.observation.lanes.map(lane => lane.executed) : result.observation[key];
      if (!sameJson(actual, value)) throw new Error(`manual oracle ${key} differs`);
    }
    if (!sameJson(c.reference, c.cpu.at(-1))) throw new Error('corpus reference and CPU oracle disagree');
    session.dispose(); live.length = 0;
    const idle = runtime.snapshot();
    if (idle.allocatedBytes !== 0 || idle.pendingJobs !== 0) throw new Error('session disposal retained resources');
    Object.assign(row.detail, {status: finalStatus, dispatches: steps.length, steps: steps.length > 12 ? [...steps.slice(0, 4), '…', ...steps.slice(-2)] : steps, executed: result.observation.executed, padding: result.observation.padding,
      distinctFinalPcs: c.distinctFinalPcs ?? null, distinctExecutedCounts: c.distinctExecutedCounts ?? null, faults: finalStatus === 'Faulted' ? [...new Set(result.observation.lanes.map(lane => lane.fault))].sort() : null, negatives,
      packageSha256: info.sha256, elapsedMs: Math.round(performance.now() - started)});
    row.status = 'passed';
  } catch (error) {
    row.detail.error = String(error?.stack ?? error).slice(0, 400); row.detail.code = error?.code ?? null;
    row.detail.elapsedMs = Math.round(performance.now() - started);
  } finally { for (const session of live) session.dispose(); }
  return row;
}

// ---- Host readback predicate over CPU-oracle control words (Node-level, no device) -------------------------------------------
export function controlWordsFromObservation(data, observation, generation, revision) {
  const digest = words(Uint8Array.from(data.programSha256.match(/../g), value => Number.parseInt(value, 16)));
  return observation.lanes.flatMap(lane => [1, 1, generation, revision, ...digest, lane.pc, lane.sp, lane.zero, lane.halted, lane.fault, lane.fuel, lane.executed, lane.padding,
    ...lane.registers, ...Array(64 - lane.registers.length).fill(0), ...lane.stack]);
}
/** Mutations a missed or doubled lane would leave in the readback; the production predicate must refuse each and accept the exact result. */
export function readbackPredicateRows(c, vmPackage, form) {
  const data = gpuVmPackageData(vmPackage), stride = data.reflection.controlLaneWords, lanes = c.options.launch.lanes, launch = c.options.launch;
  const exact = controlWordsFromObservation(data, c.cpu[0], 1, 1), before = Array(exact.length).fill(0), slots = Math.min(launch.fuel, launch.quantum);
  const attempt = mutate => {
    const copy = exact.slice(); mutate(copy);
    try { validateGpuVmControlWords({data, lanes, resourceGeneration: 1, revision: 0, nextFuel: launch.fuel, slots, words: copy, before}); return {accepted: true}; }
    catch (error) { return {accepted: false, code: error.code ?? null}; }
  };
  const lane = index => index * stride;
  const rows = [['exact-oracle-words-accepted', 'under-dispatch', () => {}, true],
    ['last-lane-unreached-revision-zero', 'under-dispatch', w => { w[lane(lanes - 1) + 3] = 0; w[lane(lanes - 1) + 18] = 0; w[lane(lanes - 1) + 19] = 0; }, false],
    ['first-lane-unreached-revision-zero', 'under-dispatch', w => { w[3] = 0; w[18] = 0; w[19] = 0; }, false],
    ['tail-half-unreached', 'under-dispatch', w => { for (let i = Math.floor(lanes / 2); i < lanes; i++) w[lane(i) + 3] = 0; }, false],
    ['lane-fuel-not-consumed', 'under-dispatch', w => { w[lane(lanes - 1) + 17] += slots; }, false],
    ['lane-slot-accounting-short', 'under-dispatch', w => { w[lane(lanes - 1) + 19] = Math.max(0, w[lane(lanes - 1) + 19] - 1); }, false],
    ['lane-advanced-twice', 'lane-collision', w => { w[lane(lanes - 1) + 3] = 2; }, false],
    ['lane-slots-counted-twice', 'lane-collision', w => { w[lane(0) + 19] += slots; }, false],
    ['stale-resource-generation', 'lane-collision', w => { w[lane(lanes - 1) + 2] = 2; }, false],
    ['program-digest-mismatch', 'lane-collision', w => { w[lane(lanes - 1) + 4] ^= 1; }, false],
  ].map(([id, family, mutate, accepted]) => {
    const verdict = attempt(mutate);
    return {family, id: `${c.name}/predicate/${id}`, form, status: verdict.accepted === accepted && (accepted || verdict.code === 'VM_PROTOCOL') ? 'passed' : 'failed',
      detail: {role: 'host-readback-predicate-over-cpu-oracle-words-not-device-evidence', verdict}};
  });
  return rows;
}

// ---- Raw-device negative controls --------------------------------------------------------------------------------------------
const words = bytes => { const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); return Array.from({length: bytes.byteLength / 4}, (_, i) => view.getUint32(i * 4, true)); };
const toBytes = list => { const out = new Uint8Array(Math.max(4, list.length * 4)), view = new DataView(out.buffer); list.forEach((word, i) => view.setUint32(i * 4, word, true)); return out; };

/** Dispatch the package's own WGSL with arbitrary workgroup counts, bypassing the host's exact-dispatch check. Not a production path. */
export async function rawDispatch(device, vmPackage, c, groups, generation = 1) {
  const data = gpuVmPackageData(vmPackage), p = data.verified, stride = data.reflection.controlLaneWords, launch = c.options.launch, lanes = launch.lanes;
  const digest = words(Uint8Array.from(data.programSha256.match(/../g), value => Number.parseInt(value, 16)));
  const initial = lanes => Array.from({length: lanes}, (_, lane) => [1, 1, generation, 0, ...digest, p.entry, 0, 0, 0, 0, launch.fuel, 0, 0,
    ...(c.options.initial === null ? Array(64).fill(0) : [...c.options.initial[lane], ...Array(64 - c.options.initial[lane].length).fill(0)]), ...Array(64).fill(0)]).flat();
  const control = initial(lanes);
  const parameters = [p.instructions.length * 4, p.register_types.length, p.stack_limit, p.constants.length, p.regions.length, lanes, launch.quantum, launch.fuel, 1, 1, generation, 0, ...digest];
  const usage = GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST;
  const make = (contents, flags = usage) => { const bytes = contents instanceof Uint8Array ? contents : toBytes(contents), buffer = device.createBuffer({size: bytes.byteLength, usage: flags}); device.queue.writeBuffer(buffer, 0, bytes); return buffer; };
  const memory = c.options.memory;
  const buffers = [make(data.imageWords), make(memory.read_only), make([...memory.lane_partitioned, ...Array(lanes).fill(0)]), make(memory.atomic), make(control), make(parameters, GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST)];
  const module = device.createShaderModule({code: data.code});
  const pipeline = await device.createComputePipelineAsync({layout: 'auto', compute: {module, entryPoint: 'khan_vm'}});
  const group = device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: buffers.map((buffer, binding) => ({binding, resource: {buffer}}))});
  const readbacks = [4, 2, 3].map(index => device.createBuffer({size: buffers[index].size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ}));
  const encoder = device.createCommandEncoder(), pass = encoder.beginComputePass();
  pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(...groups); pass.end();
  [4, 2, 3].forEach((index, i) => encoder.copyBufferToBuffer(buffers[index], 0, readbacks[i], 0, buffers[index].size));
  device.pushErrorScope('validation'); device.queue.submit([encoder.finish()]);
  const scopeError = await device.popErrorScope();
  const out = [];
  for (const readback of readbacks) { await readback.mapAsync(GPUMapMode.READ); out.push(words(new Uint8Array(readback.getMappedRange().slice(0)))); readback.unmap(); }
  [...buffers, ...readbacks].forEach(buffer => buffer.destroy());
  return {data, lanes, stride, before: control, control: out[0], lane: out[1], atomic: out[2], generation, scopeError: scopeError?.message ?? null, fuel: launch.fuel, quantum: launch.quantum};
}
function validates(run, lanes = run.lanes) {
  try {
    validateGpuVmControlWords({data: run.data, lanes, resourceGeneration: run.generation, revision: 0, nextFuel: run.fuel, slots: Math.min(run.fuel, run.quantum), words: run.control.slice(0, lanes * run.stride), before: run.before.slice(0, lanes * run.stride)});
    return {accepted: true};
  } catch (error) { return {accepted: false, code: error.code ?? null, message: error.message}; }
}
const laneRevisions = (run, upto = run.lanes) => Array.from({length: upto}, (_, lane) => run.control[lane * run.stride + 3]);
const controlMatchesOracle = (run, c) => c.cpu[0].lanes.every((lane, i) => {
  const s = run.control.slice(i * run.stride, (i + 1) * run.stride);
  return s[12] === lane.pc && s[13] === lane.sp && s[14] === lane.zero && s[15] === lane.halted && s[16] === lane.fault && s[17] === lane.fuel && s[18] === lane.executed && s[19] === lane.padding &&
    lane.registers.every((value, r) => s[20 + r] === value);
});

/** Raw probes on one case/form. Under-dispatch must be detected by the host's own readback predicate; collision/over-dispatch is observed only. */
export async function rawProbeRows(device, c, info, fetchBytes) {
  const vmPackage = await loadCasePackage(fetchBytes, info), lanes = c.options.launch.lanes, rows = [];
  const exact = await rawDispatch(device, vmPackage, c, [lanes, 1, 1]);
  const exactCheck = validates(exact), faithful = controlMatchesOracle(exact, c);
  rows.push({family: 'under-dispatch', id: `${c.name}/raw-exact-dispatch-harness-fidelity`, form: info.form, status: exact.scopeError === null && faithful && (exactCheck.accepted || c.cpu[0].lanes.some(lane => lane.fault !== 0)) ? 'passed' : 'failed',
    detail: {role: 'raw-device-harness-control', scopeError: exact.scopeError, controlMatchesCpuOracle: faithful, hostPredicate: exactCheck}});
  for (const [label, groups] of [['one-short', [lanes - 1, 1, 1]], ['single-group', [1, 1, 1]], ['zero-groups', [0, 1, 1]]]) {
    const run = await rawDispatch(device, vmPackage, c, groups), verdict = validates(run), revisions = laneRevisions(run);
    const untouched = revisions.filter(value => value === 0).length;
    rows.push({family: 'under-dispatch', id: `${c.name}/raw-device-${label}`, form: info.form, status: !verdict.accepted && verdict.code === 'VM_PROTOCOL' && untouched === lanes - groups[0] ? 'passed' : 'failed',
      detail: {role: 'raw-device-detection', groups, lanesNeverReached: untouched, expectedUnreached: lanes - groups[0], hostReadbackPredicate: verdict, scopeError: run.scopeError}});
  }
  for (const [label, groups] of [['over-by-one', [lanes + 1, 1, 1]], ['y-two', [lanes, 2, 1]], ['z-two', [lanes, 1, 2]]]) {
    const run = await rawDispatch(device, vmPackage, c, groups), verdict = validates(run), revisions = laneRevisions(run);
    const matches = controlMatchesOracle(run, c), memoryMatches = sameJson({lane: run.lane.slice(0, c.options.memory.lane_partitioned.length), atomic: run.atomic.slice(0, c.options.memory.atomic.length)}, {lane: c.cpu[0].memory.lane_partitioned, atomic: c.cpu[0].memory.atomic});
    rows.push({family: 'lane-collision', id: `${c.name}/raw-device-${label}`, form: info.form, status: 'observed',
      detail: {role: 'raw-device-negative-control-not-a-production-path', groups, hostReadbackPredicate: verdict, revisionsAllOne: revisions.every(value => value === 1), controlEqualsCpuOracle: matches, guestMemoryEqualsCpuOracle: memoryMatches,
        collisionCorruptedGuestMemory: !memoryMatches, corruptionUndetectedByReadbackPredicate: !memoryMatches && verdict.accepted, scopeError: run.scopeError,
        note: 'the production host refuses these shapes before submission; this probe only records what the device does if the refusal were absent'}});
  }
  return rows;
}

export async function adapterReport(gpu = globalThis.navigator?.gpu) {
  if (!gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await gpu.requestAdapter({powerPreference: 'high-performance'}); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: 'requestAdapter resolved null'};
  const info = adapter.info ?? {};
  const limits = Object.fromEntries(['maxStorageBuffersPerShaderStage', 'maxUniformBuffersPerShaderStage', 'maxUniformBufferBindingSize', 'maxBindingsPerBindGroup', 'maxComputeWorkgroupsPerDimension', 'maxComputeInvocationsPerWorkgroup', 'maxStorageBufferBindingSize', 'maxBufferSize'].map(name => [name, adapter.limits[name]]));
  return {available: true, vendor: info.vendor ?? '', architecture: info.architecture ?? '', device: info.device ?? '', description: info.description ?? '', isFallbackAdapter: adapter.isFallbackAdapter === true || info.isFallbackAdapter === true,
    features: [...adapter.features].sort(), limits};
}
export {GpuRuntime};
