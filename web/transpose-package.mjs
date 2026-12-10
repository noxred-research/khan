/** Closed bit-preserving finite-f32 transpose package, separate from every other GPU family. */
import {TRANSPOSE_F32_W8} from './shaders/transpose-f32-w8.mjs';
import {bytes} from '../vm/web/contract.mjs';
const packages = new WeakMap();
const PROFILE = 'transpose-f32-bits-w8-0';
export class TransposePackageError extends Error {
  constructor(code, message, cause) {super(message, cause === undefined ? undefined : {cause}); this.name = 'TransposePackageError'; this.code = code;}
}
function ensure(condition, message, code = 'TRANSPOSE_SCHEMA') {if (!condition) throw new TransposePackageError(code, message);}
function freeze(value) {if (value && typeof value === 'object') {Object.values(value).forEach(freeze); Object.freeze(value);} return value;}
function reflectionFor(rows, columns) {
  const logicalLength = rows * columns;
  const dispatch = logicalLength ? [Math.ceil(columns / 8), Math.ceil(rows / 8), 1] : [0, 0, 0];
  const privatePeakBytes = logicalLength ? logicalLength * 4 + 24 : 0;
  return {
    profile: PROFILE, elementType: 'f32', shape: [rows, columns], outputShape: [columns, rows], logicalLength,
    entryPoint: 'khan_transpose', workgroupSize: [8, 8, 1], dispatch, sharedBytes: 544,
    bindings: [{binding: 0, role: 'input', access: 'read'}, {binding: 1, role: 'output', access: 'read_write'}, {binding: 2, role: 'fault', access: 'read_write'}, {binding: 3, role: 'params', access: 'uniform'}],
    uniformWords: [rows, columns, 0, 0],
    fault: {kind: 'collective-fault-min-site-0', initialValue: 4294967295, sites: [{id: 0, phase: 'transpose_input', kind: 'non-finite'}], keyCount: logicalLength, decoder: 'key=logical-source-index', completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    physicalWork: dispatch[0] * dispatch[1] * 64, privatePeakBytes, privateResources: logicalLength ? 4 : 0,
    totalPhysicalBytes: logicalLength * 8 + privatePeakBytes,
    requiredLimits: {maxComputeWorkgroupSizeX: 8, maxComputeWorkgroupSizeY: 8, maxComputeWorkgroupSizeZ: 1, maxComputeInvocationsPerWorkgroup: 64, maxComputeWorkgroupStorageSize: 544, maxStorageBuffersPerShaderStage: 3, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 4, maxBufferSize: Math.max(16, logicalLength * 4), maxStorageBufferBindingSize: Math.max(4, logicalLength * 4), maxComputeWorkgroupsPerDimension: Math.max(1, dispatch[0], dispatch[1])},
  };
}
/** The external digest must pin the actual trusted compiler artifact, not caller metadata. */
export async function loadTransposePackage(input, {sha256} = {}) {
  let owned;
  try {owned = bytes(input, 16384, 'transpose package');}
  catch (cause) {throw new TransposePackageError('TRANSPOSE_SCHEMA', 'invalid transpose package bytes or byte budget', cause);}
  ensure(owned.byteLength > 0, 'empty transpose package');
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted package digest is required', 'TRANSPOSE_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, 'transpose package digest mismatch', 'TRANSPOSE_DIGEST');
  let text, parsed;
  try {text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(owned); parsed = JSON.parse(text);}
  catch (cause) {throw new TransposePackageError('TRANSPOSE_SCHEMA', 'invalid transpose package UTF-8/JSON', cause);}
  const shape = parsed?.reflection?.shape;
  ensure(Array.isArray(shape) && shape.length === 2 && shape.every(value => Number.isSafeInteger(value) && value >= 0 && value <= 524280), 'transpose dimensions exceed profile');
  const reflection = reflectionFor(shape[0], shape[1]);
  ensure(reflection.logicalLength <= 1048576 && reflection.physicalWork <= 16777216 && reflection.privatePeakBytes <= 134217728 && reflection.totalPhysicalBytes <= 134217728 && reflection.logicalLength * 4 <= 67108864, 'transpose work or memory exceeds profile');
  // Exact canonical bytes reject duplicate/unknown fields, BOMs, alternate code and encodings.
  ensure(text === JSON.stringify({schemaVersion: 1, kind: 'khan-transpose-package', reflection, wgsl: TRANSPOSE_F32_W8}) + '\n', 'transpose shader, profile, reflection, interface or canonical encoding mismatch');
  const snapshot = freeze({profile: PROFILE, sha256, shape: [...reflection.shape], outputShape: [...reflection.outputShape], logicalLength: reflection.logicalLength, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanTransposePackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code: TRANSPOSE_F32_W8, reflection: freeze(reflection), sha256}));
  return handle;
}
/** Fixed internal runtime seam. Structural lookalikes and caller reflection have no authority. */
export function transposePackageData(handle) {
  ensure(packages.has(handle), 'unknown or unverified transpose package', 'TRANSPOSE_PACKAGE');
  return packages.get(handle);
}
