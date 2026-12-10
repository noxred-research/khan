/** Closed whole-tensor u32 histogram target (`tensor.histogram`); never a source, elementwise or collective package. */
import {HISTOGRAM_WGSL} from './shaders/histogram-u32-w64.mjs';
import {bytes, freeze} from '../vm/web/contract.mjs';

const packages = new WeakMap();
export const HISTOGRAM_PROFILE = 'histogram-u32-w64-0';
export const HISTOGRAM_MAX_EXTENT = 1048576;
const MAX_PACKAGE_BYTES = 16384;
export class HistogramPackageError extends Error {
  constructor(code, message, cause) {super(message, cause === undefined ? undefined : {cause}); this.name = 'HistogramPackageError'; this.code = code;}
}
function ensure(condition, message, code = 'HISTOGRAM_SCHEMA') {if (!condition) throw new HistogramPackageError(code, message);}

/** Rebuild the one admitted reflection; no caller-provided reflection grants authority. Key order is the Rust emitter's. */
export function histogramReflection(logicalLength, binCount) {
  return {
    schemaVersion: 1, kind: 'khan-wgsl-histogram', profile: HISTOGRAM_PROFILE, entryPoint: 'khan_histogram_u32_w64',
    logicalLength, binCount, workgroupSize: [64, 1, 1], dispatch: {groupsX: Math.ceil(logicalLength / 64)},
    bindings: ['indices-u32-read', 'counts-u32-atomic-read-write', 'private-uniform-16', 'private-atomic-fault-4'],
    requiredLimits: {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxStorageBuffersPerShaderStage: 3, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 4},
    faultProtocol: {kind: 'histogram-min-index-0', binding: 3, initialValue: 4294967295, class: 'BinOutOfRange', key: 'logical-index', keyCount: logicalLength, completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    zeroFill: 'device-clear-before-count', numericContract: 'u32-count-exact-below-2^32', aliasPolicy: 'all-bindings-disjoint', zeroLength: 'clear-only-when-bins-nonzero-else-no-dispatch',
  };
}

/** Canonical package bytes, exactly as the compiler writes them. */
export function histogramPackageText(logicalLength, binCount) {
  return JSON.stringify({schemaVersion: 1, kind: 'khan-histogram-package', reflection: histogramReflection(logicalLength, binCount), wgsl: HISTOGRAM_WGSL}) + '\n';
}

/** Digest must come from the trusted compiler artifact, not from untrusted package metadata. */
export async function loadHistogramPackage(input, {sha256} = {}) {
  let owned;
  try {owned = bytes(input, MAX_PACKAGE_BYTES, 'histogram package');}
  catch (cause) {throw new HistogramPackageError('HISTOGRAM_SCHEMA', 'invalid histogram package bytes or byte budget', cause);}
  ensure(owned.byteLength > 0, 'empty histogram package');
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted package digest is required', 'HISTOGRAM_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, 'histogram package digest mismatch', 'HISTOGRAM_DIGEST');
  let text, parsed;
  try {text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(owned); parsed = JSON.parse(text);}
  catch (cause) {throw new HistogramPackageError('HISTOGRAM_SCHEMA', 'invalid histogram package UTF-8/JSON', cause);}
  const length = parsed?.reflection?.logicalLength, bins = parsed?.reflection?.binCount;
  ensure(Number.isSafeInteger(length) && length >= 0 && length <= HISTOGRAM_MAX_EXTENT && Number.isSafeInteger(bins) && bins >= 0 && bins <= HISTOGRAM_MAX_EXTENT, 'histogram extent exceeds profile');
  // Canonical bytes also reject duplicate JSON keys, alternate encodings and trailing records.
  ensure(text === histogramPackageText(length, bins), 'histogram shader, profile, reflection, roles, limits or canonical encoding mismatch');
  const reflection = histogramReflection(length, bins);
  const snapshot = Object.freeze({profile: HISTOGRAM_PROFILE, sha256, logicalLength: length, binCount: bins, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanHistogramPackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code: HISTOGRAM_WGSL, reflection: freeze(reflection), sha256}));
  return handle;
}

/** Fixed runtime integration, never accepts caller reflection or a structural handle lookalike. */
export function histogramPackageData(handle) {
  ensure(packages.has(handle), 'unknown or unverified histogram package', 'HISTOGRAM_PACKAGE');
  return packages.get(handle);
}
