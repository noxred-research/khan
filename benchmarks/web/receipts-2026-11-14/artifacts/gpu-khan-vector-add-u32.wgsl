// Experimental Khan elementwise-wgsl-0; no browser qualification implied.
struct Params {
  @align(16) length: u32,
}
@group(0) @binding(0) var<storage, read> b0: array<u32>;
@group(0) @binding(1) var<storage, read> b1: array<u32>;
@group(0) @binding(2) var<storage, read_write> b2: array<u32>;
@group(0) @binding(3) var<uniform> params: Params;
@group(0) @binding(4) var<storage, read_write> fault: atomic<u32>;
@compute @workgroup_size(64, 1, 1)
fn khan_kernel_766563746f725f6164645f753332(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i >= params.length) { return; }
  if (i >= arrayLength(&b0) || i >= arrayLength(&b1) || i >= arrayLength(&b2)) {
    _ = atomicMin(&fault, i);
    return;
  }
  let v0: u32 = i;
  let v1: u32 = i;
  let v2: u32 = b0[v1];
  let v3: u32 = i;
  let v4: u32 = b1[v3];
  let v5: u32 = v2 + v4;
  b2[v0] = v5;
}
// khan.abi {"schemaVersion":1,"kind":"khan-wgsl-abi","reflection":{"buildId":"private-fnv64-917e250fdf9b45be","schemaVersion":1,"kind":"khan-wgsl-kernel","abiVersion":"elementwise-wgsl-0","packingSchema":"gpu-scalars-le-0","entryPoint":"khan_kernel_766563746f725f6164645f753332","workgroupSize":[64,1,1],"dispatchContract":{"dimensions":1,"workgroupsY":1,"workgroupsZ":1,"workgroupsX":"ceil(logicalLength/workgroupSizeX)","mandatory":true},"parameterBytes":16,"parameters":[],"bindings":[{"group":0,"binding":0,"name":"a","role":"storage","access":"read","elementType":"u32","elementBytes":4,"usage":140,"initialized":true},{"group":0,"binding":1,"name":"b","role":"storage","access":"read","elementType":"u32","elementBytes":4,"usage":140,"initialized":true},{"group":0,"binding":2,"name":"c","role":"storage","access":"read_write","elementType":"u32","elementBytes":4,"usage":140,"initialized":true},{"group":0,"binding":3,"name":"params","role":"uniform","access":"read","elementType":"Params","elementBytes":16,"usage":72,"initialized":true},{"group":0,"binding":4,"name":"fault","role":"fault","access":"read_write","elementType":"atomic<u32>","elementBytes":4,"usage":140,"initialized":true}],"requiredFeatures":[],"requiredLimits":{"maxComputeWorkgroupSizeX":64,"maxComputeInvocationsPerWorkgroup":64,"maxStorageBuffersPerShaderStage":4,"maxUniformBuffersPerShaderStage":1,"maxUniformBufferBindingSize":16,"maxBindingsPerBindGroup":5},"aliasPolicy":"disjoint-storage-bindings","numericContract":{"floatMode":"portable-finite-f32","requiresFloatDomain":false,"finiteDomain":["inputs","intermediates","outputs"],"domainProof":"not-proved","shaderFaultCoverage":"bounds-only","comparison":"algorithm-declared-tolerance","signedZero":"numeric-equivalence","integerMode":"explicit-wrapping"},"faultProtocol":{"kind":"bounds-min-lane-v0","binding":4,"initialValue":4294967295,"faultCode":"R005","completion":"queue-and-fault-readback","failedOutputs":"invalid"},"zeroLength":"host-no-dispatch-no-allocation" }}
