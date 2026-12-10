//! Checked source for one mask-free, whole rank-one u32 modular collective.
//! This is not general structured GPU source or executable shared ownership.
//!
//! Raw host descriptions and elementwise GPU witnesses cannot mint source authority:
//! ```compile_fail
//! use khan::{gpu_collective_source as source, gpu_collectives as host};
//! let host = host::verify(host::Program { tensors: vec![], steps: vec![] },
//!                         &host::Limits::default()).unwrap();
//! source::emit(&host, &Default::default()).unwrap();
//! ```
//! ```compile_fail
//! use khan::{gpu, gpu_collective_source as source};
//! let kernel = gpu::compile("kernel k(inout y Buffer<u32>) { gpu.index 0u32 y store }",
//!                           &Default::default(), &Default::default()).unwrap();
//! source::emit(&kernel, &Default::default()).unwrap();
//! ```
//! ```compile_fail
//! use khan::gpu_collective_source::CheckedSource;
//! let forged = CheckedSource { source: "kernel forged() {}".into() };
//! ```
use crate::gpu::{self, Access, GpuLimits, GpuType, NumericMode, Parameter, ParameterKind};
use crate::gpu_collective_dag::{self as dag, CollectiveOperation};
use crate::gpu_collectives::{self as host, Operation, Reduction, Scan};
use crate::lexer::TokenKind;
use crate::parser::valid_identifier;
use crate::source::{Diagnostic, Span};

/// Opt-in reference admission ceiling for this bounded source bridge only.
/// The existing host verifier and its production defaults are unchanged.
pub const MAX_REFERENCE_WORK: u64 = 1_000_000_000;

/// Source/compiler caps and separate checked-host reference admission.
/// Increase `host.max_work` explicitly for stress cases; defaults stay unchanged.
/// GPU reference execution caps do not replace the host component's limits.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    pub gpu: GpuLimits,
    pub host: host::Limits,
}

/// Only `compile` constructs this immutable source witness. The checked host
/// program is a consequence of these exact source bytes, never a constructor input.
#[derive(Debug)]
pub struct CheckedSource {
    source: Box<str>,
    source_sha256: String,
    kernel_name: String,
    parameters: [Parameter; 2],
    operation: CollectiveOperation,
    operation_span: Span,
    semantics: host::CheckedProgram,
    max_artifact_bytes: usize,
}
impl CheckedSource {
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn source_sha256(&self) -> &str {
        &self.source_sha256
    }
    pub fn kernel_name(&self) -> &str {
        &self.kernel_name
    }
    /// Binding zero is read input; binding one is initialized inout output.
    pub fn parameters(&self) -> &[Parameter; 2] {
        &self.parameters
    }
    pub fn operation(&self) -> CollectiveOperation {
        self.operation
    }
    /// Exact byte span of the collective word, not a synthesized host location.
    pub fn operation_span(&self) -> Span {
        self.operation_span
    }
    pub fn logical_length(&self) -> u32 {
        self.semantics.tensors()[0].shape.elements() as u32
    }
    pub fn output_length(&self) -> u32 {
        self.semantics.tensors()[1].shape.elements() as u32
    }
    /// Read-only host semantics grants no reverse route to source authority.
    pub fn host_semantics(&self) -> &host::CheckedProgram {
        &self.semantics
    }
}
fn error(code: &'static str, message: &str, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// Parsed whole-tensor header: exactly in/inout `Buffer<u32>` bindings, both named
/// as operands, followed by one operation word. Shared by every source word in
/// this family so no word can loosen the binding contract.
pub(crate) struct Opened<'a> {
    pub(crate) parser: gpu::Parser<'a>,
    pub(crate) kernel_name: String,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) word: String,
    pub(crate) operation_span: Span,
}
/// Caller limits can narrow, but cannot remove the existing compiler's
/// source/token ceilings; the source witness copies bounded original bytes.
pub(crate) fn clamp_limits(limits: &Limits) -> GpuLimits {
    let mut gpu_limits = limits.gpu.clone();
    let defaults = crate::source::Limits::default();
    gpu_limits.source.max_source_bytes = gpu_limits
        .source
        .max_source_bytes
        .min(defaults.max_source_bytes);
    gpu_limits.source.max_tokens = gpu_limits.source.max_tokens.min(defaults.max_tokens);
    gpu_limits
}
pub(crate) fn open<'a>(
    source: &'a str,
    gpu_limits: &'a GpuLimits,
) -> Result<Opened<'a>, Diagnostic> {
    let mut parser = gpu::Parser::new(source, gpu_limits)?;
    let (kernel_name, parameters) = parser.header()?;
    if !valid_identifier(&kernel_name) || kernel_name.len() > 64 {
        return Err(error("E0501", "invalid GPU kernel name", Span::default()));
    }
    if parameters.len() != 2 {
        return Err(error(
            "E0503",
            "collective source requires exactly two storage bindings",
            parser.span(),
        ));
    }
    for (index, parameter) in parameters.iter().enumerate() {
        if !valid_identifier(&parameter.name)
            || parameter.name.len() > 64
            || (index == 1 && parameter.name == parameters[0].name)
        {
            return Err(error(
                "E0501",
                "invalid/duplicate GPU parameter",
                parameter.span,
            ));
        }
        let expected = ParameterKind::Storage {
            element: GpuType::U32,
            access: if index == 0 {
                Access::Read
            } else {
                Access::InOut
            },
        };
        if parameter.kind != expected {
            return Err(error(
                "E0503",
                "collective source requires ordered in/inout Buffer<u32> bindings",
                parameter.span,
            ));
        }
    }
    if gpu_limits.numeric_mode != NumericMode::PortableFinite {
        return Err(error(
            "E0503",
            "unsupported collective source numeric mode",
            parser.span(),
        ));
    }
    if gpu_limits.max_storage_bindings < 2
        || gpu_limits.max_instructions == 0
        || gpu_limits.source.max_stack_items < 2
    {
        return Err(error(
            "E0502",
            "collective source binding/instruction/stack budget exhausted",
            parser.span(),
        ));
    }
    for parameter in &parameters {
        let (word, span) = parser.atom()?;
        if word != parameter.name {
            return Err(error(
                "E0501",
                "collective operands must name the declared input then output",
                span,
            ));
        }
    }
    let (word, operation_span) = parser.atom()?;
    Ok(Opened {
        parser,
        kernel_name,
        parameters,
        word,
        operation_span,
    })
}

/// Compile exactly `x y tensor.reduce.add.wrap` or
/// `x y tensor.scan.exclusive.add.wrap` using declared binding names.
/// Logical length specializes rank-one contiguous shapes; source cannot set layouts.
pub fn compile(
    source: &str,
    logical_length: u32,
    limits: &Limits,
) -> Result<CheckedSource, Diagnostic> {
    if logical_length > dag::MAX_LOGICAL_LENGTH {
        return Err(error(
            "E0512",
            "collective source logical length exceeds target hard cap",
            Span::default(),
        ));
    }
    if limits.host.max_work > MAX_REFERENCE_WORK {
        return Err(error(
            "E0502",
            "collective source host work admission exceeds stress ceiling",
            Span::default(),
        ));
    }
    let gpu_limits = clamp_limits(limits);
    let Opened {
        mut parser,
        kernel_name,
        parameters,
        word,
        operation_span,
    } = open(source, &gpu_limits)?;
    let (operation, host_operation) = match word.as_str() {
        "tensor.reduce.add.wrap" => (
            CollectiveOperation::Reduce,
            Operation::Reduce {
                input: 0,
                output: 1,
                axis: 0,
                kind: Reduction::ModuloAdd,
            },
        ),
        "tensor.scan.exclusive.add.wrap" => (
            CollectiveOperation::Scan,
            Operation::ExclusiveScan {
                input: 0,
                output: 1,
                axis: 0,
                kind: Scan::ModuloAdd,
            },
        ),
        _ => {
            return Err(error(
                "E0503",
                "unsupported whole-tensor collective source word",
                operation_span,
            ));
        }
    };
    parser.expect(TokenKind::RBrace)?;
    if !parser.finished() {
        return Err(error(
            "E0500",
            "collective source requires one complete kernel declaration",
            parser.span(),
        ));
    }
    let output_length = if operation == CollectiveOperation::Reduce {
        1
    } else {
        logical_length
    };
    let tensors = [
        (logical_length, Access::Read),
        (output_length, Access::InOut),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (length, access))| {
        Ok(host::TensorDesc::contiguous(
            index as u64 + 1,
            GpuType::U32,
            access,
            host::Shape::new(&[u64::from(length)])?,
            true,
        ))
    })
    .collect::<Result<Vec<_>, Diagnostic>>()?;
    let semantics = host::verify(
        host::Program {
            tensors,
            steps: vec![host::Step {
                operation: host_operation,
                tile: host::TileShape::new(&[1])?,
                guard: host::Guard::Uniform,
                span: operation_span,
            }],
        },
        &limits.host,
    )?;
    let parameters: [Parameter; 2] = parameters.try_into().expect("checked two bindings");
    Ok(CheckedSource {
        source: source.into(),
        source_sha256: crate::digest::sha256_hex(source.as_bytes()),
        kernel_name,
        parameters,
        operation,
        operation_span,
        semantics,
        max_artifact_bytes: gpu_limits.max_artifact_bytes,
    })
}

/// Produce the existing sealed schema-2 DAG package without altering its ABI.
/// Package identity describes executable target semantics, not original source.
pub fn emit(
    source: &CheckedSource,
    limits: &dag::Limits,
) -> Result<dag::CollectiveDagArtifact, Diagnostic> {
    let mut limits = limits.clone();
    limits.max_artifact_bytes = limits.max_artifact_bytes.min(source.max_artifact_bytes);
    dag::emit(&source.semantics, &limits)
}

/// Check real binding descriptors through the existing DAG planner.
/// Compiler-local tensor IDs never assert device allocation identity.
pub fn plan(
    source: &CheckedSource,
    bindings: &[gpu::BindingDescriptor],
    launch: &gpu::LaunchLimits,
    limits: &dag::Limits,
) -> Result<dag::CollectivePlan, Diagnostic> {
    gpu::plan_collective_dag(&source.semantics, bindings, launch, limits)
}

/// Execute the compiler-produced checked CPU semantics, with exact buffer shapes
/// and the host evaluator's transactional failure/output-invalidation rules.
pub fn evaluate(
    source: &CheckedSource,
    buffers: &mut [gpu::StorageData],
) -> Result<host::Execution, host::ReferenceError> {
    host::evaluate(&source.semantics, buffers)
}
