//! The ABI error table: one compiler-side source for every code that crosses the Khan ABI (P009-T01, ADR-K020).
//!
//! `web/bindings/error-table.json` is generated from [`TABLE`] by [`table_json`] (`tests/abi_error_table.rs` fails when the committed
//! file differs and rewrites it with `KHAN_UPDATE_ERROR_TABLE=1`); the generated JavaScript loader, its declarations, the Python
//! generator and the release scan read that file, and `jit_runtime::runtime_diagnostic` reads [`lookup`], so no layer keeps its own copy.
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Who raises the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Named by the runtime diagnostics (`jit_runtime::runtime_diagnostic`).
    Abi,
    /// Emitted by the Wasm backend through `env.khan_fail` but not a runtime diagnostic of the native runtimes.
    Wasm,
    /// Raised by the generated JavaScript binding itself (codes from 4096).
    Binding,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Abi => "abi",
            Self::Wasm => "wasm",
            Self::Binding => "binding",
        }
    }
}

/// One row: `{code, kind, message, recoverable, partial_effects}` plus the compiler diagnostic identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AbiError {
    pub code: u32,
    pub diagnostic: Option<&'static str>,
    pub kind: &'static str,
    pub message: &'static str,
    pub origin: Origin,
    pub recoverable: bool,
    pub partial_effects: bool,
}

/// A runtime failure poisons its instance, so it is not recoverable and earlier effects are not rolled back.
const fn abi(
    code: u32,
    diagnostic: &'static str,
    kind: &'static str,
    message: &'static str,
) -> AbiError {
    AbiError {
        code,
        diagnostic: Some(diagnostic),
        kind,
        message,
        origin: Origin::Abi,
        recoverable: false,
        partial_effects: true,
    }
}

const fn wasm(
    code: u32,
    diagnostic: &'static str,
    kind: &'static str,
    message: &'static str,
) -> AbiError {
    AbiError {
        code,
        diagnostic: Some(diagnostic),
        kind,
        message,
        origin: Origin::Wasm,
        recoverable: false,
        partial_effects: true,
    }
}

const fn binding(
    code: u32,
    kind: &'static str,
    message: &'static str,
    recoverable: bool,
    partial_effects: bool,
) -> AbiError {
    AbiError {
        code,
        diagnostic: None,
        kind,
        message,
        origin: Origin::Binding,
        recoverable,
        partial_effects,
    }
}

/// Every code, in ascending order. Rows below 4096 are runtime/Wasm failures; rows from 4096 are host-side binding errors.
pub const TABLE: &[AbiError] = &[
    abi(
        1,
        "R001",
        "arithmetic-trap",
        "division or remainder by zero",
    ),
    abi(
        2,
        "R002",
        "arithmetic-trap",
        "signed division or remainder overflow",
    ),
    abi(
        3,
        "R003",
        "arithmetic-trap",
        "shift count outside operand width",
    ),
    abi(
        4,
        "R004",
        "conversion",
        "numeric conversion outside target range",
    ),
    abi(5, "R005", "bounds", "buffer index out of bounds"),
    abi(12, "R012", "explicit-trap", "explicit trap"),
    abi(
        100,
        "R100",
        "budget-exhausted",
        "native KIR instruction budget exhausted",
    ),
    abi(
        101,
        "R101",
        "budget-exhausted",
        "native call depth budget exhausted",
    ),
    abi(102, "R102", "output", "output byte budget exhausted"),
    wasm(
        103,
        "R103",
        "bounds",
        "guest memory fill outside linear memory or above the 1048576-byte fill bound",
    ),
    abi(104, "R104", "output", "output I/O failed"),
    abi(
        105,
        "R105",
        "resource-exhausted",
        "buffer allocation or resource budget exhausted",
    ),
    abi(
        106,
        "R106",
        "invalid-handle",
        "invalid or stale buffer ownership",
    ),
    abi(
        120,
        "R120",
        "shared-runtime",
        "shared allocation/layout failure",
    ),
    abi(
        121,
        "R121",
        "shared-runtime",
        "shared reference-count overflow",
    ),
    abi(
        122,
        "R122",
        "invalid-handle",
        "invalid or stale shared handle",
    ),
    abi(
        123,
        "R123",
        "shared-runtime",
        "unsupported shared target capability",
    ),
    abi(
        124,
        "R124",
        "resource-exhausted",
        "shared identity/slot exhausted",
    ),
    abi(
        125,
        "R125",
        "shared-runtime",
        "shared runtime invariant failure",
    ),
    abi(
        126,
        "R126",
        "shared-runtime",
        "shared cleanup invariant failure",
    ),
    abi(
        201,
        "TX101",
        "text",
        "byte/scalar index or range out of bounds",
    ),
    abi(202, "TX102", "text", "invalid UTF-8"),
    abi(203, "TX103", "text", "text slice splits a Unicode scalar"),
    abi(
        204,
        "R100",
        "budget-exhausted",
        "text/bytes work budget exhausted",
    ),
    binding(
        4096,
        "invalid-argument",
        "argument rejected by the generated codec",
        true,
        false,
    ),
    binding(4097, "instance-state", "module is disposed", false, false),
    binding(
        4098,
        "instance-state",
        "module is poisoned by an earlier trap and must be disposed",
        false,
        false,
    ),
    binding(
        4099,
        "reentrancy",
        "reentrant call or dispose while the module is executing",
        true,
        false,
    ),
    binding(
        4100,
        "configuration",
        "init configuration differs from the live or pending instance",
        true,
        false,
    ),
    binding(
        4101,
        "load-rejected",
        "module bytes or package rejected before execution",
        true,
        false,
    ),
    binding(
        4102,
        "host-trap",
        "WebAssembly trap or stack exhaustion",
        false,
        true,
    ),
    binding(
        4103,
        "internal",
        "unclassified failure at the Wasm boundary",
        false,
        true,
    ),
];

pub const NOTE: &str = "Generated from khan/src/abi_errors.rs (cargo test --test abi_error_table); do not edit by hand. origin=abi rows are the runtime diagnostics of khan/src/jit_runtime.rs; origin=wasm rows are codes the Wasm backend emits through khan_fail that the native runtimes do not name (code 103: the guest memset wrapper in src/native.rs; the reference evaluator uses R103 for a stack value budget, a separate meaning of the same diagnostic identifier); origin=binding rows are host-side codes from 4096. Codes are never parsed from message text.";

pub fn lookup(code: u32) -> Option<&'static AbiError> {
    TABLE.iter().find(|row| row.code == code)
}

/// The committed `web/bindings/error-table.json`, byte for byte.
pub fn table_json() -> String {
    let kinds: BTreeSet<&str> = TABLE.iter().map(|row| row.kind).collect();
    let errors: Vec<Value> = TABLE
        .iter()
        .map(|row| {
            json!({
                "code": row.code,
                "diagnostic": row.diagnostic,
                "kind": row.kind,
                "message": row.message,
                "origin": row.origin.name(),
                "partial_effects": row.partial_effects,
                "recoverable": row.recoverable,
            })
        })
        .collect();
    let document = json!({
        "schema_version": 1,
        "kind": "khan-web-error-table",
        "note": NOTE,
        "kinds": kinds,
        "errors": errors,
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&document).expect("error table serializes")
    )
}
