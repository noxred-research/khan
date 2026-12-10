/** Fixed 8x8-tile f32 matmul (+optional ReLU), the WGSL form of the checked tile IR's default exact mode. */
export const TILE_MATMUL_F32_W64 = String.raw`// khan.tile-matmul tile-matmul-f32-w64-0
struct Words { data: array<u32>, }
struct Fault { key: atomic<u32>, }
struct Params { m: u32, k: u32, n: u32, relu: u32, }
@group(0) @binding(0) var<storage, read> a: Words;
@group(0) @binding(1) var<storage, read> b: Words;
@group(0) @binding(2) var<storage, read_write> c: Words;
@group(0) @binding(3) var<storage, read_write> faults: Fault;
@group(0) @binding(4) var<uniform> params: Params;
var<workgroup> tile_a: array<f32, 64>;
var<workgroup> tile_b: array<f32, 64>;

// The product passes through an integer OR with a uniform that is always zero for the admitted
// relu word (0 or 1), so no compiler can contract the multiply and the following add into a fused
// operation: every product and every sum is rounded separately, as the reference defines.
fn sep(x: f32) -> f32 {
  return bitcast<f32>(bitcast<u32>(x) | (params.relu >> 1u));
}
fn nonfinite(x: f32) -> bool {
  return (bitcast<u32>(x) & 0x7f800000u) == 0x7f800000u;
}

@compute @workgroup_size(64, 1, 1)
fn khan_tile_matmul(@builtin(workgroup_id) group: vec3<u32>,
                    @builtin(local_invocation_index) lid: u32) {
  let lx = lid & 7u;
  let ly = lid >> 3u;
  let row = group.y * 8u + ly;
  let col = group.x * 8u + lx;
  let z = group.z;
  let m = params.m;
  let k = params.k;
  let n = params.n;
  let kblocks = (k + 7u) / 8u;
  var acc = 0.0;
  for (var kb = 0u; kb < kblocks; kb = kb + 1u) {
    let kbase = kb * 8u;
    var a_bits = 0u;
    let a_col = kbase + lx;
    if (row < m && a_col < k) {
      let loaded = a.data[(z * m + row) * k + a_col];
      if ((loaded & 0x7f800000u) == 0x7f800000u) {
        atomicMin(&faults.key, (z * m + row) * n);
      } else {
        a_bits = loaded;
      }
    }
    tile_a[lid] = bitcast<f32>(a_bits);
    var b_bits = 0u;
    let b_row = kbase + ly;
    if (b_row < k && col < n) {
      let loaded = b.data[(z * k + b_row) * n + col];
      if ((loaded & 0x7f800000u) == 0x7f800000u) {
        atomicMin(&faults.key, z * m * n + col);
      } else {
        b_bits = loaded;
      }
    }
    tile_b[lid] = bitcast<f32>(b_bits);
    workgroupBarrier();
    var bad = false;
    for (var kk = 0u; kk < 8u; kk = kk + 1u) {
      let product = sep(tile_a[ly * 8u + kk] * tile_b[kk * 8u + lx]);
      let sum = sep(acc + product);
      bad = bad || nonfinite(product) || nonfinite(sum);
      acc = sum;
    }
    if (bad && row < m && col < n) {
      atomicMin(&faults.key, (z * m + row) * n + col);
    }
    workgroupBarrier();
  }
  if (row < m && col < n) {
    var result = acc;
    if (params.relu == 1u && !(result > 0.0)) {
      result = 0.0;
    }
    c.data[(z * m + row) * n + col] = bitcast<u32>(result);
  }
}
`;
