// Hand-written WGSL for y[i] = max(a * x[i] + y[i], 0) (f32). `a` is a 16-byte uniform. The implementation may
// contract the multiply-add; the frozen inputs are small integers, so the result is exact either way.
struct Params { a: f32 }
@group(0) @binding(0) var<storage, read> x: array<f32>;
@group(0) @binding(1) var<storage, read_write> y: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&y)) { return; }
    y[i] = max(params.a * x[i] + y[i], 0.0);
}
