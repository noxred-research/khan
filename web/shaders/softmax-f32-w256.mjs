/** Fixed row softmax (`exp-neg-approx-0`), one 256-lane workgroup per row; the WGSL form of the bit-exact NVPTX contract. */
export const SOFTMAX_F32_W256 = String.raw`// khan.softmax softmax-f32-w256-0
struct Words { data: array<u32>, }
struct Fault { key: atomic<u32>, }
struct Params { rows: u32, cols: u32, pad0: u32, guard: u32, }
@group(0) @binding(0) var<storage, read> x: Words;
@group(0) @binding(1) var<storage, read_write> y: Words;
@group(0) @binding(2) var<storage, read_write> faults: Fault;
@group(0) @binding(3) var<uniform> params: Params;
var<workgroup> scratch: array<f32, 256>;

// Integer-OR with a uniform that is zero for the admitted guard word (0 or 1): stops any compiler
// from contracting a multiply with the following add, so every operation rounds separately.
fn sep(v: f32) -> f32 {
  return bitcast<f32>(bitcast<u32>(v) | (params.guard >> 1u));
}
fn nonfinite(v: f32) -> bool {
  return (bitcast<u32>(v) & 0x7f800000u) == 0x7f800000u;
}
fn exp_neg_approx_0(t: f32) -> f32 {
  if (t < -80.0) {
    return 0.0;
  }
  let n = floor(sep(sep(t * 1.4426950216293335) + 0.5));
  let r1 = sep(t - sep(n * 0.693145751953125));
  let r = sep(r1 - sep(n * 0.000001428606765330187));
  var p = 0.00019841270113829523;
  p = sep(sep(p * r) + 0.0013888889225199819);
  p = sep(sep(p * r) + 0.008333333767950535);
  p = sep(sep(p * r) + 0.0416666679084301);
  p = sep(sep(p * r) + 0.1666666716337204);
  p = sep(sep(p * r) + 0.5);
  p = sep(sep(p * r) + 1.0);
  p = sep(sep(p * r) + 1.0);
  let scale = bitcast<f32>(u32(i32(n) + 127) << 23u);
  return sep(p) * scale;
}

// IEEE round-to-nearest-even quotient a / b computed with integer arithmetic, because WGSL division
// is only required to be accurate to a few ulps. Domain (guaranteed by the caller): a is +0.0 or a
// normal positive f32, b is a normal f32 in [1, 2^21), so the quotient is normal, subnormal or +0.0
// and the exponent shift stays below 32. Implementations may flush subnormal float results, but this
// function never produces one through a float operation.
fn div_rn(a: f32, b: f32) -> f32 {
  let ab = bitcast<u32>(a);
  if (ab == 0u) {
    return 0.0;
  }
  let bb = bitcast<u32>(b);
  let mb = (bb & 0x7fffffu) | 0x800000u;
  var rem = (ab & 0x7fffffu) | 0x800000u;
  var e = i32((ab >> 23u) & 255u) - i32((bb >> 23u) & 255u) + 127;
  var q = 0u;
  for (var i = 0u; i < 30u; i = i + 1u) {
    q = q << 1u;
    if (rem >= mb) {
      rem = rem - mb;
      q = q | 1u;
    }
    rem = rem << 1u;
  }
  var shift = 6u;
  if (q < 0x20000000u) {
    shift = 5u;
    e = e - 1;
  }
  var total = shift;
  if (e <= 0) {
    total = shift + u32(1 - e);
  }
  var mant = q >> total;
  let round_bit = (q >> (total - 1u)) & 1u;
  let sticky = (q & ((1u << (total - 1u)) - 1u)) != 0u || rem != 0u;
  if (round_bit == 1u && (sticky || (mant & 1u) == 1u)) {
    mant = mant + 1u;
  }
  if (e <= 0) {
    return bitcast<f32>(mant);
  }
  return bitcast<f32>((u32(e - 1) << 23u) + mant);
}

@compute @workgroup_size(256, 1, 1)
fn khan_softmax(@builtin(workgroup_id) group: vec3<u32>,
                @builtin(local_invocation_index) lid: u32) {
  let row = group.y * 65535u + group.x;
  if (row >= params.rows) {
    return;
  }
  let cols = params.cols;
  let base = row * cols;
  var lane_max = -3.4028234663852886e38;
  for (var c = lid; c < cols; c = c + 256u) {
    let bits = x.data[base + c];
    var v = bitcast<f32>(bits);
    if ((bits & 0x7f800000u) == 0x7f800000u) {
      atomicMin(&faults.key, base + c);
      v = 0.0;
    }
    if (v > lane_max) {
      lane_max = v;
    }
  }
  scratch[lid] = lane_max;
  workgroupBarrier();
  for (var s = 128u; s >= 1u; s = s >> 1u) {
    if (lid < s) {
      let other = scratch[lid + s];
      if (other > scratch[lid]) {
        scratch[lid] = other;
      }
    }
    workgroupBarrier();
  }
  let row_max = scratch[0];
  workgroupBarrier();
  var lane_sum = 0.0;
  for (var c = lid; c < cols; c = c + 256u) {
    let bits = x.data[base + c];
    var v = bitcast<f32>(bits);
    if ((bits & 0x7f800000u) == 0x7f800000u) {
      v = 0.0;
    }
    var t = sep(v - row_max);
    if (nonfinite(t)) {
      atomicMin(&faults.key, base + c);
      t = 0.0;
    }
    lane_sum = sep(lane_sum + exp_neg_approx_0(t));
  }
  scratch[lid] = lane_sum;
  workgroupBarrier();
  for (var s = 128u; s >= 1u; s = s >> 1u) {
    if (lid < s) {
      scratch[lid] = sep(scratch[lid] + scratch[lid + s]);
    }
    workgroupBarrier();
  }
  let total = scratch[0];
  for (var c = lid; c < cols; c = c + 256u) {
    let bits = x.data[base + c];
    var v = bitcast<f32>(bits);
    if ((bits & 0x7f800000u) == 0x7f800000u) {
      v = 0.0;
    }
    var t = sep(v - row_max);
    if (nonfinite(t)) {
      t = 0.0;
    }
    y.data[base + c] = bitcast<u32>(div_rn(exp_neg_approx_0(t), total));
  }
}
`;
