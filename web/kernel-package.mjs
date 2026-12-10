/** Integrity/semantic binding for trusted compiler elementwise-wgsl-0 packages. */
const packages = new WeakMap();
const integer = value => Number.isSafeInteger(value) && value >= 0;
const TYPES = new Set(['f32', 'i32', 'u32', 'bool']);
const IDENT = /^[A-Za-z_][A-Za-z0-9_.]{0,63}$/;
/** Proposed `elementwise-atomic-add-0`: a distinct ABI, so a consumer that does not know atomic bindings refuses the package. */
export const ATOMIC_KERNEL_ABI = 'elementwise-atomic-wgsl-0';
/** Proposed `structured-workgroup-0`: workgroup memory and the workgroup barrier; a distinct ABI so a consumer without them refuses the package. */
export const STRUCTURED_KERNEL_ABI = 'structured-workgroup-wgsl-0';
const STRUCTURED_PROFILE = 'structured-workgroup-0';
const STRUCTURED_FIELDS = ['profile', 'workgroupMemory', 'workgroupBytes', 'barriers', 'loops', 'globalAccess', 'inactiveLoad', 'workgroupBounds', 'faultKey', 'secretRoles', 'secretLint'];
const STRUCTURED_FIXED = {loops: 'literal-bounded-unrolled', globalAccess: 'gpu-index-only-masked-by-active', inactiveLoad: 'zero', workgroupBounds: 'checked-load-fault-and-continue', faultKey: 'minimum-active-invocation-index', secretLint: 'source-shape-no-constant-time-claim'};
const STRUCTURED_BARRIER_FIXED = {scope: 'workgroup', control: 'launch-or-workgroup-uniform-proved', tailInvocations: 'participate'};
const STRUCTURED_MAX_ARRAYS = 4, STRUCTURED_MAX_BYTES = 16384;
const BASE_FIELDS = ['schemaVersion', 'kind', 'abiVersion', 'packingSchema', 'buildId', 'entryPoint', 'workgroupSize', 'dispatchContract', 'parameterBytes', 'parameters', 'bindings', 'requiredFeatures', 'requiredLimits', 'aliasPolicy', 'numericContract', 'faultProtocol', 'zeroLength'];
export class KernelPackageError extends Error {
  constructor(code, message, cause) {super(message, cause === undefined ? undefined : {cause}); this.name = 'KernelPackageError'; this.code = code;}
}
function ensure(condition, message, code = 'KERNEL_SCHEMA') {if (!condition) throw new KernelPackageError(code, message);}
function keys(object, fields) {
  ensure(object && typeof object === 'object' && !Array.isArray(object), 'expected kernel schema object');
  ensure(Object.keys(object).length === fields.length && Object.keys(object).every(key => fields.includes(key)) && fields.every(key => Object.hasOwn(object, key)), 'unknown or missing kernel schema field');
}
function equal(a, b) {
  if (a === b) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) !== Array.isArray(b)) return false;
  const aa = Object.keys(a), bb = Object.keys(b);
  return aa.length === bb.length && aa.every(key => Object.hasOwn(b, key) && equal(a[key], b[key]));
}
function freeze(value) {if (value && typeof value === 'object') {Object.values(value).forEach(freeze); Object.freeze(value);} return value;}
function clone(input) {
  let text;
  try {text = typeof input === 'string' ? input : JSON.stringify(input);}
  catch (cause) {throw new KernelPackageError('KERNEL_SCHEMA', 'kernel reflection must be JSON-safe', cause);}
  ensure(typeof text === 'string' && new TextEncoder().encode(text).byteLength <= 1048576, 'kernel reflection byte budget exhausted');
  try {return JSON.parse(text);} catch (cause) {throw new KernelPackageError('KERNEL_SCHEMA', 'invalid kernel reflection JSON', cause);}
}
function validate(reflection) {
  const atomicAbi = reflection?.abiVersion === ATOMIC_KERNEL_ABI, structuredAbi = reflection?.abiVersion === STRUCTURED_KERNEL_ABI;
  keys(reflection, atomicAbi ? [...BASE_FIELDS, 'atomics'] : structuredAbi ? [...BASE_FIELDS, 'structured'] : BASE_FIELDS);
  ensure(reflection.schemaVersion === 1 && reflection.kind === 'khan-wgsl-kernel' && reflection.abiVersion === (atomicAbi ? ATOMIC_KERNEL_ABI : structuredAbi ? STRUCTURED_KERNEL_ABI : 'elementwise-wgsl-0') && reflection.packingSchema === 'gpu-scalars-le-0', 'unsupported kernel package schema/ABI');
  ensure(typeof reflection.buildId === 'string' && typeof reflection.entryPoint === 'string' && (atomicAbi || structuredAbi ? /^private-sha256-[a-f0-9]{16}$/ : /^private-fnv64-[a-f0-9]{16}$/).test(reflection.buildId) && /^khan_kernel_[a-f0-9]{2,128}$/.test(reflection.entryPoint) && reflection.entryPoint.slice('khan_kernel_'.length).length % 2 === 0, 'invalid kernel identifiers');
  const workgroup = reflection.workgroupSize;
  ensure(Array.isArray(workgroup) && workgroup.length === 3 && integer(workgroup[0]) && workgroup[0] >= 1 && workgroup[0] <= 256 && workgroup[1] === 1 && workgroup[2] === 1, 'invalid kernel workgroup bounds');
  keys(reflection.dispatchContract, ['dimensions', 'workgroupsY', 'workgroupsZ', 'workgroupsX', 'mandatory']);
  ensure(equal(reflection.dispatchContract, {dimensions: 1, workgroupsY: 1, workgroupsZ: 1, workgroupsX: 'ceil(logicalLength/workgroupSizeX)', mandatory: true}), 'kernel requires exact one-dimensional dispatch');
  ensure(Array.isArray(reflection.parameters) && reflection.parameters.length <= 16, 'invalid kernel parameter budget');
  const parameterBytes = Math.ceil((reflection.parameters.length + 1) * 4 / 16) * 16;
  ensure(reflection.parameterBytes === parameterBytes, 'kernel uniform size/layout mismatch');
  const names = new Set(); let declaredFloat = false;
  for (const [index, p] of reflection.parameters.entries()) {
    keys(p, ['name', 'type', 'wireType', 'offset']);
    ensure(typeof p.name === 'string' && IDENT.test(p.name) && !names.has(p.name) && TYPES.has(p.type) && !(structuredAbi && p.type === 'f32') && p.wireType === (p.type === 'bool' ? 'u32' : p.type) && p.offset === 4 + index * 4, 'invalid kernel parameter type/layout');
    names.add(p.name); declaredFloat ||= p.type === 'f32';
  }
  ensure(Array.isArray(reflection.bindings) && reflection.bindings.length >= 3 && reflection.bindings.length <= 6, 'invalid kernel binding budget');
  const count = reflection.bindings.length - 2; let outputs = 0; const atomicSlots = [];
  for (const [index, b] of reflection.bindings.entries()) {
    const flagged = index < count && atomicAbi && b && typeof b === 'object' && Object.hasOwn(b, 'atomic');
    keys(b, flagged ? ['group', 'binding', 'name', 'role', 'access', 'elementType', 'elementBytes', 'usage', 'initialized', 'atomic'] : ['group', 'binding', 'name', 'role', 'access', 'elementType', 'elementBytes', 'usage', 'initialized']);
    ensure(b.group === 0 && b.binding === index && b.initialized === true, 'kernel binding order/group/initialization mismatch');
    if (index < count) {
      ensure(typeof b.name === 'string' && IDENT.test(b.name) && !names.has(b.name) && (structuredAbi ? ['i32', 'u32'] : ['f32', 'i32', 'u32']).includes(b.elementType) && b.elementBytes === 4 && b.role === 'storage' && ['read', 'read_write'].includes(b.access) && b.usage === 140, 'invalid typed kernel storage binding');
      if (flagged) {
        ensure(b.atomic === true && b.access === 'read_write' && ['i32', 'u32'].includes(b.elementType), 'atomic kernel bindings must be read_write u32 or i32 storage');
        atomicSlots.push(index);
      }
      names.add(b.name); declaredFloat ||= b.elementType === 'f32'; outputs += b.access === 'read_write' ? 1 : 0;
    } else if (index === count) {
      ensure(b.name === 'params' && b.role === 'uniform' && b.access === 'read' && b.elementType === 'Params' && b.elementBytes === parameterBytes && b.usage === 72, 'invalid kernel uniform binding');
    } else {
      ensure(b.name === 'fault' && b.role === 'fault' && b.access === 'read_write' && b.elementType === 'atomic<u32>' && b.elementBytes === 4 && b.usage === 140, 'invalid private kernel fault binding');
    }
  }
  ensure(outputs > 0 && reflection.aliasPolicy === 'disjoint-storage-bindings', 'kernel needs disjoint initialized outputs');
  ensure(Array.isArray(reflection.requiredFeatures) && reflection.requiredFeatures.length === 0, 'unsupported optional kernel device features');
  const limits = {maxComputeWorkgroupSizeX: workgroup[0], maxComputeInvocationsPerWorkgroup: workgroup[0], maxStorageBuffersPerShaderStage: count + 1, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: parameterBytes, maxBindingsPerBindGroup: count + 2};
  if (structuredAbi) limits.maxComputeWorkgroupStorageSize = Math.max(4, validateStructured(reflection.structured, workgroup[0], names));
  keys(reflection.requiredLimits, Object.keys(limits)); ensure(equal(reflection.requiredLimits, limits), 'kernel device requirements mismatch');
  keys(reflection.numericContract, ['floatMode', 'requiresFloatDomain', 'finiteDomain', 'domainProof', 'shaderFaultCoverage', 'comparison', 'signedZero', 'integerMode']);
  const numeric = reflection.numericContract;
  ensure(typeof numeric.requiresFloatDomain === 'boolean' && (!declaredFloat || numeric.requiresFloatDomain) && !(structuredAbi && numeric.requiresFloatDomain), 'invalid kernel float-domain capability');
  ensure(equal({...numeric, requiresFloatDomain: false}, {floatMode: 'portable-finite-f32', requiresFloatDomain: false, finiteDomain: ['inputs', 'intermediates', 'outputs'], domainProof: 'not-proved', shaderFaultCoverage: 'bounds-only', comparison: 'algorithm-declared-tolerance', signedZero: 'numeric-equivalence', integerMode: 'explicit-wrapping'}), 'unsupported kernel numeric contract');
  keys(reflection.faultProtocol, ['kind', 'binding', 'initialValue', 'faultCode', 'completion', 'failedOutputs']);
  ensure(equal(reflection.faultProtocol, {kind: 'bounds-min-lane-v0', binding: count + 1, initialValue: 4294967295, faultCode: 'R005', completion: 'queue-and-fault-readback', failedOutputs: 'invalid'}), 'unsupported kernel fault protocol');
  ensure(reflection.zeroLength === 'host-no-dispatch-no-allocation', 'unsupported kernel zero-length protocol');
  if (atomicAbi) {
    keys(reflection.atomics, ['bindings', 'extent', 'index', 'faultKey', 'order', 'resultValue']);
    ensure(atomicSlots.length > 0 && equal(reflection.atomics, {bindings: atomicSlots, extent: 'binding-independent-of-logical-length', index: 'checked-u32-per-operation', faultKey: 'invocation-index', order: 'relaxed', resultValue: 'none'}), 'atomic kernel protocol mismatch');
  }
  return count;
}
/** Closed `structured` object of the structured-workgroup-0 profile; returns the proved workgroup byte total. */
function validateStructured(structured, size, names) {
  keys(structured, STRUCTURED_FIELDS);
  ensure(structured.profile === STRUCTURED_PROFILE, 'unsupported structured kernel profile');
  const memory = structured.workgroupMemory;
  ensure(Array.isArray(memory) && memory.length <= STRUCTURED_MAX_ARRAYS, 'invalid structured workgroup memory array budget');
  const arrays = new Set(); let total = 0;
  for (const row of memory) {
    keys(row, ['name', 'element', 'count', 'bytes', 'initialization']);
    ensure(typeof row.name === 'string' && IDENT.test(row.name) && !arrays.has(row.name) && ['u32', 'i32'].includes(row.element) && row.count === size && row.bytes === 4 * row.count && row.initialization === 'statically-proved-before-read', 'invalid structured workgroup memory row');
    arrays.add(row.name); total += row.bytes;
  }
  ensure(structured.workgroupBytes === total && total <= STRUCTURED_MAX_BYTES, 'structured workgroup byte total mismatch or above budget');
  keys(structured.barriers, ['scope', 'static', 'perInvocation', 'control', 'tailInvocations']);
  const barriers = structured.barriers;
  ensure(integer(barriers.static) && integer(barriers.perInvocation) && barriers.perInvocation >= barriers.static && barriers.scope === STRUCTURED_BARRIER_FIXED.scope && barriers.control === STRUCTURED_BARRIER_FIXED.control && barriers.tailInvocations === STRUCTURED_BARRIER_FIXED.tailInvocations, 'invalid structured barrier protocol');
  for (const [field, value] of Object.entries(STRUCTURED_FIXED)) ensure(structured[field] === value, `unsupported structured ${field} rule`);
  const roles = structured.secretRoles;
  ensure(Array.isArray(roles) && roles.every((role, i) => typeof role === 'string' && IDENT.test(role) && names.has(role) && roles.indexOf(role) === i), 'invalid structured secret roles');
  return total;
}

export async function loadKernelPackage(wgslBytes, input, {sha256} = {}) {
  ensure(wgslBytes instanceof Uint8Array && wgslBytes.byteLength > 0 && wgslBytes.byteLength <= 1048576, 'invalid WGSL byte budget');
  const owned = new Uint8Array(wgslBytes); const reflection = clone(input); validate(reflection);
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted WGSL digest is required', 'KERNEL_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, 'WGSL digest mismatch', 'KERNEL_DIGEST');
  let code;
  try {code = new TextDecoder('utf-8', {fatal: true}).decode(owned);} catch (cause) {throw new KernelPackageError('KERNEL_ABI', 'invalid WGSL UTF-8', cause);}
  const records = code.split('\n').filter(line => line.startsWith('// khan.abi '));
  ensure(records.length === 1, 'missing or duplicate WGSL semantic record', 'KERNEL_ABI');
  ensure(new TextEncoder().encode(records[0]).byteLength <= 1048576, 'WGSL semantic record byte budget exhausted', 'KERNEL_ABI');
  let record;
  try {record = JSON.parse(records[0].slice('// khan.abi '.length));} catch (cause) {throw new KernelPackageError('KERNEL_ABI', 'invalid WGSL semantic record JSON', cause);}
  keys(record, ['schemaVersion', 'kind', 'reflection']);
  ensure(record.schemaVersion === 1 && record.kind === 'khan-wgsl-abi', 'unknown WGSL semantic record schema', 'KERNEL_ABI');
  validate(record.reflection);
  ensure(equal(record.reflection, reflection), 'WGSL semantic reflection mismatch', 'KERNEL_ABI');
  const snapshot = freeze({abiVersion: reflection.abiVersion, sha256, buildId: reflection.buildId, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanKernelPackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code, reflection: freeze(reflection), sha256})); return handle;
}

/** Internal fixed host integration; contains no device, buffer or shader authority. */
export function kernelPackageData(handle) {
  ensure(packages.has(handle), 'unknown or unverified compiler kernel package', 'KERNEL_PACKAGE'); return packages.get(handle);
}
export function packKernelParameters(handle, length, input) {
  const {reflection} = kernelPackageData(handle);
  ensure(integer(length) && length <= 0xffffffff, 'invalid kernel logical length', 'KERNEL_PARAMETERS');
  ensure(Array.isArray(input) && input.length === reflection.parameters.length, 'kernel parameter count mismatch', 'KERNEL_PARAMETERS');
  const bytes = new Uint8Array(reflection.parameterBytes), view = new DataView(bytes.buffer); view.setUint32(0, length, true);
  for (let i = 0; i < reflection.parameters.length; i++) {
    ensure(Object.hasOwn(input, i), 'kernel parameters must be dense', 'KERNEL_PARAMETERS');
    const value = input[i], field = reflection.parameters[i];
    if (field.type === 'f32') {ensure(typeof value === 'number' && Number.isFinite(value) && Number.isFinite(Math.fround(value)), 'kernel f32 must be finite', 'KERNEL_PARAMETERS'); view.setFloat32(field.offset, value, true);}
    else if (field.type === 'i32') {ensure(Number.isInteger(value) && value >= -2147483648 && value <= 2147483647, 'kernel i32 out of range', 'KERNEL_PARAMETERS'); view.setInt32(field.offset, value, true);}
    else if (field.type === 'u32') {ensure(integer(value) && value <= 0xffffffff, 'kernel u32 out of range', 'KERNEL_PARAMETERS'); view.setUint32(field.offset, value, true);}
    else {ensure(typeof value === 'boolean', 'kernel bool requires boolean', 'KERNEL_PARAMETERS'); view.setUint32(field.offset, value ? 1 : 0, true);}
  }
  return bytes;
}
