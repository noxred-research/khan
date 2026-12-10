//! Checked source for one whole-tensor u32 histogram (`tensor.histogram`).
//! The normative semantics are in `docs/spec/gpu.md` (histogram baseline): zero the
//! counts, require every index below the bin count and add one per index with
//! relaxed device atomics. An out-of-range index is a fault, never a modulo. This is
//! source authority for the native NVPTX target only; WGSL has no histogram target.
use crate::gpu::{Access, GpuType, Parameter};
use crate::gpu_collective_source::{Limits, MAX_REFERENCE_WORK, Opened, clamp_limits, open};
use crate::gpu_collectives::{self as host, Operation};
use crate::lexer::TokenKind;
use crate::source::{Diagnostic, Span};

/// Logical lengths and bin counts match the CUDA runtime's per-submission cap.
pub const MAX_LENGTH: u32 = 1_048_576;

/// Only `compile` constructs this immutable witness; the host semantics are a
/// consequence of the exact source bytes and explicit `length`/`bins` specialization.
#[derive(Debug)]
pub struct CheckedSource {
    source: Box<str>,
    source_sha256: String,
    kernel_name: String,
    parameters: [Parameter; 2],
    operation_span: Span,
    length: u32,
    bins: u32,
    semantics: host::CheckedProgram,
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
    /// Binding zero is the read-only index tensor; binding one is the initialized
    /// inout count tensor.
    pub fn parameters(&self) -> &[Parameter; 2] {
        &self.parameters
    }
    pub fn operation_span(&self) -> Span {
        self.operation_span
    }
    pub fn length(&self) -> u32 {
        self.length
    }
    pub fn bins(&self) -> u32 {
        self.bins
    }
    /// Read-only host semantics grants no reverse route to source authority.
    pub fn host_semantics(&self) -> &host::CheckedProgram {
        &self.semantics
    }
}

fn error(code: &'static str, message: &str, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}

/// Compile exactly `x y tensor.histogram` using the declared binding names.
/// `length` is the number of indices; `bins` is the number of counts. The source
/// cannot choose layouts; both tensors are contiguous rank one.
pub fn compile(
    source: &str,
    length: u32,
    bins: u32,
    limits: &Limits,
) -> Result<CheckedSource, Diagnostic> {
    if length > MAX_LENGTH || bins > MAX_LENGTH {
        return Err(error(
            "E0512",
            "histogram length/bin count exceeds target hard cap",
            Span::default(),
        ));
    }
    if limits.host.max_work > MAX_REFERENCE_WORK {
        return Err(error(
            "E0502",
            "histogram host work admission exceeds stress ceiling",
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
    if word != "tensor.histogram" {
        return Err(error(
            "E0503",
            "unsupported histogram source word",
            operation_span,
        ));
    }
    parser.expect(TokenKind::RBrace)?;
    if !parser.finished() {
        return Err(error(
            "E0500",
            "histogram source requires one complete kernel declaration",
            parser.span(),
        ));
    }
    let tensors = [(length, Access::Read), (bins, Access::InOut)]
        .into_iter()
        .enumerate()
        .map(|(index, (extent, access))| {
            Ok(host::TensorDesc::contiguous(
                index as u64 + 1,
                GpuType::U32,
                access,
                host::Shape::new(&[u64::from(extent)])?,
                true,
            ))
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    let semantics = host::verify(
        host::Program {
            tensors,
            steps: vec![host::Step {
                operation: Operation::Histogram {
                    input: 0,
                    output: 1,
                },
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
        operation_span,
        length,
        bins,
        semantics,
    })
}

/// Execute the compiler-produced checked CPU semantics, with the host evaluator's
/// transactional fault and output-invalidation rules.
pub fn evaluate(
    source: &CheckedSource,
    buffers: &mut [crate::gpu::StorageData],
) -> Result<host::Execution, host::ReferenceError> {
    host::evaluate(&source.semantics, buffers)
}
