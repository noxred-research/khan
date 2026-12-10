/** Closed experimental collective target package, separate from elementwise/source authority. */
import {COLLECTIVE_WGSL} from './shaders/collective-u32-w64.mjs';
import {bytes} from '../vm/web/contract.mjs';
const packages = new WeakMap();
const PROFILE = 'modulo-add-u32-w64-0';
export class CollectivePackageError extends Error {
  constructor(code, message, cause) {super(message, cause === undefined ? undefined : {cause}); this.name = 'CollectivePackageError'; this.code = code;}
}
function ensure(condition, message, code = 'COLLECTIVE_SCHEMA') {if (!condition) throw new CollectivePackageError(code, message);}
function freeze(value) {if (value && typeof value === 'object') {Object.values(value).forEach(freeze); Object.freeze(value);} return value;}
function reflectionFor(logicalLength) {
  return {
    schemaVersion: 1, kind: 'khan-wgsl-collective', profile: PROFILE,
    entryPoint: 'khan_collective_u32_w64', logicalLength, workgroupSize: [64, 1, 1], passes: 1, scratchBytes: 512,
    bindings: ['input-u32-read', 'mask-u32-read', 'aggregate-u32-read-write', 'aggregate-valid-u32-read-write', 'private-uniform-16', 'private-atomic-fault-4'],
    requiredLimits: {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxComputeWorkgroupStorageSize: 512, maxStorageBuffersPerShaderStage: 5, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 6},
    faultProtocol: {kind: 'collective-fault-min-site-0', binding: 5, initialValue: 4294967295, pass: 0, site: 0, class: 'NonCanonicalMask', key: 'logical-index', keyCount: logicalLength, completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    numericContract: 'u32-modulo-2^32-fixed-adjacent-tree', aliasPolicy: 'all-bindings-disjoint', zeroLength: 'validate-no-dispatch-no-allocation',
  };
}

/** Digest must come from the trusted compiler artifact, not from untrusted package metadata. */
export async function loadCollectivePackage(input, {sha256} = {}) {
  let owned;
  try {owned = bytes(input, 16384, 'collective package');}
  catch (cause) {throw new CollectivePackageError('COLLECTIVE_SCHEMA', 'invalid collective package bytes or byte budget', cause);}
  ensure(owned.byteLength > 0, 'empty collective package');
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted package digest is required', 'COLLECTIVE_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, 'collective package digest mismatch', 'COLLECTIVE_DIGEST');
  let text, parsed;
  try {text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(owned); parsed = JSON.parse(text);}
  catch (cause) {throw new CollectivePackageError('COLLECTIVE_SCHEMA', 'invalid collective package UTF-8/JSON', cause);}
  const length = parsed?.reflection?.logicalLength;
  ensure(Number.isSafeInteger(length) && length >= 0 && length <= 64, 'collective logical extent exceeds profile');
  const reflection = reflectionFor(length);
  // Canonical compiler bytes also reject duplicate JSON keys, alternate encodings and trailing records.
  ensure(text === JSON.stringify({schemaVersion: 1, kind: 'khan-collective-package', reflection, wgsl: COLLECTIVE_WGSL}) + '\n', 'collective shader, profile, reflection, roles, limits or canonical encoding mismatch');
  const snapshot = Object.freeze({profile: PROFILE, sha256, logicalLength: length, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanCollectivePackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code: COLLECTIVE_WGSL, reflection: freeze(reflection), sha256}));
  return handle;
}

/** Fixed runtime integration, never accepts caller reflection or a structural handle lookalike. */
export function collectivePackageData(handle) {
  ensure(packages.has(handle), 'unknown or unverified collective package', 'COLLECTIVE_PACKAGE');
  return packages.get(handle);
}
