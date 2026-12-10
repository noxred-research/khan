/** Fixed 8x8 finite-f32 transpose through integer storage bits. */
export const TRANSPOSE_F32_W8 = String.raw`struct Words { data: array<u32>, }
struct Fault { key: atomic<u32>, }
struct Params { rows: u32, columns: u32, padding0: u32, padding1: u32, }
@group(0) @binding(0) var<storage, read> src: Words;
@group(0) @binding(1) var<storage, read_write> dst: Words;
@group(0) @binding(2) var<storage, read_write> faults: Fault;
@group(0) @binding(3) var<uniform> params: Params;
var<workgroup> tile_bits: array<u32, 72>;
var<workgroup> tile_valid: array<u32, 64>;

@compute @workgroup_size(8, 8, 1)
fn khan_transpose(@builtin(workgroup_id) group: vec3<u32>,
                  @builtin(local_invocation_id) local: vec3<u32>) {
  let source_x = group.x * 8u + local.x;
  let source_y = group.y * 8u + local.y;
  var bits = 0u;
  var valid = 0u;
  if (source_y < params.rows && source_x < params.columns) {
    let source_index = source_y * params.columns + source_x;
    let loaded = src.data[source_index];
    if ((loaded & 0x7f800000u) == 0x7f800000u) {
      atomicMin(&faults.key, source_index);
    } else {
      bits = loaded;
      valid = 1u;
    }
  }
  tile_bits[local.y * 9u + local.x] = bits;
  tile_valid[local.y * 8u + local.x] = valid;
  workgroupBarrier();
  let output_x = group.y * 8u + local.x;
  let output_y = group.x * 8u + local.y;
  if (tile_valid[local.x * 8u + local.y] != 0u) {
    dst.data[output_y * params.rows + output_x] = tile_bits[local.x * 9u + local.y];
  }
}
`;
