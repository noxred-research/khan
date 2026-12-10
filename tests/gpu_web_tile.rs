//! P010-T05: the fixed WGSL tile-matmul and softmax packages. Canonical bytes tie the Rust emitters to
//! `web/tile-packages.mjs` (golden digests, checked on both sides), the CPU definitions tie the browser's
//! JavaScript references to `gpu_tile::evaluate` and `gpu_softmax::evaluate`, and the pinned `naga` validates
//! both shaders (with a type-error mutant it must refuse; the barrier-uniformity control runs in the browser). Browser execution is in
//! `web/qualification/run-webgpu-tiles.mjs`. Set `KHAN_WRITE_TILE_GOLDEN=1` to regenerate the fixture.
use khan::gpu_softmax::{self, SoftmaxShape};
use khan::gpu_tile::{self as tile, RightLayout};
use khan::gpu_tile_plan::MatmulShape;
use khan::gpu_web_tile::*;
use serde_json::{Value, json};
use std::process::Command;

const FIXTURE: &str = "web/test/fixtures/tile-golden.json";

/// mulberry32, identical in `web/test/tile-packages.test.mjs`.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        t ^ (t >> 14)
    }
    fn unit(&mut self) -> f64 {
        f64::from(self.next()) / 4_294_967_296.0
    }
}
fn data(count: usize, seed: u32, scale: f64) -> Vec<f32> {
    let mut rng = Rng(seed);
    (0..count)
        .map(|_| ((rng.unit() - 0.5) * scale) as f32)
        .collect()
}
fn digest(values: &[f32]) -> String {
    khan::digest::sha256_hex(
        &values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>(),
    )
}
type MatmulCase = (u32, u32, u32, u32, bool);
const MATMULS: [MatmulCase; 7] = [
    (1, 9, 7, 10, false),
    (1, 33, 129, 31, true),
    (3, 17, 9, 10, true),
    (1, 1, 5, 1, false),
    (2, 5, 0, 6, true),
    (1, 130, 129, 131, false),
    (1, 1, 20_000, 1, true),
];
const SOFTMAXES: [(u32, u32); 6] = [(3, 5), (5, 257), (2, 1000), (1, 4099), (4, 70_000), (7, 1)];

fn matmul_golden(case: MatmulCase) -> String {
    let (batch, m, k, n, relu) = case;
    let shape = if batch == 1 {
        MatmulShape::rank2(m, k, n)
    } else {
        MatmulShape::rank3(batch, m, k, n)
    };
    let [a_n, b_n, c_n] = shape.elements().unwrap();
    let (a, b) = (data(a_n as usize, 11, 8.0), data(b_n as usize, 13, 8.0));
    let checked = tile::verify(tile::matmul_program(
        shape,
        relu,
        RightLayout::Stored,
        ["a", "b", "c"],
    ))
    .unwrap();
    let mut c = vec![9.0f32; c_n as usize];
    tile::evaluate(&checked, [&a, &b], &mut c).unwrap();
    digest(&c)
}
fn softmax_golden((rows, cols): (u32, u32)) -> String {
    let shape = SoftmaxShape { rows, cols };
    let x = data(
        (rows * cols) as usize,
        17,
        if rows == 4 { 190.0 } else { 30.0 },
    );
    let mut y = vec![9.0f32; x.len()];
    gpu_softmax::evaluate(shape, &x, &mut y).unwrap();
    digest(&y)
}
fn golden() -> Value {
    json!({
        "generator": "mulberry32 seed 11/13 (matmul A/B, scale 8), 17 (softmax, scale 30, 190 for the 4-row case); values ((u/2^32 - 0.5)*scale) as f32",
        "matmul": MATMULS.iter().map(|&c| json!({
            "args": [c.0, c.1, c.2, c.3, c.4],
            "packageSha256": sha256_hex(&tile_matmul_package_text(c.0.into(), c.1.into(), c.2.into(), c.3.into(), c.4).unwrap()),
            "outputSha256": matmul_golden(c),
        })).collect::<Vec<_>>(),
        "softmax": SOFTMAXES.iter().map(|&c| json!({
            "args": [c.0, c.1],
            "packageSha256": sha256_hex(&softmax_package_text(c.0.into(), c.1.into()).unwrap()),
            "outputSha256": softmax_golden(c),
        })).collect::<Vec<_>>(),
        "shaderSha256": {"tile-matmul": sha256_hex(tile_matmul_wgsl()), "softmax": sha256_hex(softmax_wgsl())},
    })
}

#[test]
fn golden_fixture_pins_package_bytes_cpu_definitions_and_shader_text() {
    let actual = golden();
    if std::env::var("KHAN_WRITE_TILE_GOLDEN").as_deref() == Ok("1") {
        std::fs::write(
            FIXTURE,
            serde_json::to_string_pretty(&actual).unwrap() + "\n",
        )
        .unwrap();
    }
    let pinned: Value = serde_json::from_slice(&std::fs::read(FIXTURE).unwrap()).unwrap();
    assert_eq!(
        actual, pinned,
        "regenerate with KHAN_WRITE_TILE_GOLDEN=1 only for an intended contract change"
    );
}

#[test]
fn packages_are_canonical_closed_and_refuse_oversized_or_malformed_extents() {
    let text = tile_matmul_package_text(1, 9, 7, 10, true).unwrap();
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["kind"], "khan-tile-matmul-package");
    assert_eq!(parsed["wgsl"].as_str().unwrap(), tile_matmul_wgsl());
    assert_eq!(parsed["reflection"]["dispatch"], json!([2, 2, 1]));
    assert_eq!(parsed["reflection"]["uniformWords"], json!([9, 7, 10, 1]));
    assert!(text.ends_with("}\n") && !text.contains("\r"));
    let empty = tile_matmul_package_text(1, 0, 5, 5, false).unwrap();
    let empty: Value = serde_json::from_str(&empty).unwrap();
    assert_eq!(empty["reflection"]["dispatch"], json!([0, 0, 0]));
    assert_eq!(empty["reflection"]["privateResources"], 0);
    // K = 0 with a nonempty output is a real dispatch that writes zeros.
    let zero_k: Value =
        serde_json::from_str(&tile_matmul_package_text(2, 5, 0, 6, true).unwrap()).unwrap();
    assert_eq!(zero_k["reflection"]["dispatch"], json!([1, 1, 2]));
    for refused in [
        tile_matmul_package_text(0, 1, 1, 1, false),
        tile_matmul_package_text(65_536, 1, 1, 1, false),
        tile_matmul_package_text(1, 524_281, 1, 1, false),
        tile_matmul_package_text(1, 1025, 1025, 1, false),
        tile_matmul_package_text(1, 1, 1_048_577, 1, false),
    ] {
        assert_eq!(refused.unwrap_err().code, "E0520");
    }
    let soft: Value = serde_json::from_str(&softmax_package_text(1_048_573, 1).unwrap()).unwrap();
    assert_eq!(
        soft["reflection"]["dispatch"],
        json!([65_535, 17, 1]),
        "rows beyond one dispatch dimension use a second"
    );
    assert_eq!(softmax_package_text(1025, 1025).unwrap_err().code, "E0520");
    assert_eq!(
        softmax_package_text(0, 5)
            .map(|t| serde_json::from_str::<Value>(&t).unwrap()["reflection"]["dispatch"].clone())
            .unwrap(),
        json!([0, 0, 0])
    );
}

#[test]
fn shaders_have_no_fused_or_approximate_operations_and_declare_their_barriers() {
    for (name, text, barriers) in [
        ("matmul", tile_matmul_wgsl(), 2),
        ("softmax", softmax_wgsl(), 5),
    ] {
        assert_eq!(
            text.matches("workgroupBarrier();").count(),
            barriers,
            "{name}"
        );
        for banned in [
            "fma(",
            "inverseSqrt",
            "sqrt(",
            "exp(",
            "exp2(",
            "pow(",
            "fast",
            "workgroupUniformLoad",
        ] {
            assert!(!text.contains(banned), "{name} contains {banned}");
        }
        // Every product and sum passes through the integer OR guard, so no compiler may fuse or regroup them.
        assert!(text.contains("fn sep("), "{name}");
    }
    assert!(
        softmax_wgsl().contains("fn div_rn("),
        "division is computed with integer arithmetic"
    );
    assert!(
        !softmax_wgsl().contains("/ total"),
        "no hardware division of the final quotient"
    );
}

fn naga() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let candidate = format!("{home}/.cargo/bin/naga");
    if std::path::Path::new(&candidate).exists() {
        candidate
    } else {
        "naga".into()
    }
}
fn validate(name: &str, wgsl: &str) -> (bool, String) {
    let dir = std::env::temp_dir().join(format!("khan-naga-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shader.wgsl");
    std::fs::write(&path, wgsl).unwrap();
    let out = Command::new(naga())
        .arg(&path)
        .output()
        .expect("naga must be installed (cargo install naga-cli)");
    std::fs::remove_dir_all(dir).unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout),
    )
}

#[test]
fn naga_validates_both_shaders_and_rejects_a_type_error_mutant() {
    for (name, text) in [("matmul", tile_matmul_wgsl()), ("softmax", softmax_wgsl())] {
        let (ok, log) = validate(name, text);
        assert!(ok, "{name}: {log}");
    }
    // Control: a type error in the fault path must be refused, so the validation above is not vacuous.
    let mutant = softmax_wgsl().replacen(
        "atomicMin(&faults.key, base + c);",
        "atomicMin(&faults.key, 1.5);",
        1,
    );
    assert_ne!(mutant, softmax_wgsl());
    let (ok, log) = validate("mutant", &mutant);
    assert!(!ok && !log.is_empty(), "naga must reject the type error");
    // naga does not enforce workgroup-barrier uniformity (it accepts a barrier inside a lane-dependent
    // branch); that control is run against the browser's own compiler in `run-webgpu-tiles.mjs`.
    let divergent = "var<workgroup> s: array<f32, 64>;\n@compute @workgroup_size(64)\nfn main(@builtin(local_invocation_index) lid: u32) { if (lid < 32u) { s[lid] = 1.0; workgroupBarrier(); } }\n";
    assert!(
        validate("divergent", divergent).0,
        "recorded behaviour: naga accepts this"
    );
}
