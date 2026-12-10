// Experimental Khan elementwise-wgsl-0; no browser qualification implied.
struct Params {
  @align(16) length: u32,
  p0: f32,
}
@group(0) @binding(0) var<storage, read> b0: array<f32>;
@group(0) @binding(1) var<storage, read_write> b1: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage, read_write> fault: atomic<u32>;
@compute @workgroup_size(64, 1, 1)
fn khan_kernel_73617870795f72656c75(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i >= params.length) { return; }
  if (i >= arrayLength(&b0) || i >= arrayLength(&b1)) {
    _ = atomicMin(&fault, i);
    return;
  }
  let v0: u32 = i;
  let v1: f32 = bitcast<f32>(0x00000000u);
  let v2: f32 = params.p0;
  let v3: u32 = i;
  let v4: f32 = b0[v3];
  let v5: f32 = v2 * v4;
  let v6: u32 = i;
  let v7: f32 = b1[v6];
  let v8: f32 = v5 + v7;
  let v9: f32 = bitcast<f32>(0x00000000u);
  let v10: bool = v8 > v9;
  let v11: f32 = select(v1, v8, v10);
  b1[v0] = v11;
}
// khan.abi {"schemaVersion":1,"kind":"khan-wgsl-abi","reflection":{"buildId":"private-fnv64-fd807128b62d943f","schemaVersion":1,"kind":"khan-wgsl-kernel","abiVersion":"elementwise-wgsl-0","packingSchema":"gpu-scalars-le-0","entryPoint":"khan_kernel_73617870795f72656c75","workgroupSize":[64,1,1],"dispatchContract":{"dimensions":1,"workgroupsY":1,"workgroupsZ":1,"workgroupsX":"ceil(logicalLength/workgroupSizeX)","mandatory":true},"parameterBytes":16,"parameters":[{"name":"a","type":"f32","wireType":"f32","offset":4}],"bindings":[{"group":0,"binding":0,"name":"x","role":"storage","access":"read","elementType":"f32","elementBytes":4,"usage":140,"initialized":true},{"group":0,"binding":1,"name":"y","role":"storage","access":"read_write","elementType":"f32","elementBytes":4,"usage":140,"initialized":true},{"group":0,"binding":2,"name":"params","role":"uniform","access":"read","elementType":"Params","elementBytes":16,"usage":72,"initialized":true},{"group":0,"binding":3,"name":"fault","role":"fault","access":"read_write","elementType":"atomic<u32>","elementBytes":4,"usage":140,"initialized":true}],"requiredFeatures":[],"requiredLimits":{"maxComputeWorkgroupSizeX":64,"maxComputeInvocationsPerWorkgroup":64,"maxStorageBuffersPerShaderStage":3,"maxUniformBuffersPerShaderStage":1,"maxUniformBufferBindingSize":16,"maxBindingsPerBindGroup":4},"aliasPolicy":"disjoint-storage-bindings","numericContract":{"floatMode":"portable-finite-f32","requiresFloatDomain":true,"finiteDomain":["inputs","intermediates","outputs"],"domainProof":"not-proved","shaderFaultCoverage":"bounds-only","comparison":"algorithm-declared-tolerance","signedZero":"numeric-equivalence","integerMode":"explicit-wrapping"},"faultProtocol":{"kind":"bounds-min-lane-v0","binding":3,"initialValue":4294967295,"faultCode":"R005","completion":"queue-and-fault-readback","failedOutputs":"invalid"},"zeroLength":"host-no-dispatch-no-allocation" }}
