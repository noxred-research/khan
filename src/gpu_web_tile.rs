//! Fixed WGSL packages for the checked tile matmul (+ReLU) and the row softmax (P010-T05).
//!
//! These are the browser forms of the bit-exact NVPTX contracts (`gpu_tile_nvptx`, `gpu_softmax`):
//! the shaders live once, in `web/shaders/*.mjs` (the browser imports them), and this module embeds
//! exactly those bytes. A package is the canonical JSON text `web/tile-packages.mjs` rebuilds from the
//! extents alone, so the bytes and the SHA-256 digest a consumer must pin come from the compiler, never
//! from the package. Everything is **Proposed**: the numeric rules are in `docs/spec/gpu.md`
//! ("P010-T05 WGSL tile matmul and softmax"); this emits packages and does not by itself execute a device.
use crate::source::{Diagnostic, Span};

pub const TILE_MATMUL_PROFILE: &str = "tile-matmul-f32-w64-0";
pub const SOFTMAX_PROFILE: &str = "softmax-f32-w256-0";
pub const MAX_ELEMENTS: u64 = 1_048_576;
pub const MAX_BATCH: u64 = 65_535;
pub const MAX_EXTENT: u64 = 524_280;
const ROWS_PER_GROUP_ROW: u64 = 65_535;
pub const TILE_MATMUL_NUMERIC: &str = "f32-separate-multiply-add-ascending-k-8-blocks-no-fma-zero-padded-ragged-tails-normal-or-zero-operands";
pub const SOFTMAX_NUMERIC: &str =
    "exp-neg-approx-0-256-lane-ascending-sum-fixed-tree-ieee-quotient-normal-or-zero-operands";

const TILE_MATMUL_MODULE: &str = include_str!("../web/shaders/tile-matmul-f32-w64.mjs");
const SOFTMAX_MODULE: &str = include_str!("../web/shaders/softmax-f32-w256.mjs");

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("E0520", message, Span::default())
}

/// The raw WGSL template literal of a shader module.
fn extract(module: &'static str) -> &'static str {
    let start = module.find("String.raw`").expect("shader module literal") + "String.raw`".len();
    let end = module.rfind("`;").expect("shader module literal end");
    &module[start..end]
}
pub fn tile_matmul_wgsl() -> &'static str {
    extract(TILE_MATMUL_MODULE)
}
pub fn softmax_wgsl() -> &'static str {
    extract(SOFTMAX_MODULE)
}

/// JSON string literal exactly as `JSON.stringify` writes it for these ASCII shader texts.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
fn list(values: &[u64]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}
fn fault(sites: &str, key_count: u64, decoder: &str) -> String {
    format!(
        "{{\"kind\":\"collective-fault-min-site-0\",\"initialValue\":4294967295,\"sites\":{sites},\"keyCount\":{key_count},\"decoder\":\"{decoder}\",\"completion\":\"queue-then-fault-readback\",\"failedOutputs\":\"all-invalid\"}}"
    )
}

/// `A[batch][m][k] x B[batch][k][n]`, optionally followed by ReLU on the complete sum.
pub fn tile_matmul_package_text(
    batch: u64,
    m: u64,
    k: u64,
    n: u64,
    relu: bool,
) -> Result<String, Diagnostic> {
    if !(1..=MAX_BATCH).contains(&batch) || m > MAX_EXTENT || n > MAX_EXTENT || k > MAX_ELEMENTS {
        return Err(error("tile matmul extents exceed the profile"));
    }
    let (a, b, c) = (batch * m * k, batch * k * n, batch * m * n);
    if a > MAX_ELEMENTS || b > MAX_ELEMENTS || c > MAX_ELEMENTS {
        return Err(error(
            "tile matmul tensor element count exceeds the profile cap",
        ));
    }
    let dispatch = if c == 0 {
        [0, 0, 0]
    } else {
        [n.div_ceil(8), m.div_ceil(8), batch]
    };
    // K = 0 with a nonempty output binds one private 4-byte storage buffer in place of the (zero-length) A and B.
    let placeholder: u64 = if c != 0 && a == 0 { 4 } else { 0 };
    let private_peak = if c == 0 { 0 } else { c * 4 + 24 + placeholder };
    let biggest = a.max(b).max(c);
    let reflection = format!(
        concat!(
            "{{\"profile\":\"{profile}\",\"relu\":{relu},\"shape\":{{\"batch\":{batch},\"m\":{m},\"k\":{k},\"n\":{n}}},",
            "\"elementType\":\"f32\",\"logicalLength\":{c},\"entryPoint\":\"khan_tile_matmul\",\"workgroupSize\":[64,1,1],",
            "\"dispatch\":{dispatch},\"sharedBytes\":512,\"barriersPerKBlock\":2,",
            "\"bindings\":[{{\"binding\":0,\"role\":\"a\",\"access\":\"read\"}},{{\"binding\":1,\"role\":\"b\",\"access\":\"read\"}},{{\"binding\":2,\"role\":\"output\",\"access\":\"read_write\"}},{{\"binding\":3,\"role\":\"fault\",\"access\":\"read_write\"}},{{\"binding\":4,\"role\":\"params\",\"access\":\"uniform\"}}],",
            "\"uniformWords\":{words},\"extents\":{{\"a\":{a},\"b\":{b},\"c\":{c}}},\"fault\":{fault},",
            "\"numericContract\":\"{numeric}\",\"privatePeakBytes\":{private_peak},\"privateResources\":{resources},\"placeholderBytes\":{placeholder},\"totalPhysicalBytes\":{total},",
            "\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":64,\"maxComputeInvocationsPerWorkgroup\":64,\"maxComputeWorkgroupStorageSize\":512,\"maxStorageBuffersPerShaderStage\":4,\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,\"maxBindingsPerBindGroup\":5,\"maxBufferSize\":{max_buffer},\"maxStorageBufferBindingSize\":{max_binding},\"maxComputeWorkgroupsPerDimension\":{max_groups}}}}}"
        ),
        profile = TILE_MATMUL_PROFILE,
        relu = relu,
        batch = batch,
        m = m,
        k = k,
        n = n,
        c = c,
        a = a,
        b = b,
        dispatch = list(&dispatch),
        words = list(&[m, k, n, u64::from(relu)]),
        fault = fault(
            "[{\"id\":0,\"phase\":\"tile_input\",\"kind\":\"non-finite\"},{\"id\":1,\"phase\":\"tile_accumulate\",\"kind\":\"non-finite\"}]",
            c,
            "key=first-consuming-output-index"
        ),
        numeric = TILE_MATMUL_NUMERIC,
        private_peak = private_peak,
        resources = if c == 0 {
            0
        } else {
            4 + u64::from(placeholder != 0)
        },
        placeholder = placeholder,
        total = (a + b + c) * 4 + private_peak,
        max_buffer = (biggest * 4).max(16),
        max_binding = (biggest * 4).max(4),
        max_groups = dispatch.iter().copied().max().unwrap_or(0).max(1),
    );
    Ok(format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-tile-matmul-package\",\"reflection\":{reflection},\"wgsl\":{}}}\n",
        json_string(tile_matmul_wgsl())
    ))
}

/// Row softmax over the last axis of a dense `rows x cols` tensor.
pub fn softmax_package_text(rows: u64, cols: u64) -> Result<String, Diagnostic> {
    let c = rows * cols;
    if c > MAX_ELEMENTS {
        return Err(error(
            "softmax tensor element count exceeds the profile cap",
        ));
    }
    let dispatch = if c == 0 {
        [0, 0, 0]
    } else {
        [
            rows.min(ROWS_PER_GROUP_ROW),
            rows.div_ceil(ROWS_PER_GROUP_ROW),
            1,
        ]
    };
    let private_peak = if c == 0 { 0 } else { c * 4 + 24 };
    let reflection = format!(
        concat!(
            "{{\"profile\":\"{profile}\",\"shape\":{{\"rows\":{rows},\"cols\":{cols}}},\"elementType\":\"f32\",\"logicalLength\":{c},",
            "\"entryPoint\":\"khan_softmax\",\"workgroupSize\":[256,1,1],\"dispatch\":{dispatch},\"sharedBytes\":1024,\"barriersPerRow\":19,",
            "\"bindings\":[{{\"binding\":0,\"role\":\"input\",\"access\":\"read\"}},{{\"binding\":1,\"role\":\"output\",\"access\":\"read_write\"}},{{\"binding\":2,\"role\":\"fault\",\"access\":\"read_write\"}},{{\"binding\":3,\"role\":\"params\",\"access\":\"uniform\"}}],",
            "\"uniformWords\":{words},\"fault\":{fault},\"numericContract\":\"{numeric}\",",
            "\"privatePeakBytes\":{private_peak},\"privateResources\":{resources},\"totalPhysicalBytes\":{total},",
            "\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":256,\"maxComputeInvocationsPerWorkgroup\":256,\"maxComputeWorkgroupStorageSize\":1024,\"maxStorageBuffersPerShaderStage\":3,\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,\"maxBindingsPerBindGroup\":4,\"maxBufferSize\":{max_buffer},\"maxStorageBufferBindingSize\":{max_binding},\"maxComputeWorkgroupsPerDimension\":{max_groups}}}}}"
        ),
        profile = SOFTMAX_PROFILE,
        rows = rows,
        cols = cols,
        c = c,
        dispatch = list(&dispatch),
        words = list(&[rows, cols, 0, 0]),
        fault = fault(
            "[{\"id\":0,\"phase\":\"softmax_input\",\"kind\":\"non-finite\"},{\"id\":1,\"phase\":\"softmax_difference\",\"kind\":\"non-finite\"}]",
            c,
            "key=logical-element-index"
        ),
        numeric = SOFTMAX_NUMERIC,
        private_peak = private_peak,
        resources = if c == 0 { 0 } else { 4 },
        total = c * 8 + private_peak,
        max_buffer = (c * 4).max(16),
        max_binding = (c * 4).max(4),
        max_groups = dispatch.iter().copied().max().unwrap_or(0).max(1),
    );
    Ok(format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-softmax-package\",\"reflection\":{reflection},\"wgsl\":{}}}\n",
        json_string(softmax_wgsl())
    ))
}

pub fn sha256_hex(text: &str) -> String {
    crate::digest::sha256_hex(text.as_bytes())
}
