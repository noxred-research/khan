/** Fixed single-workgroup target source. Rust embeds this same literal at compile time. */
export const COLLECTIVE_WGSL = String.raw`// khan.collective modulo-add-u32-w64-0
struct Params { length: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<storage, read> input_values: array<u32>;
@group(0) @binding(1) var<storage, read> input_valid: array<u32>;
@group(0) @binding(2) var<storage, read_write> output_values: array<u32>;
@group(0) @binding(3) var<storage, read_write> output_valid: array<u32>;
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read_write> fault: atomic<u32>;
var<workgroup> values: array<u32, 64>;
var<workgroup> validity: array<u32, 64>;
@compute @workgroup_size(64, 1, 1)
fn khan_collective_u32_w64(@builtin(local_invocation_index) lane: u32) {
  var value = 0u;
  var valid = 0u;
  if (lane < params.length) {
    let mask = input_valid[lane];
    if (mask > 1u) {
      atomicMin(&fault, lane);
    } else if (mask == 1u) {
      value = input_values[lane];
      valid = 1u;
    }
  }
  values[lane] = value;
  validity[lane] = valid;
  workgroupBarrier();
  var stride = 1u;
  loop {
    if (stride >= 64u) { break; }
    let left = lane * (stride * 2u);
    if (left < 64u) {
      let right = left + stride;
      values[left] = values[left] + values[right];
      validity[left] = validity[left] | validity[right];
    }
    workgroupBarrier();
    stride = stride * 2u;
  }
  if (lane < params.length) {
    output_values[lane] = values[0];
    output_valid[lane] = validity[0];
  }
}
`;
