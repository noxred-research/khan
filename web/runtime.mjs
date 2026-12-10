import { SAXPY_WGSL, SAXPY_REFLECTION } from './shaders/saxpy.mjs';
import {kernelPackageData, packKernelParameters} from './kernel-package.mjs';
import {collectivePackageData} from './collective-package.mjs';
import {histogramPackageData} from './histogram-package.mjs';
import {collectiveDagPackageData} from './collective-dag-package.mjs';
import {transposePackageData} from './transpose-package.mjs';
import {tileMatmulPackageData, softmaxPackageData} from './tile-packages.mjs';
import {gpuVmPackageData} from '../vm/web/gpu-package.mjs';
import {consumeGpuVmRequest} from '../vm/web/gpu-host.mjs';
import {bytes as ownedBytes} from '../vm/web/contract.mjs';
import {adapterKind} from './adapter-kind.mjs';
import {BufferPoolModel} from './gpu-pool.mjs';
import {CAPABILITY_REASONS, SelectionError, mintProbe, selectImplementation} from './implementation-selection.mjs';
import {COMPUTE_LIMITS as COMPUTE_NAMES, limitProfile, zeroComputeLimits} from './device-limits.mjs';

export class GpuRuntimeError extends Error {
  constructor(code, message, cause, details) { super(message, cause ? { cause } : undefined); this.name = 'GpuRuntimeError'; this.code = code; if (details) this.details = Object.freeze({ ...details }); }
}
const failure = (code, message, cause, details) => new GpuRuntimeError(code, message, cause, details);
const ensure = (condition, code, message) => { if (!condition) throw failure(code, message); };
const USAGE = Object.freeze({ MAP_READ: 1, COPY_SRC: 4, COPY_DST: 8, UNIFORM: 64, STORAGE: 128 });
const MAP_READ = 1;
const safeInteger = value => Number.isSafeInteger(value) && value >= 0;
const ROLES = Object.freeze({ storage: USAGE.STORAGE | USAGE.COPY_SRC | USAGE.COPY_DST, fault: USAGE.STORAGE | USAGE.COPY_SRC | USAGE.COPY_DST, uniform: USAGE.UNIFORM | USAGE.COPY_DST, readback: USAGE.COPY_DST | USAGE.MAP_READ, 'vm-program': USAGE.STORAGE, 'vm-read-only': USAGE.STORAGE | USAGE.COPY_DST });
const SAXPY_LIMITS = Object.freeze({maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxStorageBuffersPerShaderStage: 2, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16});
const MAX_TIMINGS = 256;
const diagnosticsOf = info => Object.freeze(info.messages.filter(message => message.type === 'error').slice(0, 32).map(message => Object.freeze({ type: 'error', line: Number.isSafeInteger(message.lineNum) ? message.lineNum : 0, column: Number.isSafeInteger(message.linePos) ? message.linePos : 0, message: String(message.message ?? '').slice(0, 256) })));
const CAPABILITY_FAILURES = new Set(CAPABILITY_REASONS);
const PRIVATE_CONSTRUCTOR = Symbol('GpuRuntime');
const CLAIMED_BUFFERS = new WeakSet();
// Each adapter yields at most one device: a second creation from the same adapter object is refused before requestDevice.
const CONSUMED_ADAPTERS = new WeakSet();
let fixedVmRuntimeAccess;
/** Fixed private-brand bridge. VM hosts never dispatch through caller-overridable instance hooks. */
export function gpuVmRuntimeOperations(runtime) { return fixedVmRuntimeAccess(runtime); }

export class GpuRuntime {
  #device; #queue; #generation = 1; #state = 'active'; #records = new WeakMap(); #resources = new Set();
  #jobs = new Map(); #nextJob = 1; #budget; #allocated = 0; #maxJobs; #tail = Promise.resolve(); #pipeline;
  #death; #rejectDeath; #terminalError; #lastFailure = null;
  #kernelPipelines = new Map(); #maxResources; #maxKernels;
  #pendingCreates = 0; #report; #timings = [];
  #vmSessions = new WeakMap(); #nextVmGeneration = 1;

  static async create({ gpu = globalThis.navigator?.gpu, budgetBytes = 64 * 1024 * 1024, maxQueuedJobs = 32, requiredFeatures = [], kernelPackage, vmPackage, collectivePackage, collectiveDagPackage, transposePackage, histogramPackage, tileMatmulPackage, softmaxPackage, maxResourceHandles = 4096, maxKernelPackages = 32 } = {}) {
    ensure(gpu && typeof gpu.requestAdapter === 'function', 'GPU_UNAVAILABLE', 'WebGPU is unavailable');
    ensure(safeInteger(budgetBytes) && budgetBytes >= 16, 'INVALID_SIZE', 'A positive bounded GPU budget is required');
    ensure(Number.isSafeInteger(maxQueuedJobs) && maxQueuedJobs > 0 && maxQueuedJobs <= 1024, 'INVALID_LIMIT', 'Invalid queued-job bound');
    ensure(Number.isSafeInteger(maxResourceHandles) && maxResourceHandles > 0 && maxResourceHandles <= 4096 && Number.isSafeInteger(maxKernelPackages) && maxKernelPackages > 0 && maxKernelPackages <= 128, 'INVALID_LIMIT', 'Invalid resource/kernel handle bounds');
    ensure([kernelPackage, vmPackage, collectivePackage, collectiveDagPackage, transposePackage, histogramPackage, tileMatmulPackage, softmaxPackage].filter(value => value !== undefined).length <= 1, 'INVALID_CONSTRUCTION', 'Select one compiler package family');
    const requiredLimits = {...(tileMatmulPackage !== undefined ? tileMatmulPackageData(tileMatmulPackage).reflection.requiredLimits : softmaxPackage !== undefined ? softmaxPackageData(softmaxPackage).reflection.requiredLimits : histogramPackage !== undefined ? histogramPackageData(histogramPackage).reflection.requiredLimits : transposePackage !== undefined ? transposePackageData(transposePackage).reflection.requiredLimits : collectiveDagPackage !== undefined ? collectiveDagPackageData(collectiveDagPackage).reflection.requiredLimits : collectivePackage !== undefined ? collectivePackageData(collectivePackage).reflection.requiredLimits : vmPackage !== undefined ? gpuVmPackageData(vmPackage).reflection.requiredLimits : kernelPackage === undefined ? SAXPY_LIMITS : kernelPackageData(kernelPackage).reflection.requiredLimits)};
    ensure(Array.isArray(requiredFeatures), 'FEATURE_UNAVAILABLE', 'Invalid feature list'); const featureCount = requiredFeatures.length;
    ensure(Number.isSafeInteger(featureCount) && featureCount <= 32, 'FEATURE_UNAVAILABLE', 'Invalid feature list');
    const features = [];
    for (let i = 0; i < featureCount; i++) {const feature = requiredFeatures[i]; ensure(Object.hasOwn(requiredFeatures, i) && typeof feature === 'string' && feature.length > 0 && feature.length <= 128, 'FEATURE_UNAVAILABLE', 'Invalid feature list'); features.push(feature);}
    let adapter;
    try { adapter = await gpu.requestAdapter({ powerPreference: 'high-performance' }); }
    catch (cause) { throw failure('ADAPTER_UNAVAILABLE', 'WebGPU adapter request failed', cause); }
    ensure(adapter, 'ADAPTER_UNAVAILABLE', 'No WebGPU adapter is available');
    ensure(typeof adapter === 'object' && !CONSUMED_ADAPTERS.has(adapter), 'ADAPTER_CONSUMED', 'This adapter already produced a device; request a new adapter');
    const kind = adapterKind(adapter);
    // Zero or missing compute limits make every compute pipeline unusable: refuse as gpu-required with a reason, before any device, resource or pipeline exists.
    const zeroAdapter = zeroComputeLimits(adapter.limits);
    if (zeroAdapter.length) throw failure('GPU_REQUIRED', `GPU is required but the adapter reports zero or missing compute limits: ${zeroAdapter.join(', ')}`, undefined, { reason: 'zero-compute-limit', stage: 'adapter', limits: zeroAdapter });
    for (const feature of features) ensure(adapter.features.has(feature), 'FEATURE_UNAVAILABLE', `Required device feature is absent: ${feature}`);
    for (const [name, minimum] of Object.entries(requiredLimits)) ensure(Number.isFinite(adapter.limits[name]) && adapter.limits[name] >= minimum, 'LIMIT_UNAVAILABLE', `Adapter limit ${name} is insufficient`);
    let device;
    CONSUMED_ADAPTERS.add(adapter);
    try { device = await adapter.requestDevice({ requiredFeatures: features, requiredLimits, label: 'Khan browser compute' }); }
    catch (cause) { throw failure('DEVICE_REQUEST_FAILED', 'WebGPU device request failed', cause); }
    // The runtime exists, and its device-lost observer is registered, before the granted limits are inspected and before any resource is created.
    const runtime = new GpuRuntime(PRIVATE_CONSTRUCTOR, device, budgetBytes, maxQueuedJobs, maxResourceHandles, maxKernelPackages, { adapterKind: kind, requestedFeatures: features, requestedLimits: requiredLimits });
    try {
      const zeroGranted = zeroComputeLimits(device.limits);
      if (zeroGranted.length) throw failure('GPU_REQUIRED', `GPU is required but the granted device reports zero or missing compute limits: ${zeroGranted.join(', ')}`, undefined, { reason: 'zero-compute-limit', stage: 'device', limits: zeroGranted });
      for (const [name, minimum] of Object.entries(requiredLimits)) ensure(Number.isFinite(device.limits[name]) && device.limits[name] >= minimum, 'LIMIT_UNAVAILABLE', `Granted device limit ${name} is insufficient`);
      for (const feature of features) ensure(device.features.has(feature), 'FEATURE_UNAVAILABLE', `Feature not granted: ${feature}`);
      for (const name of ['maxBufferSize', 'maxStorageBufferBindingSize', 'maxComputeWorkgroupsPerDimension']) ensure(Number.isSafeInteger(device.limits[name]) && device.limits[name] > 0, 'LIMIT_UNAVAILABLE', `Missing device limit ${name}`);
      runtime.#recordGranted();
      return runtime;
    } catch (error) { runtime.destroy(); throw error; }
  }
  constructor(token, device, budget, maxJobs, maxResources, maxKernels, report) {
    ensure(token === PRIVATE_CONSTRUCTOR, 'INVALID_CONSTRUCTION', 'Use GpuRuntime.create');
    this.#report = report;
    this.#device = device; this.#queue = device.queue; this.#budget = budget; this.#maxJobs = maxJobs;
    this.#maxResources = maxResources; this.#maxKernels = maxKernels;
    this.#death = new Promise((_, reject) => { this.#rejectDeath = reject; }); this.#death.catch(() => {});
    device.lost.then(info => this.#terminate('lost', failure('DEVICE_LOST', `Device lost: ${info.reason ?? 'unknown'}`)), cause => this.#terminate('lost', failure('DEVICE_LOST', 'Device loss notification failed', cause)));
    device.addEventListener('uncapturederror', event => this.#terminate('faulted', failure('GPU_UNCAPTURED', event.error?.message ?? 'Uncaptured GPU error')));
  }
  /** Selected-feature and limit log: what was requested, what was granted, and which limit profile the artifact needed. */
  #recordGranted() {
    const names = new Set([...Object.keys(this.#report.requestedLimits), 'maxBufferSize', 'maxStorageBufferBindingSize', 'maxComputeWorkgroupsPerDimension', ...COMPUTE_NAMES]);
    const grantedLimits = {};
    for (const name of [...names].sort()) grantedLimits[name] = this.#device.limits[name];
    this.#report = Object.freeze({ ...this.#report, requestedLimits: Object.freeze({ ...this.#report.requestedLimits }), requestedFeatures: Object.freeze([...this.#report.requestedFeatures]), grantedLimits: Object.freeze(grantedLimits),
      selectedFeatures: Object.freeze([...this.#device.features].sort()), limitProfile: limitProfile(this.#report.requestedLimits) });
  }
  deviceReport() { return this.#report; }
  #active() { if (this.#state !== 'active') throw this.#terminalError ?? failure('DESTROYED', 'Runtime is destroyed'); }
  #terminate(state, error) {
    if (this.#state !== 'active') return;
    this.#state = state; this.#generation++; this.#terminalError = error; this.#lastFailure = Object.freeze({ code: error.code, jobId: null }); this.#rejectDeath(error);
    // A lost device can complete no work: every lease is void, so disposal of the lost resources is never blocked by a job that was in flight at the loss.
    // A faulted runtime keeps its leases: its resources are quarantined because the state of the device work is unknown, not known to be gone.
    for (const record of this.#resources) { record.state = state === 'lost' ? 'lost' : 'quarantined'; record.validity = 'invalid'; if (state === 'lost') record.leases.clear(); }
    for (const job of this.#jobs.values()) { job.status = state === 'lost' ? 'device-lost' : 'failed'; job.reject(error); }
  }
  #serialize(operation) {
    const result = this.#tail.then(() => { this.#active(); return operation(); });
    this.#tail = result.catch(() => {}); return result;
  }
  async #alive(promise) { const value = await Promise.race([promise, this.#death]); this.#active(); return value; }
  async #scoped(operation) {
    this.#device.pushErrorScope('out-of-memory'); this.#device.pushErrorScope('validation');
    let result, thrown;
    try { result = await operation(); } catch (error) { thrown = error; }
    const checks = await this.#alive(Promise.allSettled([this.#device.popErrorScope(), this.#device.popErrorScope()])).catch(error => { throw thrown ?? error; });
    if (thrown) throw thrown;
    for (const check of checks) {
      if (check.status === 'rejected') throw failure('GPU_ERROR_SCOPE', 'GPU error scope failed', check.reason);
      if (check.value) throw failure('GPU_VALIDATION', check.value.message ?? 'GPU validation/allocation failed');
    }
    return result;
  }
  #validateSize(byteLength, role) {
    ensure(safeInteger(byteLength) && byteLength > 0, 'INVALID_SIZE', 'Buffer size must be positive');
    ensure(byteLength % 4 === 0, 'ALIGNMENT', 'Buffer byte length must be a multiple of 4');
    ensure(byteLength <= this.#device.limits.maxBufferSize, 'LIMIT_UNAVAILABLE', 'Buffer exceeds granted device size');
    const bindingLimit = role === 'uniform' ? this.#device.limits.maxUniformBufferBindingSize : this.#device.limits.maxStorageBufferBindingSize;
    if (role !== 'readback') ensure(byteLength <= bindingLimit, 'LIMIT_UNAVAILABLE', 'Buffer exceeds granted binding size');
    ensure(byteLength <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'GPU allocation budget exceeded');
  }
  #allocate(role, byteLength, immutableBytes) {
    ensure(this.#resources.size < this.#maxResources, 'RESOURCE_BUDGET', 'GPU resource handle budget exhausted');
    this.#validateSize(byteLength, role);
    const buffer = this.#device.createBuffer({ label: `Khan ${role}`, size: byteLength, usage: ROLES[role], mappedAtCreation: role === 'vm-program' });
    // Reject a hooked/provider-reused buffer before claiming cleanup authority.
    // This also covers every private staging allocation, across runtime instances.
    ensure(buffer && typeof buffer === 'object' && !CLAIMED_BUFFERS.has(buffer), 'ALIAS_CONFLICT', 'GPU allocator returned an already owned physical buffer');
    // A hooked allocator may widen usage (for example adding COPY_SRC to a buffer whose role forbids it): the physical buffer must be exactly the role's.
    if (buffer.usage !== ROLES[role] || buffer.size !== byteLength) { try { buffer.destroy(); } catch { /* the mismatch is the failure */ } throw failure('USAGE_MISMATCH', `Allocated ${role} buffer does not carry exactly the role's usage and size`); }
    CLAIMED_BUFFERS.add(buffer);
    const record = { buffer, role, byteLength, generation: this.#generation, state: 'unmapped', validity: 'uninitialized', leases: new Map(), knownFinite: false };
    this.#allocated += byteLength; this.#resources.add(record);
    if (role === 'vm-program') {
      try {
        ensure(immutableBytes instanceof Uint8Array && immutableBytes.byteLength === byteLength, 'VM_IMAGE', 'Immutable program requires exact bytes');
        record.state = 'mapped'; new Uint8Array(buffer.getMappedRange(0, byteLength)).set(immutableBytes);
        buffer.unmap(); record.state = 'unmapped'; record.validity = 'valid';
      } catch (error) { this.#free(record); throw error; }
    }
    return record;
  }
  #free(record) {
    if (record.state === 'destroyed') return;
    record.buffer?.destroy(); record.state = 'destroyed'; record.validity = 'invalid';
    this.#resources.delete(record); this.#allocated -= record.byteLength;
  }
  async #create(role, byteLength, elementType) {
    this.#active(); this.#validateSize(byteLength, role);
    ensure(this.#pendingCreates < this.#maxJobs, 'QUEUE_BUDGET', 'Pending GPU allocation queue is full');
    this.#pendingCreates++;
    try {return await this.#serialize(async () => {
      let record;
      try { await this.#scoped(async () => { record = this.#allocate(role, byteLength); }); }
      catch (error) { if (record) this.#free(record); throw error; }
      if (elementType) {record.elementType = elementType; record.elementCount = byteLength / 4;}
      const handle = Object.freeze({ kind: 'KhanGpuResource' }); this.#records.set(handle, record); return handle;
    });} finally {this.#pendingCreates--;}
  }
  createStorage({ byteLength }) { return this.#create('storage', byteLength); }
  createUniform({ byteLength }) { return this.#create('uniform', byteLength); }
  async createTypedStorage({elementType, length}) {
    this.#active(); ensure(['f32', 'i32', 'u32'].includes(elementType), 'TYPE_MISMATCH', 'Typed storage requires f32/i32/u32');
    ensure(safeInteger(length) && length <= 0xffffffff, 'INVALID_SIZE', 'Invalid typed storage element count');
    if (length) return this.#create('storage', length * 4, elementType);
    ensure(this.#resources.size < this.#maxResources, 'RESOURCE_BUDGET', 'GPU resource handle budget exhausted');
    const record = {buffer: null, role: 'storage', byteLength: 0, generation: this.#generation, state: 'unmapped', validity: 'valid', leases: new Map(), elementType, elementCount: 0, knownFinite: true};
    const handle = Object.freeze({kind: 'KhanGpuResource'}); this.#resources.add(record); this.#records.set(handle, record); return handle;
  }
  #record(handle, { requireValid = false, requireIdle = true, role } = {}) {
    this.#active(); const record = this.#records.get(handle);
    ensure(record, 'FOREIGN_HANDLE', 'Unknown resource or resource from another runtime');
    ensure(record.generation === this.#generation, 'STALE_GENERATION', 'Resource belongs to an old device generation');
    ensure(record.state !== 'destroyed', 'DISPOSED', 'Resource has been disposed');
    ensure(record.state !== 'quarantined', 'QUARANTINED', 'Resource completion is unknown');
    ensure(record.state === 'unmapped', 'MAP_STATE', 'Resource is not available for device use');
    if (role) ensure(record.role === role, 'ROLE_MISMATCH', `Expected ${role} resource`);
    if (requireIdle) ensure(record.leases.size === 0, 'LEASE_CONFLICT', 'Resource is leased by GPU work');
    if (requireValid) ensure(record.validity === 'valid', 'INVALID_RESULT', 'Resource does not contain valid initialized data');
    return record;
  }
  inspect(handle) {
    const record = this.#records.get(handle); ensure(record, 'FOREIGN_HANDLE', 'Unknown resource');
    return Object.freeze({ role: record.role, byteLength: record.byteLength, generation: record.generation, state: record.state, validity: record.validity, leases: record.leases.size, ...(record.elementType ? {elementType: record.elementType, length: record.elementCount, knownFinite: record.knownFinite} : {}) });
  }
  snapshot() { return Object.freeze({ state: this.#state, generation: this.#generation, allocatedBytes: this.#allocated, pendingJobs: this.#jobs.size, lastFailure: this.#lastFailure, quarantinedResources: [...this.#resources].filter(r => r.state === 'quarantined').length }); }
  #job(bindings, operation, {cancelUntilSubmit = false, cancelBetweenPasses = false, kind = 'compute'} = {}) {
    this.#active(); ensure(this.#jobs.size < this.#maxJobs, 'QUEUE_BUDGET', 'Pending-job budget exceeded');
    for (const { record, access } of bindings) for (const existing of record.leases.values()) ensure(access === 'read' && existing === 'read', 'LEASE_CONFLICT', 'Conflicting GPU access lease');
    const id = this.#nextJob++;
    let resolve, reject; const promise = new Promise((a, b) => { resolve = a; reject = b; }); promise.catch(() => {});
    const job = { id, kind, startedAt: performance.now(), compileMs: 0, completeMs: 0, status: 'recorded', abandoned: false, cancelled: false, submitted: false, completionKnown: false, cleanupUnknown: false, resolve, reject };
    for (const { record, access } of bindings) record.leases.set(id, access);
    this.#jobs.set(id, job);
    this.#serialize(async () => {
      try {
        ensure(!job.cancelled, 'CANCELLED', 'Job cancelled before submission');
        const result = await operation(job); this.#active();
        if (cancelBetweenPasses) {
          ensure(!job.cancelled, 'CANCELLED', 'Tensor collective cancelled before scheduler publication');
          ensure(!job.abandoned, 'ABANDONED', 'Tensor collective result authority was abandoned');
        }
        job.status = 'completed';
        resolve(Object.freeze({ id, status: 'completed', abandoned: job.abandoned, value: result }));
      } catch (error) {
        job.status = job.cancelled ? (job.submitted ? 'cancelled-after-submit' : 'cancelled-before-submit') : this.#state === 'lost' ? 'device-lost' : 'failed';
        for (const { record, access } of bindings) if (access === 'write' && (job.submitted || cancelBetweenPasses && (job.cancelled || job.abandoned))) {record.validity = 'invalid'; record.knownFinite = false;}
        const reported = error instanceof GpuRuntimeError ? error : failure('GPU_OPERATION_FAILED', 'WebGPU operation failed', error);
        this.#lastFailure = Object.freeze({ code: reported.code, jobId: id }); reject(reported);
      } finally {
        if (!job.submitted || job.completionKnown && !job.cleanupUnknown) for (const { record } of bindings) record.leases.delete(id);
        else for (const { record } of bindings) { if (record.state !== 'destroyed') record.state = this.#state === 'lost' ? 'lost' : 'quarantined'; record.validity = 'invalid'; }
        this.#recordTiming(job);
        this.#jobs.delete(id);
      }
    }).catch(error => { job.status = 'failed'; for (const { record } of bindings) record.leases.delete(id); this.#jobs.delete(id); reject(error); });
    return Object.freeze({ wait: () => promise, abandon: () => { job.abandoned = true; }, cancel: () => { job.abandoned = true; if (job.status === 'recorded' || cancelUntilSubmit && job.status === 'compiling' && !job.submitted || cancelBetweenPasses && !['completed', 'failed', 'device-lost', 'cancelled-before-submit', 'cancelled-after-submit'].includes(job.status)) { job.cancelled = true; return true; } return false; }, snapshot: () => Object.freeze({ id, status: job.status, abandoned: job.abandoned, completionKnown: job.completionKnown }) });
  }
  async #complete(job) {
    const started = performance.now();
    try { await this.#alive(this.#queue.onSubmittedWorkDone()); job.completionKnown = true; }
    catch (cause) { if (cause instanceof GpuRuntimeError) throw cause; throw failure('COMPLETION_UNKNOWN', 'GPU completion could not be established', cause); }
    finally { job.completeMs += performance.now() - started; }
  }
  /** Bounded, per-runtime cost log: host-observed wall time of each job, its pipeline compilation and its queue-completion wait. Not a throughput or timing claim. */
  #recordTiming(job) {
    if (this.#timings.length >= MAX_TIMINGS) this.#timings.shift();
    this.#timings.push(Object.freeze({ id: job.id, kind: job.kind, status: job.status, totalMs: performance.now() - job.startedAt, compileMs: job.compileMs, completeMs: job.completeMs }));
  }
  /** The recorded job timings, oldest first (at most 256), as frozen host-side observations. */
  timings() { return Object.freeze([...this.#timings]); }
  #granted(required) {
    for (const [name, minimum] of Object.entries(required)) ensure(Number.isSafeInteger(this.#device.limits[name]) && this.#device.limits[name] >= minimum, 'LIMIT_UNAVAILABLE', `Granted device limit ${name} is insufficient`);
  }
  async #kernelPipeline(data, job) {
    this.#granted(data.reflection.requiredLimits);
    if (this.#kernelPipelines.has(data.sha256)) return this.#kernelPipelines.get(data.sha256);
    ensure(this.#kernelPipelines.size < this.#maxKernels, 'KERNEL_BUDGET', 'Compiled kernel package budget exhausted');
    job.status = 'compiling'; const compileStarted = performance.now();
    const module = this.#device.createShaderModule({label: 'Khan verified compiler package', code: data.code});
    ensure(typeof module.getCompilationInfo === 'function', 'SHADER_INFO_UNAVAILABLE', 'Compiler package requires shader compilation diagnostics');
    const info = await this.#alive(module.getCompilationInfo());
    if (info.messages.some(message => message.type === 'error')) throw failure('SHADER_COMPILE_FAILED', 'Compiler WGSL shader has compilation errors', undefined, { diagnostics: diagnosticsOf(info) });
    ensure(!job.cancelled, 'CANCELLED', 'Kernel cancelled before submission');
    let pipeline;
    try {pipeline = await this.#alive(this.#device.createComputePipelineAsync({label: 'Khan compiler kernel', layout: 'auto', compute: {module, entryPoint: data.reflection.entryPoint}}));}
    catch (cause) {if (cause instanceof GpuRuntimeError) throw cause; throw failure('PIPELINE_FAILED', 'Compiler kernel pipeline failed', cause);}
    ensure(!job.cancelled, 'CANCELLED', 'Kernel cancelled before submission');
    job.compileMs += performance.now() - compileStarted;
    this.#kernelPipelines.set(data.sha256, pipeline); return pipeline;
  }
  async #ownedReadback(staging, job) {
    staging.state = 'mapping-pending';
    try {await this.#alive(staging.buffer.mapAsync(MAP_READ, 0, staging.byteLength));}
    catch (cause) {
      if (this.#state !== 'active') {job.cleanupUnknown = true; if (staging.state !== 'destroyed') staging.state = this.#state === 'lost' ? 'lost' : 'quarantined';}
      else staging.state = 'unmapped';
      if (cause instanceof GpuRuntimeError) throw cause; throw failure('MAP_FAILED', 'Kernel readback mapping failed', cause);
    }
    staging.state = 'mapped'; let copy, readError;
    try {copy = new Uint8Array(new Uint8Array(staging.buffer.getMappedRange(0, staging.byteLength)));}
    catch (cause) {readError = failure('READBACK_FAILED', 'Mapped kernel readback could not be copied', cause);}
    try {staging.buffer.unmap(); staging.state = 'unmapped';}
    catch (cause) {job.cleanupUnknown = true; staging.state = 'quarantined'; staging.validity = 'invalid'; throw failure('UNMAP_FAILED', 'Readback cleanup is unknown; resources remain quarantined', cause);}
    if (readError) throw readError; return copy;
  }
  #cleanupPrivate(records, job) {
    let cleanupError;
    for (const record of records) {
      if (record.state === 'destroyed') continue;
      if (this.#state === 'active' && (!job.submitted || job.completionKnown && !job.cleanupUnknown) && !['mapped', 'mapping-pending', 'quarantined'].includes(record.state)) {
        try {this.#free(record); continue;}
        catch (cause) {job.cleanupUnknown = true; cleanupError = failure('CLEANUP_UNKNOWN', 'GPU private allocation cleanup is unknown', cause);}
      }
      record.state = this.#state === 'lost' ? 'lost' : 'quarantined'; record.validity = 'invalid';
    }
    if (cleanupError) throw cleanupError;
  }
  submitKernel({kernelPackage, bindings, parameters = [], length, numericDomain} = {}) {
    this.#active(); const data = kernelPackageData(kernelPackage), reflection = data.reflection;
    const storage = reflection.bindings.slice(0, -2);
    ensure(Array.isArray(bindings) && bindings.length === storage.length, 'BINDING_COUNT', 'Compiler kernel binding count mismatch');
    const handles = [];
    for (let i = 0; i < storage.length; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Kernel bindings must be dense'); handles.push(bindings[i]);}
    const packed = packKernelParameters(kernelPackage, length, parameters);
    if (numericDomain !== undefined) {
      ensure(numericDomain && typeof numericDomain === 'object' && !Array.isArray(numericDomain) && Object.keys(numericDomain).length === 1 && Object.hasOwn(numericDomain, 'mode') && numericDomain.mode === 'caller-assumed-finite', 'NUMERIC_DOMAIN_GRANT', 'Unknown kernel numeric-domain grant');
    }
    ensure(!reflection.numericContract.requiresFloatDomain || numericDomain !== undefined, 'NUMERIC_DOMAIN_GRANT', 'This compiler kernel requires explicit caller-assumed-finite intermediate/output preconditions');
    // All caller getters have completed. Re-read lifetime, types and admission.
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map((handle, i) => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === storage[i].elementType, 'TYPE_MISMATCH', 'Compiler kernel requires matching typed storage handles');
      // An atomic binding's extent is independent of the logical length (any element count, including zero).
      ensure(storage[i].atomic === true || length <= record.elementCount, 'BOUNDS', 'Kernel logical extent exceeds typed storage');
      if (record.elementType === 'f32') ensure(record.knownFinite, 'NUMERIC_DOMAIN', 'Kernel f32 input needs a verified finite upload/output');
      return record;
    });
    ensure(new Set(records).size === records.length && new Set(records.filter(record => record.buffer).map(record => record.buffer)).size === records.filter(record => record.buffer).length, 'ALIAS_CONFLICT', 'Compiler kernel storage must be physically disjoint');
    const groups = Math.ceil(length / reflection.workgroupSize[0]);
    ensure(groups <= this.#device.limits.maxComputeWorkgroupsPerDimension && groups * reflection.workgroupSize[0] <= 0x100000000, 'LIMIT_UNAVAILABLE', 'Kernel dispatch exceeds granted one-dimensional/index bounds');
    const outputIndices = storage.flatMap((binding, i) => binding.access === 'read_write' ? [i] : []);
    // Output bytes: the logical extent for plain bindings, the whole binding for atomic ones.
    const outputBytes = index => storage[index].atomic === true ? records[index].byteLength : length * 4;
    const emptyAtomic = length > 0 && storage.some((binding, i) => binding.atomic === true && records[i].elementCount === 0);
    const leaseBindings = records.map((record, i) => ({record, access: storage[i].access === 'read' ? 'read' : 'write'}));
    return this.#job(leaseBindings, async job => {
      if (!length) return Object.freeze({kind: 'KhanKernelResult', sha256: data.sha256, outputs: Object.freeze(outputIndices.map(i => Object.freeze({binding: i, name: storage[i].name, elementType: storage[i].elementType, bytes: new Uint8Array()}))), boundsVerified: true, numericDomain: reflection.numericContract.requiresFloatDomain ? 'caller-assumed-finite' : 'integer'});
      if (emptyAtomic) {
        // A zero-extent atomic binding has no GPU object and every invocation's checked index is out of range: the
        // contract outcome (no update, minimum failing invocation 0, outputs invalid) is resolved by the host.
        for (const index of outputIndices) {records[index].validity = 'invalid'; records[index].knownFinite = false;}
        throw Object.assign(failure('R005', 'Kernel bounds fault at logical lane 0'), {lane: 0, hostResolved: true});
      }
      const privateRecords = [];
      try {
        let result;
        await this.#scoped(async () => {
          const pipeline = await this.#kernelPipeline(data, job); ensure(!job.cancelled, 'CANCELLED', 'Kernel cancelled before submission');
          const peak = reflection.parameterBytes + 8 + outputIndices.reduce((sum, index) => sum + outputBytes(index), 0);
          ensure(peak <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'Kernel private uniform/fault/readback peak exceeds budget');
          ensure(this.#resources.size + 3 + outputIndices.length <= this.#maxResources, 'RESOURCE_BUDGET', 'Kernel private resource count exceeds budget');
          const allocate = (role, bytes) => {const record = this.#allocate(role, bytes); privateRecords.push(record); return record;};
          const params = allocate('uniform', reflection.parameterBytes), fault = allocate('fault', 4), faultReadback = allocate('readback', 4);
          const outputReadbacks = outputIndices.map(index => allocate('readback', outputBytes(index)));
          const all = [...records, params, fault];
          ensure(new Set(all.map(record => record.buffer)).size === all.length, 'ALIAS_CONFLICT', 'Private fault/uniform allocations must be distinct from every data resource');
          const bindGroup = this.#device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: all.map((record, binding) => ({binding, resource: {buffer: record.buffer, offset: 0, size: record.byteLength}}))});
          const encoder = this.#device.createCommandEncoder({label: 'Khan compiler kernel submission'});
          const pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0, bindGroup); pass.dispatchWorkgroups(groups, 1, 1); pass.end();
          encoder.copyBufferToBuffer(fault.buffer, 0, faultReadback.buffer, 0, 4);
          outputIndices.forEach((index, i) => encoder.copyBufferToBuffer(records[index].buffer, 0, outputReadbacks[i].buffer, 0, outputBytes(index)));
          const command = encoder.finish(); job.status = 'submitted'; job.submitted = true;
          outputIndices.forEach(index => {records[index].validity = 'pending'; records[index].knownFinite = false;});
          this.#queue.writeBuffer(params.buffer, 0, packed); this.#queue.writeBuffer(fault.buffer, 0, new Uint8Array([255, 255, 255, 255]));
          this.#queue.submit([command]); await this.#complete(job); job.status = 'readback';
          const faultBytes = await this.#ownedReadback(faultReadback, job); const lane = new DataView(faultBytes.buffer).getUint32(0, true);
          ensure(lane === 0xffffffff || lane < length, 'FAULT_PROTOCOL', 'Kernel returned an invalid fault lane');
          if (lane !== 0xffffffff) throw Object.assign(failure('R005', `Kernel bounds fault at logical lane ${lane}`), {lane});
          const outputs = [];
          for (let i = 0; i < outputIndices.length; i++) {
            const index = outputIndices[i], bytes = await this.#ownedReadback(outputReadbacks[i], job);
            if (storage[index].elementType === 'f32') {const view = new DataView(bytes.buffer); for (let j = 0; j < bytes.byteLength; j += 4) ensure(Number.isFinite(view.getFloat32(j, true)), 'NUMERIC_DOMAIN', 'Kernel output violates the assumed finite domain');}
            outputs.push(Object.freeze({binding: index, name: storage[index].name, elementType: storage[index].elementType, bytes}));
          }
          result = Object.freeze({kind: 'KhanKernelResult', sha256: data.sha256, outputs: Object.freeze(outputs), boundsVerified: true, numericDomain: reflection.numericContract.requiresFloatDomain ? 'caller-assumed-finite' : 'integer'});
        });
        outputIndices.forEach(index => {records[index].validity = 'valid'; records[index].knownFinite = records[index].elementType === 'f32';});
        return result;
      } catch (error) {this.#kernelPipelines.delete(data.sha256); throw error;}
      finally {this.#cleanupPrivate(privateRecords, job);}
    }, {cancelUntilSubmit: true});
  }
  submitCollective({collectivePackage, bindings} = {}) {
    this.#active(); const data = collectivePackageData(collectivePackage), reflection = data.reflection;
    const length = reflection.logicalLength;
    ensure(Array.isArray(bindings) && bindings.length === 4, 'BINDING_COUNT', 'Collective requires four dense typed bindings');
    const handles = [];
    for (let i = 0; i < 4; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Collective bindings must be dense'); handles.push(bindings[i]);}
    // Snapshot every caller getter before checking current lifetime and reserving leases.
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map(handle => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'u32', 'TYPE_MISMATCH', 'Collective bindings require typed u32 storage');
      ensure(record.elementCount === length, 'BOUNDS', 'Collective bindings must match the exact package extent');
      return record;
    });
    const physical = records.filter(record => record.buffer);
    ensure(new Set(records).size === 4 && new Set(physical.map(record => record.buffer)).size === physical.length, 'ALIAS_CONFLICT', 'Collective roles require disjoint physical resources');
    ensure(!length || this.#device.limits.maxComputeWorkgroupsPerDimension >= 1, 'LIMIT_UNAVAILABLE', 'Collective requires one workgroup');
    const output = (index, bytes) => Object.freeze({binding: index, name: index === 2 ? 'aggregate' : 'aggregateValid', elementType: 'u32', bytes});
    const result = outputs => Object.freeze({kind: 'KhanCollectiveResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze(outputs), faultVerified: true, numericDomain: 'u32-modulo'});
    return this.#job(records.map((record, index) => ({record, access: index < 2 ? 'read' : 'write'})), async job => {
      if (!length) return result([output(2, new Uint8Array()), output(3, new Uint8Array())]);
      const privateRecords = [];
      try {
        let completed;
        await this.#scoped(async () => {
          // Reserve the entire one-pass peak before any GPU-visible write or submission.
          ensure(24 + length * 8 <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'Collective uniform/fault/readback peak exceeds budget');
          ensure(this.#resources.size + 5 <= this.#maxResources, 'RESOURCE_BUDGET', 'Collective private resource count exceeds budget');
          const pipeline = await this.#kernelPipeline(data, job);
          ensure(!job.cancelled, 'CANCELLED', 'Collective cancelled before submission');
          const allocate = (role, bytes) => {const record = this.#allocate(role, bytes); privateRecords.push(record); return record;};
          const params = allocate('uniform', 16), fault = allocate('fault', 4), faultReadback = allocate('readback', 4);
          const readbacks = [allocate('readback', length * 4), allocate('readback', length * 4)];
          const all = [...records, params, fault];
          ensure(new Set(all.map(record => record.buffer)).size === all.length, 'ALIAS_CONFLICT', 'Collective private bindings must be disjoint');
          const group = this.#device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: all.map((record, binding) => ({binding, resource: {buffer: record.buffer, offset: 0, size: record.byteLength}}))});
          const encoder = this.#device.createCommandEncoder({label: 'Khan one-pass collective'});
          const pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(1, 1, 1); pass.end();
          encoder.copyBufferToBuffer(fault.buffer, 0, faultReadback.buffer, 0, 4);
          readbacks.forEach((record, index) => encoder.copyBufferToBuffer(records[index + 2].buffer, 0, record.buffer, 0, length * 4));
          const command = encoder.finish(), packed = new Uint8Array(16);
          new DataView(packed.buffer).setUint32(0, length, true);
          job.status = 'submitted'; job.submitted = true;
          records.slice(2).forEach(record => {record.validity = 'pending';});
          this.#queue.writeBuffer(params.buffer, 0, packed);
          this.#queue.writeBuffer(fault.buffer, 0, new Uint8Array([255, 255, 255, 255]));
          this.#queue.submit([command]); await this.#complete(job); job.status = 'readback';
          const faultBytes = await this.#ownedReadback(faultReadback, job);
          const key = new DataView(faultBytes.buffer, faultBytes.byteOffset, faultBytes.byteLength).getUint32(0, true);
          ensure(key === 0xffffffff || key < length, 'FAULT_PROTOCOL', 'Collective returned an invalid fault key');
          if (key !== 0xffffffff) throw Object.assign(failure('COLLECTIVE_FAULT', `Noncanonical mask at logical index ${key}`), {key, pass: 0, site: 0, logicalIndex: key, faultClass: 'NonCanonicalMask'});
          const outputs = [];
          for (let i = 0; i < readbacks.length; i++) outputs.push(output(i + 2, await this.#ownedReadback(readbacks[i], job)));
          completed = result(outputs);
        });
        records.slice(2).forEach(record => {record.validity = 'valid';});
        return completed;
      } catch (error) {this.#kernelPipelines.delete(data.sha256); throw error;}
      finally {this.#cleanupPrivate(privateRecords, job);}
    }, {cancelUntilSubmit: true});
  }
  /**
   * Closed whole-tensor u32 histogram: zero-fill the counts on the device, one relaxed atomic add per index,
   * minimum-failing-index fault word. A zero-extent counts binding has no GPU object, so with indices present
   * every lane would fault: that outcome (lane 0, no update) is resolved by the host from the contract, not by a CPU replay of work.
   */
  submitHistogram({histogramPackage, bindings} = {}) {
    this.#active(); const data = histogramPackageData(histogramPackage), reflection = data.reflection;
    const length = reflection.logicalLength, bins = reflection.binCount;
    ensure(Array.isArray(bindings) && bindings.length === 2, 'BINDING_COUNT', 'Histogram requires indices and counts only');
    const handles = [];
    for (let i = 0; i < 2; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Histogram bindings must be dense'); handles.push(bindings[i]);}
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map((handle, i) => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'u32', 'TYPE_MISMATCH', 'Histogram bindings require typed u32 storage');
      ensure(record.elementCount === (i ? bins : length), 'BOUNDS', 'Histogram bindings must match the exact package extents');
      return record;
    });
    const physical = records.filter(record => record.buffer);
    ensure(records[0] !== records[1] && new Set(physical.map(record => record.buffer)).size === physical.length, 'ALIAS_CONFLICT', 'Histogram roles require disjoint physical resources');
    const groups = Math.ceil(length / 64);
    ensure(groups <= this.#device.limits.maxComputeWorkgroupsPerDimension, 'LIMIT_UNAVAILABLE', 'Histogram dispatch exceeds the granted dimension bound');
    const result = bytes => Object.freeze({kind: 'KhanHistogramResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze([Object.freeze({binding: 1, name: 'counts', elementType: 'u32', bytes})]), faultVerified: true, numericDomain: 'u32-count'});
    return this.#job([{record: records[0], access: 'read'}, {record: records[1], access: 'write'}], async job => {
      if (!bins) {
        if (!length) return result(new Uint8Array());
        records[1].validity = 'invalid';
        throw Object.assign(failure('HISTOGRAM_FAULT', 'Histogram has indices but no bins: every index is out of range, minimum failing index 0'), {key: 0, logicalIndex: 0, faultClass: 'BinOutOfRange', hostResolved: true});
      }
      const privateRecords = [];
      try {
        let completed;
        await this.#scoped(async () => {
          ensure(24 + bins * 4 <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'Histogram uniform/fault/readback peak exceeds budget');
          ensure(this.#resources.size + 4 <= this.#maxResources, 'RESOURCE_BUDGET', 'Histogram private resource count exceeds budget');
          const pipeline = length ? await this.#kernelPipeline(data, job) : null;
          ensure(!job.cancelled, 'CANCELLED', 'Histogram cancelled before submission');
          const allocate = (role, byteLength) => {const record = this.#allocate(role, byteLength); privateRecords.push(record); return record;};
          const params = allocate('uniform', 16), fault = allocate('fault', 4), faultReadback = allocate('readback', 4), countsReadback = allocate('readback', bins * 4);
          const all = [...records, params, fault];
          ensure(new Set(all.map(record => record.buffer)).size === all.length, 'ALIAS_CONFLICT', 'Histogram private bindings must be disjoint');
          const encoder = this.#device.createCommandEncoder({label: 'Khan u32 histogram'});
          encoder.clearBuffer(records[1].buffer, 0, bins * 4);
          if (length) {
            const group = this.#device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: all.map((record, binding) => ({binding, resource: {buffer: record.buffer, offset: 0, size: record.byteLength}}))});
            const pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0, group); pass.dispatchWorkgroups(groups, 1, 1); pass.end();
          }
          encoder.copyBufferToBuffer(fault.buffer, 0, faultReadback.buffer, 0, 4);
          encoder.copyBufferToBuffer(records[1].buffer, 0, countsReadback.buffer, 0, bins * 4);
          const command = encoder.finish(), packed = new Uint8Array(16), view = new DataView(packed.buffer);
          view.setUint32(0, length, true); view.setUint32(4, bins, true);
          job.status = 'submitted'; job.submitted = true;
          records[1].validity = 'pending';
          this.#queue.writeBuffer(params.buffer, 0, packed);
          this.#queue.writeBuffer(fault.buffer, 0, new Uint8Array([255, 255, 255, 255]));
          this.#queue.submit([command]); await this.#complete(job); job.status = 'readback';
          const faultBytes = await this.#ownedReadback(faultReadback, job);
          const key = new DataView(faultBytes.buffer, faultBytes.byteOffset, faultBytes.byteLength).getUint32(0, true);
          ensure(key === 0xffffffff || key < length, 'FAULT_PROTOCOL', 'Histogram returned an invalid fault index');
          if (key !== 0xffffffff) throw Object.assign(failure('HISTOGRAM_FAULT', `Bin index out of range at logical index ${key}`), {key, logicalIndex: key, faultClass: 'BinOutOfRange'});
          completed = result(await this.#ownedReadback(countsReadback, job));
        });
        records[1].validity = 'valid';
        return completed;
      } catch (error) {this.#kernelPipelines.delete(data.sha256); throw error;}
      finally {this.#cleanupPrivate(privateRecords, job);}
    }, {cancelUntilSubmit: true});
  }
  /** Closed tensor target. One job owns every pass, scratch allocation and public lease. */
  submitCollectiveDag({collectivePackage, bindings} = {}) {
    this.#active(); const data = collectiveDagPackageData(collectivePackage), reflection = data.reflection;
    ensure(Array.isArray(bindings) && bindings.length === 2, 'BINDING_COUNT', 'Tensor collective requires input and output only');
    const handles = [];
    for (let i = 0; i < 2; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Tensor collective bindings must be dense'); handles.push(bindings[i]);}
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map((handle, i) => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'u32', 'TYPE_MISMATCH', 'Tensor collective requires typed u32 storage');
      ensure(record.elementCount === (i ? reflection.outputLength : reflection.logicalLength), 'BOUNDS', 'Tensor collective requires exact input/output extents');
      return record;
    });
    ensure(records[0] !== records[1] && (!records[0].buffer || records[0].buffer !== records[1].buffer), 'ALIAS_CONFLICT', 'Tensor collective input/output must be disjoint');
    for (const pass of reflection.passes) ensure(pass.groups <= this.#device.limits.maxComputeWorkgroupsPerDimension && pass.groups * 64 <= 0x100000000, 'LIMIT_UNAVAILABLE', 'Tensor collective dispatch exceeds granted index/dimension bounds');
    const result = bytes => Object.freeze({kind: 'KhanCollectiveDagResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze([Object.freeze({binding: 1, name: 'output', elementType: 'u32', bytes})]), faultVerified: true, numericDomain: 'u32-modulo'});
    return this.#plannedJob(records, {
      privateBytes: reflection.privateBytes, privateResources: reflection.privateResources,
      scratch: reflection.resources.slice(2).map(resource => resource.elements * 4),
      passes: reflection.passes.map(pass => ({
        pipeline: {code: data.codes[pass.kind], sha256: `${data.sha256}:${pass.kind}`, reflection: {requiredLimits: reflection.requiredLimits, entryPoint: data.entryPoints[pass.kind]}},
        bindings: pass.kind === 'fill' ? [pass.output] : pass.kind === 'scan' ? [pass.input, pass.output, pass.totals, 'params'] : [pass.input, pass.output, 'params'],
        dispatch: [pass.groups, 1, 1], uniformWords: pass.kind === 'fill' ? null : [pass.length, 0, 0, 0],
      })),
      checkFault: key => ensure(key === 0xffffffff, 'FAULT_PROTOCOL', 'Sentinel-only tensor collective returned an impossible fault key'),
      result, knownFinite: false,
    });
  }
  /** Internal plan only: both closed families share allocation, fault gates and publication. */
  #plannedJob(records, plan) {
    // The first `readCount` records are read-leased inputs; `outputIndex` is the one the job writes and reads back.
    const readCount = plan.readCount ?? 1, outputIndex = plan.outputIndex ?? 1;
    return this.#job(records.map((record, i) => ({record, access: i < readCount ? 'read' : 'write'})), async job => {
      if (!plan.passes.length) {
        ensure(!job.abandoned, 'ABANDONED', 'Planned result authority was abandoned');
        return plan.result(new Uint8Array());
      }
      const privateRecords = [], resources = [...records], pipelineKeys = new Set();
      try {
        let params, fault, faultReadback, outputReadback;
        await this.#scoped(async () => {
          ensure(plan.privateBytes <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'Planned whole-job private peak exceeds budget');
          ensure(this.#resources.size + plan.privateResources <= this.#maxResources, 'RESOURCE_BUDGET', 'Planned whole-job private handles exceed budget');
          const neededPipelines = new Set(plan.passes.map(pass => pass.pipeline.sha256));
          const missingPipelines = [...neededPipelines].filter(key => !this.#kernelPipelines.has(key)).length;
          ensure(this.#kernelPipelines.size + missingPipelines <= this.#maxKernels, 'KERNEL_BUDGET', 'Planned whole-job pipeline handles exceed budget');
          const allocate = (role, bytes) => {const record = this.#allocate(role, bytes); privateRecords.push(record); return record;};
          for (const bytes of plan.scratch) resources.push(allocate('storage', bytes));
          if (plan.passes.some(pass => pass.uniformWords)) params = allocate('uniform', 16);
          fault = allocate('fault', 4); faultReadback = allocate('readback', 4);
          outputReadback = allocate('readback', records[outputIndex].byteLength);
          const physical = [...records, ...privateRecords].filter(record => record.buffer);
          ensure(new Set(physical.map(record => record.buffer)).size === physical.length, 'ALIAS_CONFLICT', 'Planned private/public allocations must be physically disjoint');
        });
        let outputBytes;
        const packed = params ? new Uint8Array(16) : null;
        const parameterView = packed ? new DataView(packed.buffer) : null;
        const sentinel = new Uint8Array([255, 255, 255, 255]);
        for (let index = 0; index < plan.passes.length; index++) {
          const pass = plan.passes[index], last = index === plan.passes.length - 1;
          ensure(!job.cancelled, 'CANCELLED', 'Planned job cancelled at a completed pass boundary');
          await this.#scoped(async () => {
            pipelineKeys.add(pass.pipeline.sha256);
            const pipeline = await this.#kernelPipeline(pass.pipeline, job);
            ensure(!job.cancelled, 'CANCELLED', 'Planned job cancelled before the next submission');
            const bound = pass.bindings.map(binding => binding === 'params' ? params : binding === 'fault' ? fault : resources[binding]);
            const group = this.#device.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: bound.map((record, binding) => ({binding, resource: {buffer: record.buffer, offset: 0, size: record.byteLength}}))});
            const encoder = this.#device.createCommandEncoder({label: `Khan planned pass ${index}`});
            const compute = encoder.beginComputePass(); compute.setPipeline(pipeline); compute.setBindGroup(0, group); compute.dispatchWorkgroups(...pass.dispatch); compute.end();
            encoder.copyBufferToBuffer(fault.buffer, 0, faultReadback.buffer, 0, 4);
            if (last) encoder.copyBufferToBuffer(records[outputIndex].buffer, 0, outputReadback.buffer, 0, records[outputIndex].byteLength);
            const command = encoder.finish();
            if (pass.uniformWords) pass.uniformWords.forEach((word, i) => parameterView.setUint32(i * 4, word, true));
            // Queue writes are submission authority even if submit subsequently throws.
            job.completionKnown = false; job.submitted = true; job.status = 'submitted';
            records[outputIndex].validity = 'pending'; records[outputIndex].knownFinite = false;
            if (pass.uniformWords) this.#queue.writeBuffer(params.buffer, 0, packed);
            this.#queue.writeBuffer(fault.buffer, 0, sentinel);
            this.#queue.submit([command]); await this.#complete(job); job.status = 'readback';
            const bytes = await this.#ownedReadback(faultReadback, job);
            plan.checkFault(new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(0, true));
            ensure(!job.cancelled, 'CANCELLED', 'Planned job cancelled at a completed fault gate');
            if (last) outputBytes = await this.#ownedReadback(outputReadback, job);
          });
        }
        ensure(!job.cancelled, 'CANCELLED', 'Planned job cancelled before result publication');
        ensure(!job.abandoned, 'ABANDONED', 'Planned result authority was abandoned');
        records[outputIndex].validity = 'valid'; records[outputIndex].knownFinite = plan.knownFinite;
        return plan.result(outputBytes);
      } catch (error) {
        records[outputIndex].validity = 'invalid'; records[outputIndex].knownFinite = false;
        for (const key of pipelineKeys) this.#kernelPipelines.delete(key);
        throw error;
      } finally {this.#cleanupPrivate(privateRecords, job);}
    }, {cancelUntilSubmit: true, cancelBetweenPasses: true});
  }
  submitTranspose({transposePackage, bindings} = {}) {
    this.#active(); const data = transposePackageData(transposePackage), reflection = data.reflection;
    ensure(Array.isArray(bindings) && bindings.length === 2, 'BINDING_COUNT', 'Transpose requires input and output only');
    const handles = [];
    for (let i = 0; i < 2; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Transpose bindings must be dense'); handles.push(bindings[i]);}
    // Complete caller getters before rechecking lifetime, limits and leases.
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map(handle => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'f32', 'TYPE_MISMATCH', 'Transpose requires typed f32 storage');
      ensure(record.elementCount === reflection.logicalLength, 'BOUNDS', 'Transpose requires exact input/output extents');
      return record;
    });
    ensure(records[0] !== records[1] && (!records[0].buffer || records[0].buffer !== records[1].buffer), 'ALIAS_CONFLICT', 'Transpose input/output must be disjoint');
    const result = bytes => Object.freeze({kind: 'KhanTransposeResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze([Object.freeze({binding: 1, name: 'output', elementType: 'f32', bytes})]), faultVerified: true, numericDomain: 'finite-f32-bits'});
    return this.#plannedJob(records, {
      privateBytes: reflection.privatePeakBytes, privateResources: reflection.privateResources, scratch: [],
      passes: reflection.logicalLength ? [{pipeline: data, bindings: [0, 1, 'fault', 'params'], dispatch: reflection.dispatch, uniformWords: reflection.uniformWords}] : [],
      checkFault: key => {
        ensure(key === 0xffffffff || key < reflection.logicalLength, 'FAULT_PROTOCOL', 'Transpose returned an invalid source-index fault key');
        if (key !== 0xffffffff) throw Object.assign(failure('COLLECTIVE_FAULT', `Nonfinite transpose input at source index ${key}`), {key, pass: 0, site: 0, logicalIndex: key, faultClass: 'NonFinite', phase: 'transpose_input'});
      },
      result, knownFinite: true,
    });
  }
  /**
   * Checked tile matmul (+ReLU): `A[batch][m][k] x B[batch][k][n] -> C[batch][m][n]` in the bit-exact default numeric
   * mode, 8x8 output tiles, ordered separate multiply/add. A, B and C are typed f32 storage of the exact package extents;
   * C is the only written binding and becomes valid only when the private fault word is clean.
   */
  submitTileMatmul({tileMatmulPackage, bindings} = {}) {
    this.#active(); const data = tileMatmulPackageData(tileMatmulPackage), reflection = data.reflection;
    ensure(Array.isArray(bindings) && bindings.length === 3, 'BINDING_COUNT', 'Tile matmul requires A, B and C only');
    const handles = [];
    for (let i = 0; i < 3; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Tile matmul bindings must be dense'); handles.push(bindings[i]);}
    this.#active(); this.#granted(reflection.requiredLimits);
    const extents = [reflection.extents.a, reflection.extents.b, reflection.extents.c];
    const records = handles.map((handle, i) => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'f32', 'TYPE_MISMATCH', 'Tile matmul requires typed f32 storage');
      ensure(record.elementCount === extents[i], 'BOUNDS', 'Tile matmul requires exact A/B/C extents');
      return record;
    });
    ensure(new Set(records).size === 3 && new Set(records.map(record => record.buffer).filter(Boolean)).size === records.filter(record => record.buffer).length, 'ALIAS_CONFLICT', 'Tile matmul A, B and C must be disjoint');
    const result = bytes => Object.freeze({kind: 'KhanTileMatmulResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze([Object.freeze({binding: 2, name: 'output', elementType: 'f32', bytes})]), faultVerified: true, numericDomain: 'finite-f32'});
    return this.#plannedJob(records, {
      readCount: 2, outputIndex: 2, privateBytes: reflection.privatePeakBytes, privateResources: reflection.privateResources, scratch: reflection.placeholderBytes ? [reflection.placeholderBytes] : [],
      // K = 0: the zero-length A and B are replaced by one private placeholder (never read: the K loop does not run).
      passes: reflection.logicalLength ? [{pipeline: data, bindings: reflection.placeholderBytes ? [3, 3, 2, 'fault', 'params'] : [0, 1, 2, 'fault', 'params'], dispatch: reflection.dispatch, uniformWords: reflection.uniformWords}] : [],
      checkFault: key => {
        ensure(key === 0xffffffff || key < reflection.logicalLength, 'FAULT_PROTOCOL', 'Tile matmul returned an invalid output-index fault key');
        if (key !== 0xffffffff) throw Object.assign(failure('COLLECTIVE_FAULT', `Nonfinite tile matmul operand, product or sum consumed by output index ${key}`), {key, pass: 0, site: 0, logicalIndex: key, faultClass: 'NonFinite', phase: 'tile_matmul'});
      },
      result, knownFinite: true,
    });
  }
  /** Row softmax (`exp-neg-approx-0`): input and output are typed f32 storage of the exact package extent. */
  submitSoftmax({softmaxPackage, bindings} = {}) {
    this.#active(); const data = softmaxPackageData(softmaxPackage), reflection = data.reflection;
    ensure(Array.isArray(bindings) && bindings.length === 2, 'BINDING_COUNT', 'Softmax requires input and output only');
    const handles = [];
    for (let i = 0; i < 2; i++) {ensure(Object.hasOwn(bindings, i), 'BINDING_COUNT', 'Softmax bindings must be dense'); handles.push(bindings[i]);}
    this.#active(); this.#granted(reflection.requiredLimits);
    const records = handles.map(handle => {
      const record = this.#record(handle, {role: 'storage', requireValid: true, requireIdle: false});
      ensure(record.elementType === 'f32', 'TYPE_MISMATCH', 'Softmax requires typed f32 storage');
      ensure(record.elementCount === reflection.logicalLength, 'BOUNDS', 'Softmax requires exact input/output extents');
      return record;
    });
    ensure(records[0] !== records[1] && (!records[0].buffer || records[0].buffer !== records[1].buffer), 'ALIAS_CONFLICT', 'Softmax input/output must be disjoint');
    const result = bytes => Object.freeze({kind: 'KhanSoftmaxResult', sha256: data.sha256, profile: reflection.profile, outputs: Object.freeze([Object.freeze({binding: 1, name: 'output', elementType: 'f32', bytes})]), faultVerified: true, numericDomain: 'finite-f32'});
    return this.#plannedJob(records, {
      privateBytes: reflection.privatePeakBytes, privateResources: reflection.privateResources, scratch: [],
      passes: reflection.logicalLength ? [{pipeline: data, bindings: [0, 1, 'fault', 'params'], dispatch: reflection.dispatch, uniformWords: reflection.uniformWords}] : [],
      checkFault: key => {
        ensure(key === 0xffffffff || key < reflection.logicalLength, 'FAULT_PROTOCOL', 'Softmax returned an invalid element-index fault key');
        if (key !== 0xffffffff) throw Object.assign(failure('COLLECTIVE_FAULT', `Nonfinite softmax input or difference at element index ${key}`), {key, pass: 0, site: 0, logicalIndex: key, faultClass: 'NonFinite', phase: 'softmax'});
      },
      result, knownFinite: true,
    });
  }
  /** Explicit bit upload for the tile/softmax paths; never grants finite-domain authority (the kernels fault on nonfinite bits). */
  async writeTileInput({tileMatmulPackage, softmaxPackage, handle, bytes} = {}) {
    ensure((tileMatmulPackage === undefined) !== (softmaxPackage === undefined), 'INVALID_CONSTRUCTION', 'Name exactly one tile or softmax package');
    const data = tileMatmulPackage !== undefined ? tileMatmulPackageData(tileMatmulPackage) : softmaxPackageData(softmaxPackage);
    const record = this.#record(handle, {role: 'storage'});
    ensure(record.elementType === 'f32', 'TYPE_MISMATCH', 'Tile bit uploads require owned typed f32 storage');
    const allowed = tileMatmulPackage !== undefined ? [data.reflection.extents.a, data.reflection.extents.b] : [data.reflection.logicalLength];
    ensure(allowed.includes(record.elementCount), 'BOUNDS', 'Tile input upload requires an exact package input extent');
    return this.#write(handle, bytes, 0, true, record.byteLength);
  }
  write(handle, source, { byteOffset = 0 } = {}) { return this.#write(handle, source, byteOffset, false); }
  /** Explicit bit upload for the checked transpose path; never grants finite-domain authority. */
  async writeTransposeInput({transposePackage, handle, bytes} = {}) {
    const data = transposePackageData(transposePackage);
    const record = this.#record(handle, {role: 'storage'});
    ensure(record.elementType === 'f32', 'TYPE_MISMATCH', 'Transpose bit uploads require owned typed f32 storage');
    ensure(record.elementCount === data.reflection.logicalLength, 'BOUNDS', 'Transpose input upload requires exact package extent');
    return this.#write(handle, bytes, 0, true, record.byteLength);
  }
  async #write(handle, source, byteOffset, allowNonfinite, exactBytes) {
    const record = this.#record(handle);
    ensure(safeInteger(byteOffset) && byteOffset % 4 === 0, 'ALIGNMENT', 'Write offset must be a multiple of 4');
    ensure(byteOffset <= record.byteLength, 'BOUNDS', 'Write exceeds resource');
    let copy;
    try {copy = ownedBytes(source, record.byteLength - byteOffset, 'GPU upload');}
    catch (cause) {throw failure(cause instanceof RangeError ? 'BOUNDS' : 'INVALID_DATA', 'Writes require bounded intrinsic Uint8Array bytes', cause);}
    ensure(copy.byteLength % 4 === 0, 'ALIGNMENT', 'Write size must be a multiple of 4');
    if (exactBytes !== undefined) ensure(copy.byteLength === exactBytes, 'BOUNDS', 'Transpose input requires a full exact upload');
    this.#record(handle);
    let finite = true;
    if (record.elementType === 'f32') {
      const view = new DataView(copy.buffer);
      for (let i = 0; i < copy.byteLength; i += 4) {
        if ((view.getUint32(i, true) & 0x7f800000) === 0x7f800000) finite = false;
      }
      ensure(allowNonfinite || finite, 'NUMERIC_DOMAIN', 'Typed f32 uploads must be finite');
    }
    if (!copy.byteLength) return;
    const wasValid = record.validity === 'valid', wasFinite = record.knownFinite;
    const job = this.#job([{ record, access: 'write' }], async job => {
      await this.#scoped(async () => {
        job.status = 'submitted'; job.submitted = true; record.validity = 'pending';
        this.#queue.writeBuffer(record.buffer, byteOffset, copy);
        await this.#complete(job);
      });
      record.validity = wasValid || byteOffset === 0 && copy.byteLength === record.byteLength ? 'valid' : 'uninitialized';
      record.knownFinite = record.elementType === 'f32' && finite && (wasFinite || byteOffset === 0 && copy.byteLength === record.byteLength);
    }, { kind: 'upload' });
    await job.wait();
  }
  submitSaxpy({ x, y, a, length }) {
    this.#active();
    this.#granted(SAXPY_LIMITS);
    ensure(x !== y, 'ALIAS_CONFLICT', 'SAXPY requires disjoint x/y resources');
    const xr = this.#record(x, { role: 'storage', requireValid: true, requireIdle: false });
    const yr = this.#record(y, { role: 'storage', requireValid: true, requireIdle: false });
    ensure([xr, yr].every(r => !r.elementType || r.elementType === 'f32'), 'TYPE_MISMATCH', 'SAXPY requires f32 storage');
    ensure(safeInteger(length) && length <= 0xffffffff && length * 4 <= xr.byteLength && length * 4 <= yr.byteLength, 'BOUNDS', 'SAXPY length exceeds input buffers');
    ensure(typeof a === 'number' && Number.isFinite(a) && Number.isFinite(Math.fround(a)), 'INVALID_DATA', 'SAXPY scalar must be finite f32');
    const groups = Math.ceil(length / 64);
    ensure(groups <= this.#device.limits.maxComputeWorkgroupsPerDimension, 'LIMIT_UNAVAILABLE', 'Dispatch exceeds granted limit');
    return this.#job([{ record: xr, access: 'read' }, { record: yr, access: 'write' }], async job => {
      if (length === 0) return;
      let params;
      try {
        await this.#scoped(async () => {
          job.status = 'compiling';
          if (!this.#pipeline) {
            const compileStarted = performance.now();
            const module = this.#device.createShaderModule({ label: 'Khan SAXPY', code: SAXPY_WGSL });
            if (typeof module.getCompilationInfo === 'function') {
              const info = await this.#alive(module.getCompilationInfo());
              if (info.messages.some(m => m.type === 'error')) throw failure('SHADER_COMPILE_FAILED', 'WGSL shader has compilation errors', undefined, { diagnostics: diagnosticsOf(info) });
            }
            try { this.#pipeline = await this.#alive(this.#device.createComputePipelineAsync({ label: 'Khan SAXPY', layout: 'auto', compute: { module, entryPoint: SAXPY_REFLECTION.entryPoint } })); }
            catch (cause) { if (cause instanceof GpuRuntimeError) throw cause; throw failure('PIPELINE_FAILED', 'Compute pipeline failed', cause); }
            job.compileMs += performance.now() - compileStarted;
          }
          params = this.#allocate('uniform', 16);
          const packed = new ArrayBuffer(16), view = new DataView(packed);
          view.setFloat32(0, a, true); view.setUint32(4, length, true);
          job.status = 'submitted'; job.submitted = true;
          this.#queue.writeBuffer(params.buffer, 0, packed);
          const bindings = this.#device.createBindGroup({ layout: this.#pipeline.getBindGroupLayout(0), entries: [xr, yr, params].map((record, binding) => ({ binding, resource: { buffer: record.buffer, offset: 0, size: record.byteLength } })) });
          const encoder = this.#device.createCommandEncoder({ label: 'Khan SAXPY submission' });
          const pass = encoder.beginComputePass(); pass.setPipeline(this.#pipeline); pass.setBindGroup(0, bindings); pass.dispatchWorkgroups(groups, 1, 1); pass.end();
          job.status = 'submitted'; job.submitted = true; yr.validity = 'pending'; yr.knownFinite = false;
          this.#queue.submit([encoder.finish()]); await this.#complete(job);
        });
        yr.validity = 'valid';
      } catch (error) { this.#pipeline = undefined; throw error; } finally { if (params && (!job.submitted || job.completionKnown)) this.#free(params); else if (params && params.state !== 'destroyed') params.state = 'quarantined'; }
    });
  }
  async read(handle, { byteOffset = 0, byteLength } = {}) {
    const source = this.#record(handle, { role: 'storage', requireValid: true });
    byteLength ??= source.byteLength - byteOffset;
    ensure(safeInteger(byteOffset) && safeInteger(byteLength) && byteOffset % 4 === 0 && byteLength % 4 === 0, 'ALIGNMENT', 'Read copy offset and size must be multiples of 4');
    ensure(byteOffset <= source.byteLength && byteLength <= source.byteLength - byteOffset, 'BOUNDS', 'Read exceeds buffer');
    if (!byteLength) return new Uint8Array();
    const job = this.#job([{ record: source, access: 'read' }], async job => {
      let staging;
      try {
        return await this.#scoped(async () => {
          staging = this.#allocate('readback', byteLength);
          const encoder = this.#device.createCommandEncoder({ label: 'Khan owned readback' });
          encoder.copyBufferToBuffer(source.buffer, byteOffset, staging.buffer, 0, byteLength);
          job.status = 'submitted'; job.submitted = true; this.#queue.submit([encoder.finish()]);
          await this.#complete(job);
          return this.#ownedReadback(staging, job);
        });
      } finally {
        if (staging) this.#cleanupPrivate([staging], job);
      }
    }, { kind: 'readback' });
    return (await job.wait()).value;
  }
  /**
   * Role wipe: overwrite the whole resource with zeros on the device and prove GPU completion before the resource is valid
   * again (valid, all zero). A zero-extent typed handle has nothing to wipe. Every role that can be cleared has this path;
   * the VM program role has no COPY_DST usage by design and is wiped only by destruction.
   */
  async wipe(handle) {
    const record = this.#record(handle);
    ensure(record.role === 'storage' || record.role === 'uniform', 'ROLE_MISMATCH', 'Only storage and uniform resources can be wiped');
    if (!record.buffer) { record.validity = 'valid'; return; }
    const job = this.#job([{ record, access: 'write' }], async job => {
      await this.#scoped(async () => {
        const encoder = this.#device.createCommandEncoder({ label: 'Khan wipe' });
        encoder.clearBuffer(record.buffer);
        job.status = 'submitted'; job.submitted = true; record.validity = 'pending'; record.knownFinite = false;
        this.#queue.submit([encoder.finish()]); await this.#complete(job);
      });
      record.validity = 'valid'; record.knownFinite = record.elementType === 'f32';
    }, { kind: 'wipe' });
    await job.wait();
  }
  /**
   * Fixed-size storage pool. A row is handed out again only after its previous lease ended through `release` (idle, GPU
   * completion proven, wipe proven) or the row was destroyed; nothing is reclaimed by age. `checkout()` returns an ordinary
   * zero-initialized storage handle of this runtime and generation.
   */
  createPool({ byteLength, capacity = 8, elementType } = {}) {
    this.#active();
    ensure(safeInteger(byteLength) && byteLength > 0 && byteLength % 4 === 0, 'INVALID_SIZE', 'Pool buffers need a positive multiple-of-4 size');
    ensure(elementType === undefined || ['f32', 'i32', 'u32'].includes(elementType), 'TYPE_MISMATCH', 'Pool element type must be f32/i32/u32');
    let model;
    try { model = new BufferPoolModel({ capacity }); } catch (cause) { throw failure(cause.code ?? 'POOL_CAPACITY', cause.message, cause); }
    const rows = new Map(), leases = new Map();
    const mapped = operation => { try { return operation(); } catch (cause) { if (cause instanceof GpuRuntimeError) throw cause; throw failure(cause.code ?? 'POOL_ERROR', cause.message, cause); } };
    return Object.freeze({
      checkout: async () => {
        this.#active();
        const taken = mapped(() => model.checkout());
        try {
          let handle;
          if (taken.fresh) {
            handle = await (elementType ? this.createTypedStorage({ elementType, length: byteLength / 4 }) : this.#create('storage', byteLength));
            rows.set(taken.row, handle);
            await this.wipe(handle); // initialization path: a fresh row is explicitly zeroed, never "uninitialized but readable"
          } else {
            handle = rows.get(taken.row); this.#record(handle, { requireValid: true });
          }
          leases.set(handle, taken); return handle;
        } catch (error) { mapped(() => model.destroy(taken)); const handle = rows.get(taken.row); if (handle) { try { this.dispose(handle); } catch { /* quarantined or lost: never reused */ } } throw error; }
      },
      release: async handle => {
        const lease = leases.get(handle); ensure(lease, 'POOL_FOREIGN', 'Not a currently leased row of this pool');
        try { await this.wipe(handle); }
        catch (error) {
          if (error.code === 'LEASE_CONFLICT') throw error; // GPU work may still use the row: it stays leased
          mapped(() => model.destroy(lease)); leases.delete(handle); try { this.dispose(handle); } catch { /* quarantined or lost: never reused */ }
          throw error;
        }
        mapped(() => model.release(lease, { completion: 'known', wiped: true })); leases.delete(handle);
      },
      discard: handle => {
        const lease = leases.get(handle); ensure(lease, 'POOL_FOREIGN', 'Not a currently leased row of this pool');
        this.dispose(handle); mapped(() => model.destroy(lease)); leases.delete(handle);
      },
      snapshot: () => model.snapshot(),
    });
  }
  /**
   * Recovery after loss restarts at `requestAdapter()` with a fresh adapter (a consumed adapter is refused), and the new runtime
   * continues the generation counter, so no handle of the lost runtime can be mistaken for a current one. Nothing is replayed.
   */
  static async recover({ previous, ...options } = {}) {
    ensure(previous !== null && typeof previous === 'object' && #device in previous, 'RECOVER_PREVIOUS', 'recover requires the lost GpuRuntime');
    ensure(previous.#state === 'lost' || previous.#state === 'faulted', 'NOT_LOST', 'Only a lost or faulted runtime can be recovered');
    const runtime = await GpuRuntime.create(options);
    runtime.#generation = previous.#generation + 1;
    runtime.#report = Object.freeze({ ...runtime.#report, recoveredFromGeneration: previous.#generation });
    return runtime;
  }
  dispose(handle) { const record = this.#record(handle); this.#free(record); }
  /** Internal capability seam; only the VM host can issue either request kind. */
  async createVmResources(request) {
    const init = consumeGpuVmRequest(request, 'init'), data = gpuVmPackageData(init.vmPackage);
    this.#active(); this.#granted(data.reflection.requiredLimits);
    ensure(this.#pendingCreates < this.#maxJobs, 'QUEUE_BUDGET', 'Pending VM allocation queue is full');
    this.#pendingCreates++;
    try { return await this.#serialize(async () => {
      const records = []; let handle;
      try {
        await this.#scoped(async () => {
          ensure(this.#nextVmGeneration <= 0xffffffff, 'STALE_GENERATION', 'VM resource generation exhausted');
          const sizes = [data.imageWords.length * 4, ...init.memory.map((words,i) => Math.max(4, (words.length + (i === 1 ? init.lanes : 0)) * 4)), init.control.byteLength, 80];
          const peak = sizes.reduce((sum, size) => sum + size, 0) + sizes[2] + sizes[3] + sizes[4];
          ensure(peak <= this.#budget - this.#allocated, 'BUDGET_EXCEEDED', 'Persistent VM resource/readback peak exceeds budget');
          ensure(this.#resources.size + 9 <= this.#maxResources, 'RESOURCE_BUDGET', 'Persistent VM resource count exceeds budget');
          const image = new Uint8Array(sizes[0]), view = new DataView(image.buffer);
          data.imageWords.forEach((word, i) => view.setUint32(i * 4, word, true));
          const roles = ['vm-program','vm-read-only','storage','storage','fault','uniform'];
          const bound = sizes.map((size, i) => { const record = this.#allocate(roles[i], size, i === 0 ? image : undefined); records.push(record); return record; });
          const staging = [sizes[4],sizes[2],sizes[3]].map(size => { const record = this.#allocate('readback', size); records.push(record); return record; });
          const generation = this.#nextVmGeneration++;
          handle = Object.freeze({kind:'KhanGpuVmResources',generation,deviceGeneration:this.#generation});
          this.#vmSessions.set(handle, {data,vmPackage:init.vmPackage,bound,staging,records,initial:init.memory,initialized:false,lanes:init.lanes,disposed:false,generation});
        });
        return handle;
      } catch (error) { this.#cleanupPrivate(records, {submitted:false}); throw error; }
    }); } finally { this.#pendingCreates--; }
  }
  submitVm(handle, request) {
    const dispatch = consumeGpuVmRequest(request, 'dispatch');
    this.#active(); const session = this.#vmSessions.get(handle);
    ensure(session && !session.disposed && dispatch.resources === handle, 'FOREIGN_HANDLE', 'Unknown VM session resources');
    ensure(handle.deviceGeneration === this.#generation, 'STALE_GENERATION', 'VM device generation changed');
    for (const record of session.records) {
      ensure(record.generation === this.#generation && record.state === 'unmapped', 'QUARANTINED', 'VM resource state is unavailable');
    }
    ensure(dispatch.launch.byteLength === 80 && dispatch.control.byteLength === session.bound[4].byteLength, 'VM_ABI', 'Exact VM control/launch sizes required');
    ensure(session.lanes <= this.#device.limits.maxComputeWorkgroupsPerDimension, 'LIMIT_UNAVAILABLE', 'VM exact dispatch exceeds granted count');
    const bindings = session.records.map((record, i) => ({record,access:i < 2 ? 'read' : 'write'}));
    return this.#job(bindings, async job => {
      try {
        let result;
        await this.#scoped(async () => {
          const pipeline = await this.#kernelPipeline({code:session.data.code,sha256:session.data.codeSha256,reflection:session.data.reflection}, job);
          ensure(!job.cancelled, 'CANCELLED', 'VM cancelled before submission');
          const group = this.#device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:session.bound.map((record,binding) => ({binding,resource:{buffer:record.buffer,offset:0,size:record.byteLength}}))});
          const encoder = this.#device.createCommandEncoder({label:'Khan common32 GPU VM quantum'});
          const pass = encoder.beginComputePass(); pass.setPipeline(pipeline); pass.setBindGroup(0,group); pass.dispatchWorkgroups(session.lanes,1,1); pass.end();
          [4,2,3].forEach((index,i) => encoder.copyBufferToBuffer(session.bound[index].buffer,0,session.staging[i].buffer,0,session.bound[index].byteLength));
          const command = encoder.finish(); job.status = 'submitted'; job.submitted = true;
          if (!session.initialized) {
            session.initial.forEach((words,i) => {
              const bytes = new Uint8Array(Math.max(4,words.length*4)), view = new DataView(bytes.buffer);
              words.forEach((word,j) => view.setUint32(j*4,word,true)); this.#queue.writeBuffer(session.bound[i+1].buffer,0,bytes);
            });
          }
          this.#queue.writeBuffer(session.bound[4].buffer,0,dispatch.control);
          this.#queue.writeBuffer(session.bound[5].buffer,0,dispatch.launch);
          session.bound.slice(2,5).forEach(record => {record.validity='pending';});
          this.#queue.submit([command]); await this.#complete(job); job.status='readback';
          const control = await this.#ownedReadback(session.staging[0],job);
          const lane = await this.#ownedReadback(session.staging[1],job), atomic = await this.#ownedReadback(session.staging[2],job);
          result = Object.freeze({control,lane,atomic,deviceGeneration:this.#generation,resourceGeneration:session.generation});
        });
        session.initialized=true; session.initial=null;
        // Only the VM host can qualify these internal audit bytes as completed outputs.
        session.bound.forEach(record => {record.validity='valid';}); return result;
      } catch (error) { this.#kernelPipelines.delete(session.data.codeSha256); throw error; }
    }, {cancelUntilSubmit:true});
  }
  disposeVmResources(handle) {
    const session = this.#vmSessions.get(handle);
    ensure(session, 'FOREIGN_HANDLE', 'Unknown VM session resources');
    if (session.disposed) return;
    for (const record of session.records) ensure(record.leases.size === 0 && !['quarantined','mapping-pending','mapped'].includes(record.state), 'LEASE_CONFLICT', 'VM disposal requires known idle resources');
    session.disposed=true; session.initial=null;
    for (const record of session.records) this.#free(record);
  }
  async readTyped(handle) {
    const record = this.#record(handle, {role: 'storage', requireValid: true});
    ensure(record.elementType, 'TYPE_MISMATCH', 'Typed read requires a typed storage handle');
    const bytes = await this.read(handle);
    const Type = {f32: Float32Array, i32: Int32Array, u32: Uint32Array}[record.elementType];
    const values = new Type(bytes.byteLength / 4), view = new DataView(bytes.buffer);
    for (let i = 0; i < values.length; i++) values[i] = record.elementType === 'f32' ? view.getFloat32(i * 4, true) : record.elementType === 'i32' ? view.getInt32(i * 4, true) : view.getUint32(i * 4, true);
    if (record.elementType === 'f32') ensure(values.every(Number.isFinite), 'NUMERIC_DOMAIN', 'Typed f32 readback is not finite');
    return values;
  }
  destroy() {
    if (this.#state === 'destroyed') return;
    if (this.#state === 'active') this.#terminate('destroyed', failure('DESTROYED', 'Runtime was destroyed'));
    this.#state = 'destroyed'; this.#device.destroy();
    this.#pipeline = undefined; this.#kernelPipelines.clear();
    for (const record of [...this.#resources]) this.#free(record);
  }
  static {
    const createResources = this.prototype.createVmResources, submit = this.prototype.submitVm;
    const dispose = this.prototype.disposeVmResources, snapshot = this.prototype.snapshot, destroy = this.prototype.destroy;
    fixedVmRuntimeAccess = runtime => {
      ensure(runtime !== null && typeof runtime === 'object' && #device in runtime, 'VM_RUNTIME_BRAND', 'A real production GPU runtime private brand is required');
      return Object.freeze({
        createResources: request => Reflect.apply(createResources,runtime,[request]),
        submit: (resources,request) => Reflect.apply(submit,runtime,[resources,request]),
        dispose: resources => Reflect.apply(dispose,runtime,[resources]),
        snapshot: () => Reflect.apply(snapshot,runtime,[]),
        destroy: () => Reflect.apply(destroy,runtime,[]),
      });
    };
  }
}

export async function runSaxpy({ gpu = globalThis.navigator?.gpu, x, y, a, policy = 'prefer-gpu', cpuFallback, ...runtimeOptions }) {
  ensure(['prefer-gpu', 'gpu-required', 'cpu-only'].includes(policy), 'INVALID_POLICY', 'Unknown execution policy');
  ensure(x instanceof Float32Array && y instanceof Float32Array && x.length === y.length && Number.isFinite(a) && Number.isFinite(Math.fround(a)), 'INVALID_DATA', 'SAXPY requires equal Float32Array inputs and finite f32 scalar');
  ensure(x.every(Number.isFinite) && y.every(Number.isFinite), 'INVALID_DATA', 'SAXPY baseline requires finite inputs');
  const input = { x: x.slice(), y: y.slice(), a: Math.fround(a) };
  // Selection sees only the policy, what the artifact declares and the outcome of the runtime's own capability attempt.
  const usableCpu = cpuFallback?.algorithm === SAXPY_REFLECTION.algorithm && typeof cpuFallback.run === 'function';
  const declared = { gpu: { algorithm: SAXPY_REFLECTION.algorithm, semantic_equivalence: 'reference' }, ...(usableCpu ? { cpu: { algorithm: SAXPY_REFLECTION.algorithm, semantic_equivalence: cpuFallback.semanticEquivalence ?? 'caller-declared-equivalent' } } : {}) };
  const cpu = async selection => {
    ensure(usableCpu, 'NO_EQUIVALENT_FALLBACK', 'An explicitly equivalent SAXPY CPU implementation is required');
    const values = await cpuFallback.run(input);
    ensure(values instanceof Float32Array && values.length === y.length, 'FALLBACK_CONTRACT', 'CPU fallback returned an invalid result');
    return { backend: 'cpu', reason: selection.reason, semantic_equivalence: selection.semantic_equivalence, selection_order: selection.order, values: values.slice() };
  };
  if (policy === 'cpu-only') {
    let selection;
    try { selection = selectImplementation({ policy, declared, probe: mintProbe({ ready: false, code: 'NOT_ATTEMPTED' }) }); }
    catch (error) { if (error instanceof SelectionError) throw failure('NO_EQUIVALENT_FALLBACK', 'An explicitly equivalent SAXPY CPU implementation is required', error); throw error; }
    return cpu(selection);
  }
  if (!x.length) return { backend: 'none', reason: 'EMPTY_WORKLOAD', values: new Float32Array() };
  let runtime, attemptError;
  try { runtime = await GpuRuntime.create({ ...runtimeOptions, gpu }); }
  catch (error) { attemptError = error; }
  let selection;
  try { selection = selectImplementation({ policy, declared, probe: mintProbe(attemptError ? { ready: false, code: attemptError.code } : { ready: true }) }); }
  catch (error) { if (error instanceof SelectionError && attemptError) throw attemptError; throw error; }
  if (selection.backend === 'cpu') return cpu(selection);
  try {
    const xb = await runtime.createStorage({ byteLength: x.byteLength }), yb = await runtime.createStorage({ byteLength: y.byteLength });
    await runtime.write(xb, new Uint8Array(input.x.buffer)); await runtime.write(yb, new Uint8Array(input.y.buffer));
    await runtime.submitSaxpy({ x: xb, y: yb, a: input.a, length: x.length }).wait();
    const result = await runtime.read(yb);
    return { backend: 'webgpu', reason: selection.reason, semantic_equivalence: selection.semantic_equivalence, selection_order: selection.order, values: new Float32Array(result.buffer) };
  } finally { runtime.destroy(); }
}
