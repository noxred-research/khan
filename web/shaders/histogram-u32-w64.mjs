/** Fixed whole-tensor u32 histogram kernel (`tensor.histogram`). Rust embeds this exact raw literal. */
export const HISTOGRAM_WGSL = String.raw`// khan.histogram histogram-u32-w64-0
struct Params { length: u32, bins: u32, pad0: u32, pad1: u32 }
@group(0) @binding(0) var<storage, read> indices: array<u32>;
@group(0) @binding(1) var<storage, read_write> counts: array<atomic<u32>>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage, read_write> fault: atomic<u32>;
@compute @workgroup_size(64, 1, 1)
fn khan_histogram_u32_w64(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i >= params.length) { return; }
  let bin = indices[i];
  if (bin >= params.bins || bin >= arrayLength(&counts)) {
    atomicMin(&fault, i);
    return;
  }
  atomicAdd(&counts[bin], 1u);
}
`;
