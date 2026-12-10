/**
 * WebGPU default limits and the limit profile of an artifact (P010-T03, Proposed).
 *
 * A device that is requested without `requiredLimits` has exactly the specification's default limits, not the adapter's
 * maximum. An artifact whose reflected `requiredLimits` stay at or below those defaults is `default-profile`: it needs no
 * limit request at all and must compile on a default-limits device. Anything above is `raised`, and the runtime requests
 * exactly that artifact's numbers (never the adapter maximum) and re-checks the granted `device.limits` afterwards.
 */
export const DEFAULT_LIMITS = Object.freeze({
  maxTextureDimension1D: 8192, maxTextureDimension2D: 8192, maxTextureDimension3D: 2048, maxTextureArrayLayers: 256,
  maxBindGroups: 4, maxBindGroupsPlusVertexBuffers: 24, maxBindingsPerBindGroup: 1000,
  maxDynamicUniformBuffersPerPipelineLayout: 8, maxDynamicStorageBuffersPerPipelineLayout: 4,
  maxSampledTexturesPerShaderStage: 16, maxSamplersPerShaderStage: 16, maxStorageBuffersPerShaderStage: 8, maxStorageTexturesPerShaderStage: 4,
  maxUniformBuffersPerShaderStage: 12, maxUniformBufferBindingSize: 65536, maxStorageBufferBindingSize: 134217728,
  minUniformBufferOffsetAlignment: 256, minStorageBufferOffsetAlignment: 256, maxBufferSize: 268435456,
  maxComputeWorkgroupStorageSize: 16384, maxComputeInvocationsPerWorkgroup: 256,
  maxComputeWorkgroupSizeX: 256, maxComputeWorkgroupSizeY: 256, maxComputeWorkgroupSizeZ: 64, maxComputeWorkgroupsPerDimension: 65535,
});
/** The compute limits whose granted value of zero makes every compute pipeline unusable. */
export const COMPUTE_LIMITS = Object.freeze(['maxComputeWorkgroupSizeX', 'maxComputeWorkgroupSizeY', 'maxComputeWorkgroupSizeZ', 'maxComputeInvocationsPerWorkgroup', 'maxComputeWorkgroupsPerDimension', 'maxComputeWorkgroupStorageSize']);
/** Limits where a larger number is a weaker device (alignments are minimums the other way). */
const ALIGNMENT = new Set(['minUniformBufferOffsetAlignment', 'minStorageBufferOffsetAlignment']);

/** Names in `required` that exceed the default limits. Unknown limit names are reported too, never ignored. */
export function exceedsDefaults(required) {
  const names = [];
  for (const [name, value] of Object.entries(required ?? {})) {
    if (!Object.hasOwn(DEFAULT_LIMITS, name) || !Number.isFinite(value)) names.push(name);
    else if (ALIGNMENT.has(name) ? value < DEFAULT_LIMITS[name] : value > DEFAULT_LIMITS[name]) names.push(name);
  }
  return names.sort();
}
export const limitProfile = required => exceedsDefaults(required).length === 0 ? 'default' : 'raised';

/**
 * Zero-valued compute limits, in a granted device or an adapter, refuse the `gpu-required` path with a stable reason before
 * any pipeline is created. Returns the offending limit names (empty when the compute limits are usable).
 */
export function zeroComputeLimits(limits) {
  return COMPUTE_LIMITS.filter(name => !Number.isFinite(limits?.[name]) || limits[name] <= 0);
}
