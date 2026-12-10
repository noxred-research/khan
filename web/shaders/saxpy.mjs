/** First fixed, bounds-checked browser kernel; no compiler-generated code is accepted yet. */
export const SAXPY_WGSL = `struct Params {
  a: f32,
  length: u32,
  padding: vec2<u32>,
}
@group(0) @binding(0) var<storage, read> x: array<f32>;
@group(0) @binding(1) var<storage, read_write> y: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@compute @workgroup_size(64, 1, 1)
fn saxpy(@builtin(global_invocation_id) id: vec3<u32>) {
  let i = id.x;
  if (i < params.length && i < arrayLength(&x) && i < arrayLength(&y)) {
    y[i] = params.a * x[i] + y[i];
  }
}
`;
export const SAXPY_REFLECTION = Object.freeze({
  schemaVersion: 1, algorithm: 'saxpy-f32-v1', entryPoint: 'saxpy',
  workgroupSize: Object.freeze([64, 1, 1]), parameterBytes: 16,
  bindings: Object.freeze([
    Object.freeze({ binding: 0, role: 'storage', access: 'read', elementBytes: 4 }),
    Object.freeze({ binding: 1, role: 'storage', access: 'write', elementBytes: 4 }),
    Object.freeze({ binding: 2, role: 'uniform', access: 'read', elementBytes: 16 }),
  ]),
  numericContract: 'WGSL f32; finite inputs; tolerance-based comparison, no cross-device bitwise promise',
});
