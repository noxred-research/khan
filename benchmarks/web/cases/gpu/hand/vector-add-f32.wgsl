// Hand-written WGSL for c[i] = a[i] + b[i] (f32). Idiomatic form: one array-length guard, no fault word,
// no uniform length (the host dispatches ceil(n / 64) workgroups and the guard uses arrayLength).
@group(0) @binding(0) var<storage, read> a: array<f32>;
@group(0) @binding(1) var<storage, read> b: array<f32>;
@group(0) @binding(2) var<storage, read_write> c: array<f32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&c)) { return; }
    c[i] = a[i] + b[i];
}
