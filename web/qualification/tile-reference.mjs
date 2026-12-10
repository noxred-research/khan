/**
 * Independent JavaScript CPU definitions of the bit-exact tile matmul and row softmax contracts (P010-T05). Every
 * operation is a double-precision operation followed by Math.fround, which equals the correctly rounded f32 result for
 * + - * / (53 >= 2*24+2). They follow `gpu_tile::evaluate` and `gpu_softmax::evaluate` (Rust), and `tile-golden.json`
 * pins both to the same outputs. The browser compares device results with these, never with the shader's own text.
 */
const f = Math.fround;
export const MISSING = 0xffffffff;
export const nonFinite = value => !Number.isFinite(value);

/** mulberry32, identical to the Rust test generator. */
export function mulberry32(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
export function generate(count, seed, scale) {
  const next = mulberry32(seed), out = new Float32Array(count);
  for (let i = 0; i < count; i++) out[i] = (next() - 0.5) * scale;
  return out;
}

/** `C[batch][m][n] = A[batch][m][k] x B[batch][k][n]`, ordered separate multiply/add, optional ReLU; returns the first-consuming-output fault key. */
export function matmulReference({batch, m, k, n, relu}, a, b) {
  const c = new Float32Array(batch * m * n);
  let fault = MISSING;
  const note = index => { if (index < fault) fault = index; };
  const live = m > 0 && n > 0 && batch > 0;
  const av = new Float32Array(a), bv = new Float32Array(b);
  if (live) {
    for (let z = 0; z < batch; z++) {
      for (let i = 0; i < m; i++) for (let q = 0; q < k; q++) if (nonFinite(av[(z * m + i) * k + q])) { note((z * m + i) * n); av[(z * m + i) * k + q] = 0; }
      for (let q = 0; q < k; q++) for (let j = 0; j < n; j++) if (nonFinite(bv[(z * k + q) * n + j])) { note(z * m * n + j); bv[(z * k + q) * n + j] = 0; }
    }
  }
  for (let z = 0; live && z < batch; z++) {
    for (let i = 0; i < m; i++) {
      for (let j = 0; j < n; j++) {
        let sum = 0, bad = false;
        for (let q = 0; q < k; q++) {
          const product = f(av[(z * m + i) * k + q] * bv[(z * k + q) * n + j]);
          const next = f(sum + product);
          bad = bad || nonFinite(product) || nonFinite(next);
          sum = next;
        }
        if (bad) note((z * m + i) * n + j);
        if (relu && !(sum > 0)) sum = 0;
        c[(z * m + i) * n + j] = sum;
      }
    }
  }
  return {c, fault};
}

const COEFFICIENTS = [1, 1, 0.5, 1 / 6, 1 / 24, 1 / 120, 1 / 720, 1 / 5040].map(f);
const LOG2E = f(1.4426950408889634), C1 = f(0.693145751953125), C2 = f(0.000001428606765330187);
const scaleView = new DataView(new ArrayBuffer(4));
/** The Proposed `exp-neg-approx-0` for a finite `t`. */
export function expNegApprox0(t) {
  if (t < -80) return 0;
  const n = Math.floor(f(f(t * LOG2E) + 0.5));
  const r = f(f(t - f(n * C1)) - f(n * C2));
  let p = COEFFICIENTS[7];
  for (let j = 6; j >= 0; j--) p = f(f(p * r) + COEFFICIENTS[j]);
  scaleView.setUint32(0, (n + 127) << 23, false);
  return f(p * scaleView.getFloat32(0, false));
}

/** Row softmax in the device's exact order: 256 lanes, ascending columns, fixed tree, IEEE quotient. */
export function softmaxReference(rows, cols, x) {
  const y = new Float32Array(rows * cols);
  let fault = MISSING;
  const note = index => { if (index < fault) fault = index; };
  for (let r = 0; cols > 0 && r < rows; r++) {
    const base = r * cols;
    const value = c => (nonFinite(x[base + c]) ? 0 : x[base + c]);
    for (let c = 0; c < cols; c++) if (nonFinite(x[base + c])) note(base + c);
    let max = -3.4028234663852886e38;
    for (let c = 0; c < cols; c++) if (value(c) > max) max = value(c);
    const difference = c => {
      const t = f(value(c) - max);
      if (nonFinite(t)) { note(base + c); return 0; }
      return t;
    };
    const partial = new Float32Array(256);
    for (let lane = 0; lane < 256; lane++) {
      let sum = 0;
      for (let c = lane; c < cols; c += 256) sum = f(sum + expNegApprox0(difference(c)));
      partial[lane] = sum;
    }
    for (let s = 128; s >= 1; s >>= 1) for (let i = 0; i < s; i++) partial[i] = f(partial[i] + partial[i + s]);
    const total = partial[0];
    for (let c = 0; c < cols; c++) y[base + c] = f(expNegApprox0(difference(c)) / total);
  }
  return {y, fault};
}

export const bitsOf = values => new Uint32Array(values.buffer, values.byteOffset, values.length);
export async function digestOf(values) {
  const bytes = new Uint8Array(values.buffer, values.byteOffset, values.byteLength);
  return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), b => b.toString(16).padStart(2, '0')).join('');
}
