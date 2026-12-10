/** Fixed W64 tensor DAG kernels. Rust embeds these exact raw literals. */
const reduce = String.raw`// khan.collective tensor-modulo-add-u32-w64-dag-0 reduce
struct Params { length: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<storage, read> input_values: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_values: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;
var<workgroup> values: array<u32, 64>;
@compute @workgroup_size(64, 1, 1)
fn khan_dag_reduce(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) group: vec3<u32>) {
  let index = group.x * 64u + lane;
  var value = 0u;
  if (index < params.length) { value = input_values[index]; }
  values[lane] = value;
  workgroupBarrier();
  var stride = 1u;
  loop {
    if (stride >= 64u) { break; }
    let left = lane * (stride * 2u);
    if (left < 64u) { values[left] = values[left] + values[left + stride]; }
    workgroupBarrier();
    stride = stride * 2u;
  }
  if (lane == 0u) { output_values[group.x] = values[0]; }
}
`;
const scan = String.raw`// khan.collective tensor-modulo-add-u32-w64-dag-0 scan
struct Params { length: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<storage, read> input_values: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_values: array<u32>;
@group(0) @binding(2) var<storage, read_write> totals: array<u32>;
@group(0) @binding(3) var<uniform> params: Params;
var<workgroup> values: array<u32, 64>;
@compute @workgroup_size(64, 1, 1)
fn khan_dag_scan(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) group: vec3<u32>) {
  let index = group.x * 64u + lane;
  var value = 0u;
  if (index < params.length) { value = input_values[index]; }
  values[lane] = value;
  workgroupBarrier();
  var stride = 1u;
  loop {
    if (stride >= 64u) { break; }
    let right = (lane + 1u) * (stride * 2u) - 1u;
    if (right < 64u) { values[right] = values[right - stride] + values[right]; }
    workgroupBarrier();
    stride = stride * 2u;
  }
  if (lane == 0u) {
    totals[group.x] = values[63];
    values[63] = 0u;
  }
  workgroupBarrier();
  stride = 32u;
  loop {
    let right = (lane + 1u) * (stride * 2u) - 1u;
    if (right < 64u) {
      let left_total = values[right - stride];
      let parent_prefix = values[right];
      values[right - stride] = parent_prefix;
      values[right] = parent_prefix + left_total;
    }
    workgroupBarrier();
    if (stride == 1u) { break; }
    stride = stride / 2u;
  }
  if (index < params.length) { output_values[index] = values[lane]; }
}
`;
const scanTop = String.raw`// khan.collective tensor-modulo-add-u32-w64-dag-0 scanTop
struct Params { length: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<storage, read> input_values: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_values: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;
var<workgroup> values: array<u32, 64>;
@compute @workgroup_size(64, 1, 1)
fn khan_dag_scan_top(@builtin(local_invocation_index) lane: u32) {
  var value = 0u;
  if (lane < params.length) { value = input_values[lane]; }
  values[lane] = value;
  workgroupBarrier();
  var stride = 1u;
  loop {
    if (stride >= 64u) { break; }
    let right = (lane + 1u) * (stride * 2u) - 1u;
    if (right < 64u) { values[right] = values[right - stride] + values[right]; }
    workgroupBarrier();
    stride = stride * 2u;
  }
  if (lane == 0u) { values[63] = 0u; }
  workgroupBarrier();
  stride = 32u;
  loop {
    let right = (lane + 1u) * (stride * 2u) - 1u;
    if (right < 64u) {
      let left_total = values[right - stride];
      let parent_prefix = values[right];
      values[right - stride] = parent_prefix;
      values[right] = parent_prefix + left_total;
    }
    workgroupBarrier();
    if (stride == 1u) { break; }
    stride = stride / 2u;
  }
  if (lane < params.length) { output_values[lane] = values[lane]; }
}
`;
const offset = String.raw`// khan.collective tensor-modulo-add-u32-w64-dag-0 offset
struct Params { length: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<storage, read> offsets: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_values: array<u32>;
@group(0) @binding(2) var<uniform> params: Params;
@compute @workgroup_size(64, 1, 1)
fn khan_dag_offset(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) group: vec3<u32>) {
  let index = group.x * 64u + lane;
  if (index < params.length) { output_values[index] = offsets[group.x] + output_values[index]; }
}
`;
const fill = String.raw`// khan.collective tensor-modulo-add-u32-w64-dag-0 fill
@group(0) @binding(0) var<storage, read_write> output_values: array<u32>;
@compute @workgroup_size(64, 1, 1)
fn khan_dag_fill(@builtin(local_invocation_index) lane: u32) {
  if (lane == 0u) { output_values[0] = 0u; }
}
`;
export const COLLECTIVE_DAG_SHADERS = Object.freeze({reduce, scan, scanTop, offset, fill});
