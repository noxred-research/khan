import {GPU_SCHEMA} from '../generated/gpu-contract.mjs';
import {bytes, digest, freeze, uint} from './contract.mjs';
const packages = new WeakMap();
export class GpuVmError extends Error {
  constructor(code, message) { super(message); this.name = 'GpuVmError'; this.code = code; }
}
export function vmEnsure(condition, code, message) { if (!condition) throw new GpuVmError(code, message); }
export function vmRecord(value, fields, name) {
  vmEnsure(value && [Object.prototype, null].includes(Object.getPrototypeOf(value)), 'VM_INPUT', `${name}: plain record required`);
  const descriptors = Object.getOwnPropertyDescriptors(value);
  vmEnsure(Reflect.ownKeys(descriptors).length === fields.length, 'VM_INPUT', `${name}: exact fields required`);
  const copy = Object.create(null);
  for (const field of fields) {
    const descriptor = descriptors[field];
    vmEnsure(descriptor && Object.hasOwn(descriptor, 'value'), 'VM_INPUT', `${name}.${field}: data property required`);
    copy[field] = descriptor.value;
  }
  return copy;
}
export function vmArray(value, maximum, name) {
  vmEnsure(Array.isArray(value) && Object.getPrototypeOf(value) === Array.prototype, 'VM_INPUT', `${name}: array required`);
  const length = Object.getOwnPropertyDescriptor(value, 'length').value;
  vmEnsure(length <= maximum, 'VM_QUOTA', `${name}: count exceeds budget`);
  const result = [];
  for (let i = 0; i < length; i++) {
    const descriptor = Object.getOwnPropertyDescriptor(value, String(i));
    vmEnsure(descriptor && Object.hasOwn(descriptor, 'value'), 'VM_INPUT', `${name}: dense data elements required`);
    result.push(descriptor.value);
  }
  return result;
}
function unhex(value, maximum) {
  vmEnsure(typeof value === 'string' && value.length <= maximum * 2 && value.length % 2 === 0 && /^[a-f0-9]*$/.test(value), 'VM_PACKAGE', 'Invalid image hex');
  return Uint8Array.from(value.match(/../g) ?? [], word => Number.parseInt(word, 16));
}
async function sha256(value) {
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', value)), value => value.toString(16).padStart(2, '0')).join('');
}
export const VM_REQUIRED_LIMITS = freeze({maxComputeWorkgroupSizeX:1,maxComputeInvocationsPerWorkgroup:1,
  maxStorageBuffersPerShaderStage:5,maxUniformBuffersPerShaderStage:1,maxUniformBufferBindingSize:80,maxBindingsPerBindGroup:6});
function validate(packageData) {
  vmRecord(packageData, ['schemaVersion','kind','formatVersion','profileId','schemaSha256','programSha256','imageHex','codeSha256','code','dispatchForm','reflection','verified','pcFacts','limits'], 'package');
  vmEnsure(packageData.schemaVersion === 1 && packageData.kind === 'khan-common32-gpu-vm' &&
    packageData.formatVersion === GPU_SCHEMA.formatVersion && packageData.profileId === GPU_SCHEMA.profileId &&
    packageData.schemaSha256 === GPU_SCHEMA.schemaSha256 && ['switch','select-chain'].includes(packageData.dispatchForm), 'VM_VERSION', 'Unsupported exact VM schema/profile/version');
  const reflection = packageData.reflection;
  const expected = {abiVersion:'common32-gpu-v1',entryPoint:'khan_vm',workgroupSize:[1,1,1],dispatch:'exact-lanes-1d',
    programUsage:128,programInitialization:'mappedAtCreation',bindingUsages:[128,136,140,140,140,72],
    bindingAccess:['read','read','read_write','read_write','read_write','uniform'],
    bindingRoles:['immutable-program','guest-read-only','guest-lane-partitioned','guest-atomic-only','private-control','private-launch'],
    laneSpeculationScratch:'one-word-per-lane-after-logical-guest',
    controlLaneWords:GPU_SCHEMA.layout.control_lane_bytes/4,launchWords:GPU_SCHEMA.layout.launch_bytes/4,wordBytes:4,
    requiredLimits:VM_REQUIRED_LIMITS,continuationAuthority:'single-use-host-capability-and-exact-snapshot',
    outputValidity:'all-lanes-halted-no-fault-queue-and-error-scopes-complete',fuel:'u32-uniform-min-fuel-quantum-including-padding',collectives:false};
  vmRecord(reflection, Object.keys(expected), 'reflection');
  for (const key of Object.keys(expected)) vmEnsure(JSON.stringify(reflection[key]) === JSON.stringify(expected[key]) ||
    key === 'requiredLimits' && Object.keys(VM_REQUIRED_LIMITS).every(name => reflection[key][name] === VM_REQUIRED_LIMITS[name]) && Object.keys(reflection[key]).length === Object.keys(VM_REQUIRED_LIMITS).length,
    'VM_ABI', `VM reflection mismatch: ${key}`);
  const view = packageData.verified;
  vmRecord(view, ['image_hex','digest','schema_digest','entry','output','stack_limit','register_types','instructions','constants','regions'], 'verified');
  vmEnsure(view.image_hex === packageData.imageHex && view.digest === packageData.programSha256 && view.schema_digest === GPU_SCHEMA.schemaSha256,
    'VM_IDENTITY', 'Verifier view and immutable image differ');
  const bounds = GPU_SCHEMA.limits;
  vmEnsure(view.instructions.length > 0 && view.instructions.length <= bounds.instructions && view.register_types.length <= bounds.registers &&
    view.constants.length <= bounds.constants && view.regions.length <= bounds.regions && packageData.pcFacts.length === view.instructions.length,
    'VM_PACKAGE', 'Verifier fact dimensions exceed canonical bounds');
  for (const word of view.instructions) {
    vmEnsure(word.length === 4, 'VM_PACKAGE', 'Instruction word width'); word.forEach(value => uint(value, 'instruction'));
    const row = GPU_SCHEMA.instructions.find(row => row.opcode === word[0]);
    vmEnsure(row?.gpu_legal && row.implemented && row.flow !== 'forbidden', 'VM_OPCODE', 'Schema rejects opcode');
  }
  const expectedLimits = {lanes:bounds.lanes,guestWords:bounds.guest_words,quantum:packageData.limits.quantum,dispatchWork:bounds.dispatch_work,sessionWork:bounds.session_work};
  vmRecord(packageData.limits, Object.keys(expectedLimits), 'limits');
  for (const key of Object.keys(expectedLimits)) vmEnsure(packageData.limits[key] === expectedLimits[key], 'VM_QUOTA', 'Canonical limits differ');
  vmEnsure(uint(packageData.limits.quantum, 'quantum') > 0 && packageData.limits.quantum <= bounds.quantum, 'VM_QUOTA', 'Quantum outside canonical bounds');
}
/** The SHA pin must come from the trusted producer, not from the received package itself. */
export async function loadGpuVmPackage(packageBytes, {sha256: trustedSha256} = {}) {
  const owned = bytes(packageBytes, 2_097_152, 'GPU VM package'); digest(trustedSha256, 'trusted GPU VM package');
  vmEnsure(await sha256(owned) === trustedSha256, 'VM_DIGEST', 'Trusted producer package digest mismatch');
  let value;
  try { value = JSON.parse(new TextDecoder('utf-8', {fatal:true}).decode(owned)); }
  catch { throw new GpuVmError('VM_PACKAGE', 'GPU VM package requires valid UTF-8 JSON'); }
  validate(value);
  const image = unhex(value.imageHex, GPU_SCHEMA.limits.image_bytes);
  digest(value.programSha256, 'program'); digest(value.codeSha256, 'WGSL');
  vmEnsure(await sha256(image) === value.programSha256 && await sha256(new TextEncoder().encode(value.code)) === value.codeSha256,
    'VM_IDENTITY', 'Exact image/WGSL identities differ');
  const words = Array.from({length:image.length/4}, (_, i) => new DataView(image.buffer).getUint32(i*4, true));
  const data = freeze({...value, imageWords:words, sha256:trustedSha256});
  const handle = Object.freeze({kind:'KhanGpuVmPackage', snapshot:() => Object.freeze({sha256:trustedSha256,programSha256:value.programSha256,dispatchForm:value.dispatchForm})});
  packages.set(handle, data); return handle;
}
/** Fixed production host seam. Returned data are recursively immutable, with no GPU handles. */
export function gpuVmPackageData(handle) {
  vmEnsure(packages.has(handle), 'VM_PACKAGE', 'Unknown trusted compiler VM package'); return packages.get(handle);
}
