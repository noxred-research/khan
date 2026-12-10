//! Independent host packing check; this does not execute a shader or GPU.
use khan::gpu::{self, GpuLimits, Scalar, Schedule};
use std::process::Command;

#[test]
fn emitted_uniform_contract_packs_identically_in_the_actual_node_host() {
    let source = "kernel pack(inout y Buffer<f32>, a f32, b i32, c u32, d bool, e f32) { y gpu.index a gpu.store }";
    let checked = gpu::compile(source, &GpuLimits::default(), &Schedule::default()).unwrap();
    let artifact = gpu::emit(&checked, "private-pack.kh").unwrap();
    let expected = checked
        .pack_parameters(
            3,
            &[
                Scalar::F32(0.1),
                Scalar::I32(i32::MIN),
                Scalar::U32(u32::MAX),
                Scalar::Bool(true),
                Scalar::F32(-0.0),
            ],
        )
        .unwrap();
    let host = Command::new("node")
        .args([
            "--input-type=module",
            "-e",
            r#"
import assert from 'node:assert/strict';
const r = JSON.parse(process.argv[1]);
const values = [0.1, -2147483648, 4294967295, true, -0];
assert.equal(r.abiVersion, 'elementwise-wgsl-0');
assert.equal(r.parameterBytes % 16, 0);
const bytes = new ArrayBuffer(r.parameterBytes);
const data = new DataView(bytes);
data.setUint32(0, 3, true);
for (const [i, parameter] of r.parameters.entries()) {
  assert.equal(parameter.offset, 4 + 4 * i);
  switch (parameter.type) {
    case 'f32': data.setFloat32(parameter.offset, values[i], true); break;
    case 'i32': data.setInt32(parameter.offset, values[i], true); break;
    case 'u32': data.setUint32(parameter.offset, values[i], true); break;
    case 'bool': data.setUint32(parameter.offset, values[i] ? 1 : 0, true); break;
    default: throw Error('unsupported host scalar type');
  }
}
for (let i = 4 + values.length * 4; i < bytes.byteLength; ++i) assert.equal(data.getUint8(i), 0);
process.stdout.write(Buffer.from(bytes).toString('hex'));
"#,
        ])
        .arg(&artifact.reflection)
        .output()
        .unwrap();
    assert!(host.status.success(), "{host:?}");
    let expected_hex = expected
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    assert_eq!(String::from_utf8(host.stdout).unwrap(), expected_hex);
}
