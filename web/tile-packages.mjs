/**
 * Closed WGSL packages for the checked tile matmul (+ReLU) and the row softmax (P010-T05). Both are the
 * browser form of the bit-exact NVPTX contracts in `docs/spec/gpu.md` ("P006-T01", "P004-T05 row softmax"):
 * fixed shaders, a reflection rebuilt here from the extents alone, and canonical package bytes that the Rust
 * emitters (`gpu_tile_wgsl`, `gpu_softmax_wgsl`) reproduce exactly. A digest from the trusted compiler artifact is
 * required; caller-provided reflection, shader text or a lookalike handle has no authority.
 */
import {TILE_MATMUL_F32_W64} from './shaders/tile-matmul-f32-w64.mjs';
import {SOFTMAX_F32_W256} from './shaders/softmax-f32-w256.mjs';
import {bytes} from '../vm/web/contract.mjs';

const packages = new WeakMap();
export const TILE_MATMUL_PROFILE = 'tile-matmul-f32-w64-0';
export const SOFTMAX_PROFILE = 'softmax-f32-w256-0';
/** Per-tensor element cap shared with the NVPTX targets, and the batch/extent limits of one dispatch. */
export const TILE_MAX_ELEMENTS = 1048576;
export const TILE_MAX_BATCH = 65535;
export const TILE_MAX_EXTENT = 524280;
export const SOFTMAX_MAX_ROWS_PER_GROUP_ROW = 65535;
const MAX_PACKAGE_BYTES = 32768;
export const TILE_MATMUL_NUMERIC = 'f32-separate-multiply-add-ascending-k-8-blocks-no-fma-zero-padded-ragged-tails-normal-or-zero-operands';
export const SOFTMAX_NUMERIC = 'exp-neg-approx-0-256-lane-ascending-sum-fixed-tree-ieee-quotient-normal-or-zero-operands';

export class TilePackageError extends Error {
  constructor(code, message, cause) {super(message, cause === undefined ? undefined : {cause}); this.name = 'TilePackageError'; this.code = code;}
}
function ensure(condition, message, code = 'TILE_SCHEMA') {if (!condition) throw new TilePackageError(code, message);}
function freeze(value) {if (value && typeof value === 'object') {Object.values(value).forEach(freeze); Object.freeze(value);} return value;}
const natural = value => Number.isSafeInteger(value) && value >= 0;

/** Rebuild the one admitted matmul reflection from `(batch, m, k, n, relu)`. Key order is the Rust emitter's. */
export function tileMatmulReflection(batch, m, k, n, relu) {
  const a = batch * m * k, b = batch * k * n, c = batch * m * n;
  const dispatch = c ? [Math.ceil(n / 8), Math.ceil(m / 8), batch] : [0, 0, 0];
  // K = 0 with a nonempty output binds one private 4-byte storage buffer in place of the (zero-length) A and B.
  const placeholder = c && !a ? 4 : 0;
  const privatePeakBytes = c ? c * 4 + 24 + placeholder : 0;
  return {
    profile: TILE_MATMUL_PROFILE, relu, shape: {batch, m, k, n}, elementType: 'f32', logicalLength: c,
    entryPoint: 'khan_tile_matmul', workgroupSize: [64, 1, 1], dispatch, sharedBytes: 512, barriersPerKBlock: 2,
    bindings: [{binding: 0, role: 'a', access: 'read'}, {binding: 1, role: 'b', access: 'read'}, {binding: 2, role: 'output', access: 'read_write'}, {binding: 3, role: 'fault', access: 'read_write'}, {binding: 4, role: 'params', access: 'uniform'}],
    uniformWords: [m, k, n, relu ? 1 : 0], extents: {a, b, c},
    fault: {kind: 'collective-fault-min-site-0', initialValue: 4294967295, sites: [{id: 0, phase: 'tile_input', kind: 'non-finite'}, {id: 1, phase: 'tile_accumulate', kind: 'non-finite'}], keyCount: c, decoder: 'key=first-consuming-output-index', completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    numericContract: TILE_MATMUL_NUMERIC,
    privatePeakBytes, privateResources: c ? 4 + (placeholder ? 1 : 0) : 0, placeholderBytes: placeholder, totalPhysicalBytes: (a + b + c) * 4 + privatePeakBytes,
    requiredLimits: {maxComputeWorkgroupSizeX: 64, maxComputeInvocationsPerWorkgroup: 64, maxComputeWorkgroupStorageSize: 512, maxStorageBuffersPerShaderStage: 4, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 5, maxBufferSize: Math.max(16, Math.max(a, b, c) * 4), maxStorageBufferBindingSize: Math.max(4, Math.max(a, b, c) * 4), maxComputeWorkgroupsPerDimension: Math.max(1, ...dispatch)},
  };
}
/** Rebuild the one admitted softmax reflection from `(rows, cols)`. */
export function softmaxReflection(rows, cols) {
  const c = rows * cols;
  const dispatch = c ? [Math.min(rows, SOFTMAX_MAX_ROWS_PER_GROUP_ROW), Math.ceil(rows / SOFTMAX_MAX_ROWS_PER_GROUP_ROW), 1] : [0, 0, 0];
  const privatePeakBytes = c ? c * 4 + 24 : 0;
  return {
    profile: SOFTMAX_PROFILE, shape: {rows, cols}, elementType: 'f32', logicalLength: c,
    entryPoint: 'khan_softmax', workgroupSize: [256, 1, 1], dispatch, sharedBytes: 1024, barriersPerRow: 19,
    bindings: [{binding: 0, role: 'input', access: 'read'}, {binding: 1, role: 'output', access: 'read_write'}, {binding: 2, role: 'fault', access: 'read_write'}, {binding: 3, role: 'params', access: 'uniform'}],
    uniformWords: [rows, cols, 0, 0],
    fault: {kind: 'collective-fault-min-site-0', initialValue: 4294967295, sites: [{id: 0, phase: 'softmax_input', kind: 'non-finite'}, {id: 1, phase: 'softmax_difference', kind: 'non-finite'}], keyCount: c, decoder: 'key=logical-element-index', completion: 'queue-then-fault-readback', failedOutputs: 'all-invalid'},
    numericContract: SOFTMAX_NUMERIC,
    privatePeakBytes, privateResources: c ? 4 : 0, totalPhysicalBytes: c * 8 + privatePeakBytes,
    requiredLimits: {maxComputeWorkgroupSizeX: 256, maxComputeInvocationsPerWorkgroup: 256, maxComputeWorkgroupStorageSize: 1024, maxStorageBuffersPerShaderStage: 3, maxUniformBuffersPerShaderStage: 1, maxUniformBufferBindingSize: 16, maxBindingsPerBindGroup: 4, maxBufferSize: Math.max(16, c * 4), maxStorageBufferBindingSize: Math.max(4, c * 4), maxComputeWorkgroupsPerDimension: Math.max(1, ...dispatch)},
  };
}
export const tileMatmulPackageText = (batch, m, k, n, relu) => JSON.stringify({schemaVersion: 1, kind: 'khan-tile-matmul-package', reflection: tileMatmulReflection(batch, m, k, n, relu), wgsl: TILE_MATMUL_F32_W64}) + '\n';
export const softmaxPackageText = (rows, cols) => JSON.stringify({schemaVersion: 1, kind: 'khan-softmax-package', reflection: softmaxReflection(rows, cols), wgsl: SOFTMAX_F32_W256}) + '\n';

async function open(input, sha256, family) {
  let owned;
  try {owned = bytes(input, MAX_PACKAGE_BYTES, `${family} package`);}
  catch (cause) {throw new TilePackageError('TILE_SCHEMA', `invalid ${family} package bytes or byte budget`, cause);}
  ensure(owned.byteLength > 0, `empty ${family} package`);
  ensure(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), 'explicit trusted package digest is required', 'TILE_DIGEST');
  const digest = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', owned)), b => b.toString(16).padStart(2, '0')).join('');
  ensure(digest === sha256, `${family} package digest mismatch`, 'TILE_DIGEST');
  try {const text = new TextDecoder('utf-8', {fatal: true, ignoreBOM: true}).decode(owned); return {text, parsed: JSON.parse(text)};}
  catch (cause) {throw new TilePackageError('TILE_SCHEMA', `invalid ${family} package UTF-8/JSON`, cause);}
}

/** Digest must come from the trusted compiler artifact; bytes must equal the canonical package for their extents. */
export async function loadTileMatmulPackage(input, {sha256} = {}) {
  const {text, parsed} = await open(input, sha256, 'tile matmul');
  const shape = parsed?.reflection?.shape, relu = parsed?.reflection?.relu;
  ensure(shape && typeof relu === 'boolean' && ['batch', 'm', 'k', 'n'].every(key => natural(shape[key])), 'tile matmul shape is malformed');
  const {batch, m, k, n} = shape;
  ensure(batch >= 1 && batch <= TILE_MAX_BATCH && m <= TILE_MAX_EXTENT && n <= TILE_MAX_EXTENT && k <= TILE_MAX_ELEMENTS, 'tile matmul extents exceed the profile');
  ensure(batch * m * k <= TILE_MAX_ELEMENTS && batch * k * n <= TILE_MAX_ELEMENTS && batch * m * n <= TILE_MAX_ELEMENTS, 'tile matmul tensor element count exceeds the profile cap');
  ensure(text === tileMatmulPackageText(batch, m, k, n, relu), 'tile matmul shader, profile, reflection, limits or canonical encoding mismatch');
  const reflection = tileMatmulReflection(batch, m, k, n, relu);
  const snapshot = freeze({profile: TILE_MATMUL_PROFILE, sha256, relu, shape: {...reflection.shape}, logicalLength: reflection.logicalLength, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanTileMatmulPackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code: TILE_MATMUL_F32_W64, reflection: freeze(reflection), sha256}));
  return handle;
}
export async function loadSoftmaxPackage(input, {sha256} = {}) {
  const {text, parsed} = await open(input, sha256, 'softmax');
  const shape = parsed?.reflection?.shape;
  ensure(shape && natural(shape.rows) && natural(shape.cols), 'softmax shape is malformed');
  const {rows, cols} = shape;
  ensure(rows * cols <= TILE_MAX_ELEMENTS, 'softmax tensor element count exceeds the profile cap');
  ensure(text === softmaxPackageText(rows, cols), 'softmax shader, profile, reflection, limits or canonical encoding mismatch');
  const reflection = softmaxReflection(rows, cols);
  const snapshot = freeze({profile: SOFTMAX_PROFILE, sha256, shape: {...reflection.shape}, logicalLength: reflection.logicalLength, entryPoint: reflection.entryPoint});
  const handle = Object.freeze({kind: 'KhanSoftmaxPackage', snapshot: () => snapshot});
  packages.set(handle, Object.freeze({code: SOFTMAX_F32_W256, reflection: freeze(reflection), sha256}));
  return handle;
}
/** Fixed internal runtime seam. Structural lookalikes and caller reflection have no authority. */
export function tilePackageData(handle, kind) {
  ensure(packages.has(handle) && handle.kind === kind, `unknown or unverified ${kind}`, 'TILE_PACKAGE');
  return packages.get(handle);
}
export const tileMatmulPackageData = handle => tilePackageData(handle, 'KhanTileMatmulPackage');
export const softmaxPackageData = handle => tilePackageData(handle, 'KhanSoftmaxPackage');
