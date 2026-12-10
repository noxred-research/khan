// Hand-written WGSL for modulo-2^32 c[i] = a[i] + b[i] (u32; WGSL u32 addition wraps).
@group(0) @binding(0) var<storage, read> a: array<u32>;
@group(0) @binding(1) var<storage, read> b: array<u32>;
@group(0) @binding(2) var<storage, read_write> c: array<u32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&c)) { return; }
    c[i] = a[i] + b[i];
}
