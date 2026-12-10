//! Experimental scalar/resource compiler and checked elementwise WGSL emitter.
//! Local execution evidence does not establish target or language qualification.
//!
//! Native JIT and transactional REPL APIs require Unix descriptor/cache semantics
//! and are omitted on non-Unix targets, including `wasm32-unknown-unknown`.
//! Source checking, KIR, and checked LLVM emission remain exposed on those targets.
pub mod abi_errors;
pub mod ast;
pub mod check;
pub mod constructors;
pub mod diagnostics;
pub mod eval;
pub mod lexer;
pub mod octets;
pub mod parser;
pub mod source;
mod source_regions;
pub(crate) mod source_witness;
#[cfg(test)]
#[path = "../runtime/test_allocator.rs"]
pub(crate) mod test_allocator;
pub(crate) mod tool_process;
pub mod type_context;
pub mod web_doctor;

pub use check::CheckedProgram;
pub use source::{Diagnostic, Limits, Span};

pub fn compile(source: &str) -> Result<CheckedProgram, Diagnostic> {
    compile_with_limits(source, &Limits::default())
}

pub fn compile_with_limits(source: &str, limits: &Limits) -> Result<CheckedProgram, Diagnostic> {
    let tokens = lexer::lex(source, limits)?;
    let program = parser::parse(&tokens, limits)?;
    let mut checked = check::check(program, limits)?;
    checked.source_witness = Some(source_witness::SourceWitness::standalone_program(
        source,
        &checked,
        limits.max_source_bytes,
    )?);
    Ok(checked)
}

pub mod native;
pub(crate) mod partial_abi;

#[cfg(unix)]
pub mod jit;

#[cfg(unix)]
pub(crate) mod jit_incremental;
pub(crate) mod jit_metadata;
#[cfg(unix)]
pub(crate) mod jit_runtime;

pub mod ownership;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/shared_payload.rs"]
pub mod shared_payload;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
pub mod shared_payload_adapter;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/shared_ownership.rs"]
pub mod shared_runtime;
pub mod shared_source_types;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[path = "../runtime/task_runtime.rs"]
pub mod task_runtime;

#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_atomic.rs"]
pub mod cpu_atomic;
pub mod cpu_atomic_contract;
pub mod cpu_memory_model;

#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_domain.rs"]
pub mod cpu_domain;
#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
pub mod cpu_layout;
#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_output.rs"]
pub mod cpu_output;

#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_families.rs"]
pub mod cpu_families;
#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_storage.rs"]
pub mod cpu_storage;
#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
#[path = "../runtime/cpu_values.rs"]
pub mod cpu_values;

#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
pub mod reference_image;
#[cfg(all(
    not(target_family = "wasm"),
    target_has_atomic = "8",
    target_has_atomic = "32",
    target_has_atomic = "64",
    target_has_atomic = "ptr"
))]
pub mod reference_native;

pub mod tooling;

pub mod resources;
pub mod returned_loan_identity;

pub mod kir;

pub mod mlir;

pub mod const_eval;
pub mod macros;

pub mod c_abi;
pub mod cpu_target;

pub mod amdgpu;
pub mod gpu;
pub mod gpu_collective_dag;
pub mod gpu_collective_source;
pub mod gpu_collective_wgsl;
pub mod gpu_collectives;
pub mod gpu_histogram;
pub mod gpu_native_collective;
pub mod gpu_native_program_debug;
pub mod gpu_softmax;
pub mod gpu_structured;
pub mod gpu_tile;
pub mod gpu_tile_nvptx;
pub mod gpu_tile_opt_nvptx;
pub mod gpu_tile_plan;
pub mod gpu_tile_sched;
pub mod gpu_tile_tune;
pub mod gpu_transpose;
pub mod gpu_web_tile;

pub mod cuda;
pub mod hip;

pub mod digest;

pub mod modules;

pub mod package;
pub mod wasm_features;
pub mod wasm_shared;
pub mod web_dist;

pub mod protocol;

pub mod lsp;

#[cfg(target_os = "linux")]
pub mod acp;

#[cfg(unix)]
pub mod dap;

#[cfg(unix)]
pub mod repl;

pub mod infer;

pub mod effects;
pub mod generics;

pub(crate) mod dead_resources;
pub(crate) mod primitive;

/// Select an experimental language profile explicitly; existing compile APIs stay legacy.
pub fn compile_with_profile(
    source: &str,
    limits: &Limits,
    profile: check::LanguageProfile,
) -> Result<CheckedProgram, Diagnostic> {
    if matches!(
        profile,
        check::LanguageProfile::AnnotatedGenericsExperiment0
            | check::LanguageProfile::DataTypesExperiment0
            | crate::check::LanguageProfile::ActiveVariantsExperiment0
            | crate::check::LanguageProfile::TextVariantsExperiment0
            | check::LanguageProfile::TextBytesExperiment0
            | check::LanguageProfile::TextViewsExperiment0
            | check::LanguageProfile::TextViewsVariantsExperiment0
            | check::LanguageProfile::ReturnedLoansExperiment0
            | check::LanguageProfile::SharedOwnershipExperiment0
            | check::LanguageProfile::CpuConcurrencyExperiment0
    ) {
        return generics::compile_with_profile(
            source,
            limits,
            &generics::GenericLimits::default(),
            profile,
        );
    }
    let tokens = lexer::lex(source, limits)?;
    let program = parser::parse_with_profile(&tokens, limits, profile)?;
    let mut checked = check::check_with_profile(program, limits, profile)?;
    checked.source_witness = Some(source_witness::SourceWitness::standalone_program(
        source,
        &checked,
        limits.max_source_bytes,
    )?);
    Ok(checked)
}
