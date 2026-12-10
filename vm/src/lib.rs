#![cfg_attr(
    not(all(feature = "wasm-host", target_arch = "wasm32")),
    forbid(unsafe_code)
)]
#![cfg_attr(all(feature = "wasm-host", target_arch = "wasm32"), deny(unsafe_code))]
//! Optional common32 CPU VM. Digests identify bytes; only external host
//! trust and opaque session capabilities authorize programs and resumptions.
mod opcodes {
    include!("../generated/opcodes.rs");
}
pub use opcodes::*;
mod layout {
    include!("../generated/layout.rs");
}
pub use layout::*;
mod spec {
    include!("../generated/verifier.rs");
}
mod wire;
pub use wire::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ValueType {
    Any = 0,
    I32 = TYPE_I32,
    U32 = TYPE_U32,
    Bool = TYPE_BOOL,
}
impl ValueType {
    pub fn from_wire(v: u32) -> Option<Self> {
        match v {
            TYPE_I32 => Some(Self::I32),
            TYPE_U32 => Some(Self::U32),
            TYPE_BOOL => Some(Self::Bool),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperandKind {
    Zero,
    Read,
    Write,
    Constant,
    Region,
    Target,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Next,
    Halt,
    Jump,
    Branch,
    Forbidden,
}
#[derive(Clone, Copy, Debug)]
pub struct InstructionSpec {
    pub name: &'static str,
    pub operation: &'static str,
    pub value_type: ValueType,
    pub operands: [OperandKind; 3],
    pub types: [ValueType; 3],
    pub pops: usize,
    pub pushes: usize,
    pub writes: bool,
    pub set_zero: bool,
    pub implemented: bool,
    pub gpu_legal: bool,
    pub flow: Flow,
}
pub fn instruction_spec(op: u32) -> Option<InstructionSpec> {
    spec::instruction_spec(op)
}

mod runtime;
pub use runtime::*;
mod cpu_generated {
    include!("../generated/cpu.rs");
}
mod image;
pub use image::*;
#[cfg(feature = "source")]
pub mod source;
pub mod wgsl;

// Export attributes require an unsafe-code lint allowance in edition 2024.
// The bridge contains no unsafe blocks, raw pointers or unchecked memory access.
#[cfg(all(feature = "wasm-host", target_arch = "wasm32"))]
#[allow(unsafe_code)]
mod wasm;

#[cfg(all(feature = "source", feature = "wasm-host", target_arch = "wasm32"))]
compile_error!("common32-wasm-v1 must not contain the source compiler");
