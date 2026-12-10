//! Explicit finite-f32 rank-two transpose source and fixed WebGPU target.
//! Host descriptions, elementwise IR, and reflection cannot mint source authority.
//!
//! ```compile_fail
//! use khan::{gpu_transpose as transpose, gpu_collectives as host};
//! let checked = host::verify(host::Program { tensors: vec![], steps: vec![] },
//!                            &host::Limits::default()).unwrap();
//! transpose::emit(&checked, &Default::default()).unwrap();
//! ```
//! ```compile_fail
//! use khan::{gpu, gpu_transpose as transpose};
//! let checked = gpu::compile("kernel k(inout y Buffer<f32>) { gpu.index 0f32 y store }",
//!                            &Default::default(), &Default::default()).unwrap();
//! transpose::emit(&checked, &Default::default()).unwrap();
//! ```
//! ```compile_fail
//! use khan::gpu_transpose::CheckedSource;
//! let forged = CheckedSource { source: "kernel forged() {}".into() };
//! ```
//! ```compile_fail
//! use khan::gpu_transpose as transpose;
//! let checked = transpose::compile(
//!     "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
//!     2, 3, &Default::default()).unwrap();
//! let mut artifact = transpose::emit(&checked, &Default::default()).unwrap();
//! artifact.wgsl = "caller code";
//! ```
//! ```compile_fail
//! use khan::gpu_transpose as transpose;
//! let checked = transpose::compile(
//!     "kernel k(in x Buffer<f32>, inout y Buffer<f32>) { x y tensor.transpose }",
//!     2, 3, &Default::default()).unwrap();
//! let mut plan = transpose::emit(&checked, &Default::default()).unwrap().plan().clone();
//! plan.dispatch = [1, 1, 1];
//! ```
use crate::gpu::{
    self, Access, BindingDescriptor, GpuLimits, GpuType, LaunchLimits, NumericMode, Parameter,
    ParameterKind,
};
use crate::gpu_collectives::{self as host, Operation};
use crate::lexer::TokenKind;
use crate::parser::valid_identifier;
use crate::source::{Diagnostic, Span};

pub const PROFILE: &str = "transpose-f32-bits-w8-0";
pub const MAX_DIMENSION: u32 = 65_535 * 8;
pub const MAX_LOGICAL_LENGTH: u32 = 1_048_576;
pub const MAX_REFERENCE_WORK: u64 = 1_000_000_000;
const SHADER_MODULE: &str = include_str!("../web/shaders/transpose-f32-w8.mjs");
const SHARED_BYTES: u64 = 544;
const MAX_STORAGE_BYTES: u64 = 67_108_864;
const MAX_PHYSICAL_BYTES: u64 = 134_217_728;
const MAX_PHYSICAL_WORK: u64 = 16_777_216;
const MAX_ARTIFACT_BYTES: usize = 16_384;

/// Independent source/compiler and host-reference budgets; defaults are unchanged.
#[derive(Clone, Debug, Default)]
pub struct SourceLimits {
    pub gpu: GpuLimits,
    pub host: host::Limits,
}

/// Only compile constructs this witness, retaining exact original source identity.
#[derive(Debug)]
pub struct CheckedSource {
    source: Box<str>,
    source_sha256: String,
    kernel_name: String,
    parameters: [Parameter; 2],
    operation_span: Span,
    shape: [u32; 2],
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
    pub fn parameters(&self) -> &[Parameter; 2] {
        &self.parameters
    }
    pub fn operation_span(&self) -> Span {
        self.operation_span
    }
    pub fn shape(&self) -> [u32; 2] {
        self.shape
    }
    pub fn output_shape(&self) -> [u32; 2] {
        [self.shape[1], self.shape[0]]
    }
    pub fn logical_length(&self) -> u32 {
        self.semantics.tensors()[0].shape.elements() as u32
    }
    /// Read-only semantics has no reverse constructor into source authority.
    pub fn host_semantics(&self) -> &host::CheckedProgram {
        &self.semantics
    }
}

fn source_error(code: &'static str, message: &str, span: Span) -> Diagnostic {
    Diagnostic::new(code, message, span)
}
fn error(message: &str) -> Diagnostic {
    source_error("E0512", message, Span::default())
}
fn dimensions(rows: u32, columns: u32) -> Result<u32, Diagnostic> {
    let length = u64::from(rows) * u64::from(columns);
    if rows > MAX_DIMENSION || columns > MAX_DIMENSION || length > u64::from(MAX_LOGICAL_LENGTH) {
        return Err(error(
            "transpose dimensions/elements exceed fixed target hard caps",
        ));
    }
    Ok(length as u32)
}

/// Compile exactly `kernel name(in x Buffer<f32>, inout y Buffer<f32>)
/// { x y tensor.transpose }`, specialized by explicit rows and columns.
pub fn compile(
    source: &str,
    rows: u32,
    columns: u32,
    limits: &SourceLimits,
) -> Result<CheckedSource, Diagnostic> {
    dimensions(rows, columns)?;
    if limits.host.max_work > MAX_REFERENCE_WORK {
        return Err(source_error(
            "E0502",
            "transpose host work admission exceeds stress ceiling",
            Span::default(),
        ));
    }
    let mut gpu_limits = limits.gpu.clone();
    let defaults = crate::source::Limits::default();
    gpu_limits.source.max_source_bytes = gpu_limits
        .source
        .max_source_bytes
        .min(defaults.max_source_bytes);
    gpu_limits.source.max_tokens = gpu_limits.source.max_tokens.min(defaults.max_tokens);
    let mut parser = gpu::Parser::new(source, &gpu_limits)?;
    let (kernel_name, parameters) = parser.header()?;
    if !valid_identifier(&kernel_name) || kernel_name.len() > 64 {
        return Err(source_error(
            "E0501",
            "invalid GPU kernel name",
            Span::default(),
        ));
    }
    if parameters.len() != 2 {
        return Err(source_error(
            "E0503",
            "transpose requires exactly two storage bindings",
            parser.span(),
        ));
    }
    for (index, parameter) in parameters.iter().enumerate() {
        if !valid_identifier(&parameter.name)
            || parameter.name.len() > 64
            || (index == 1 && parameter.name == parameters[0].name)
        {
            return Err(source_error(
                "E0501",
                "invalid/duplicate GPU parameter",
                parameter.span,
            ));
        }
        let expected = ParameterKind::Storage {
            element: GpuType::F32,
            access: if index == 0 {
                Access::Read
            } else {
                Access::InOut
            },
        };
        if parameter.kind != expected {
            return Err(source_error(
                "E0503",
                "transpose requires ordered in/inout Buffer<f32> bindings",
                parameter.span,
            ));
        }
    }
    if gpu_limits.numeric_mode != NumericMode::PortableFinite {
        return Err(source_error(
            "E0503",
            "unsupported transpose numeric mode",
            parser.span(),
        ));
    }
    if gpu_limits.max_storage_bindings < 2
        || gpu_limits.max_instructions == 0
        || gpu_limits.source.max_stack_items < 2
    {
        return Err(source_error(
            "E0502",
            "transpose binding/instruction/stack budget exhausted",
            parser.span(),
        ));
    }
    for parameter in &parameters {
        let (word, span) = parser.atom()?;
        if word != parameter.name {
            return Err(source_error(
                "E0501",
                "transpose operands must name declared input then output",
                span,
            ));
        }
    }
    let (word, operation_span) = parser.atom()?;
    if word != "tensor.transpose" {
        return Err(source_error(
            "E0503",
            "unsupported transpose source word",
            operation_span,
        ));
    }
    parser.expect(TokenKind::RBrace)?;
    if !parser.finished() {
        return Err(source_error(
            "E0500",
            "transpose requires one complete kernel declaration",
            parser.span(),
        ));
    }
    let input_shape = host::Shape::new(&[u64::from(rows), u64::from(columns)])?;
    let output_shape = host::Shape::new(&[u64::from(columns), u64::from(rows)])?;
    let semantics = host::verify(
        host::Program {
            tensors: vec![
                host::TensorDesc::contiguous(1, GpuType::F32, Access::Read, input_shape, true),
                host::TensorDesc::contiguous(2, GpuType::F32, Access::InOut, output_shape, true),
            ],
            steps: vec![host::Step {
                operation: Operation::Transpose {
                    input: 0,
                    output: 1,
                    permutation: vec![1, 0],
                },
                tile: host::TileShape::new(&[8, 8])?,
                guard: host::Guard::Bounds,
                span: operation_span,
            }],
        },
        &limits.host,
    )?;
    Ok(CheckedSource {
        source: source.into(),
        source_sha256: crate::digest::sha256_hex(source.as_bytes()),
        kernel_name,
        parameters: parameters.try_into().expect("checked two bindings"),
        operation_span,
        shape: [rows, columns],
        semantics,
        max_artifact_bytes: gpu_limits.max_artifact_bytes,
    })
}

/// Caller caps only narrow the fixed profile, never its executable identity.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_rows: u32,
    pub max_columns: u32,
    pub max_logical_length: u32,
    pub max_workgroup_storage_bytes: u64,
    pub max_storage_binding_bytes: u64,
    pub max_workgroups_per_dimension: u32,
    pub max_passes: usize,
    /// Job-private resources, excluding the two public typed buffers.
    pub max_resources: usize,
    pub max_work: u64,
    pub max_private_bytes: u64,
    pub max_total_bytes: u64,
    pub max_artifact_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rows: MAX_DIMENSION,
            max_columns: MAX_DIMENSION,
            max_logical_length: MAX_LOGICAL_LENGTH,
            max_workgroup_storage_bytes: SHARED_BYTES,
            max_storage_binding_bytes: MAX_STORAGE_BYTES,
            max_workgroups_per_dimension: 65_535,
            max_passes: 1,
            max_resources: 4,
            max_work: MAX_PHYSICAL_WORK,
            max_private_bytes: MAX_PHYSICAL_BYTES,
            max_total_bytes: MAX_PHYSICAL_BYTES,
            max_artifact_bytes: MAX_ARTIFACT_BYTES,
        }
    }
}

/// Checked schedule arithmetic, not ownership of a caller's device allocation.
#[derive(Clone, Debug)]
pub struct TransposePlan {
    shape: [u32; 2],
    logical_length: u32,
    dispatch: [u32; 3],
    physical_work: u64,
    private_peak_bytes: u64,
    private_resources: u32,
    total_physical_bytes: u64,
}
impl TransposePlan {
    pub fn shape(&self) -> [u32; 2] {
        self.shape
    }
    pub fn output_shape(&self) -> [u32; 2] {
        [self.shape[1], self.shape[0]]
    }
    pub fn logical_length(&self) -> u32 {
        self.logical_length
    }
    pub fn dispatch(&self) -> [u32; 3] {
        self.dispatch
    }
    pub fn physical_work(&self) -> u64 {
        self.physical_work
    }
    pub fn private_peak_bytes(&self) -> u64 {
        self.private_peak_bytes
    }
    pub fn private_resources(&self) -> u32 {
        self.private_resources
    }
    pub fn total_physical_bytes(&self) -> u64 {
        self.total_physical_bytes
    }
    /// Device faults minimize source-linear index, not host traversal order.
    /// Every non-sentinel key outside the source extent is a protocol error.
    pub fn decode_fault(&self, key: u32) -> Result<Option<host::Fault>, Diagnostic> {
        if key == u32::MAX {
            return Ok(None);
        }
        if key >= self.logical_length {
            return Err(error("transpose fault key outside logical source extent"));
        }
        Ok(Some(host::Fault {
            operation: 0,
            logical_index: u64::from(key),
            phase: "transpose_input",
            kind: host::FaultKind::NonFinite,
        }))
    }
}

fn schedule(
    source: &CheckedSource,
    launch: &LaunchLimits,
    limits: &Limits,
) -> Result<TransposePlan, Diagnostic> {
    let [rows, columns] = source.shape;
    let length = dimensions(rows, columns)?;
    let bytes = u64::from(length) * 4;
    if rows > limits.max_rows.min(MAX_DIMENSION)
        || columns > limits.max_columns.min(MAX_DIMENSION)
        || length > limits.max_logical_length.min(MAX_LOGICAL_LENGTH)
        || limits.max_workgroup_storage_bytes < SHARED_BYTES
        || bytes.max(4) > limits.max_storage_binding_bytes.min(MAX_STORAGE_BYTES)
        || bytes.max(4) > launch.max_storage_binding_bytes
        || bytes.max(16) > launch.max_buffer_bytes
    {
        return Err(error(
            "transpose shape/shared/storage/buffer limit exceeded",
        ));
    }
    let maximum = launch
        .max_workgroups_per_dimension
        .min(limits.max_workgroups_per_dimension)
        .min(65_535);
    // Empty jobs still create a pipeline requiring baseline dimension capacity.
    if maximum == 0 {
        return Err(error("transpose workgroup dimension limit exceeded"));
    }
    let dispatch = if length == 0 {
        [0, 0, 0]
    } else {
        [
            gpu::checked_dispatch_groups(columns, 8, maximum)?,
            gpu::checked_dispatch_groups(rows, 8, maximum)?,
            1,
        ]
    };
    let physical_work = u64::from(dispatch[0]) * u64::from(dispatch[1]) * 64;
    let private_peak_bytes = if length == 0 { 0 } else { bytes + 24 };
    let private_resources = if length == 0 { 0 } else { 4 };
    let total_physical_bytes = bytes * 2 + private_peak_bytes;
    if usize::from(length != 0) > limits.max_passes.min(1)
        || private_resources as usize > limits.max_resources.min(4)
        || physical_work > limits.max_work.min(MAX_PHYSICAL_WORK)
        || private_peak_bytes > limits.max_private_bytes.min(MAX_PHYSICAL_BYTES)
        || total_physical_bytes > limits.max_total_bytes.min(MAX_PHYSICAL_BYTES)
        || total_physical_bytes > launch.max_total_bytes
    {
        return Err(error(
            "transpose pass/resource/work/private/total budget exceeded",
        ));
    }
    Ok(TransposePlan {
        shape: [rows, columns],
        logical_length: length,
        dispatch,
        physical_work,
        private_peak_bytes,
        private_resources,
        total_physical_bytes,
    })
}

/// Check complete exact descriptor extents, initialization and disjoint identities,
/// including empty jobs. Descriptors assert layout, not owned GPUBuffer authority.
pub fn plan(
    source: &CheckedSource,
    bindings: &[BindingDescriptor],
    launch: &LaunchLimits,
    limits: &Limits,
) -> Result<TransposePlan, Diagnostic> {
    if bindings.len() != 2
        || launch.min_storage_offset_alignment == 0
        || !launch.min_storage_offset_alignment.is_power_of_two()
    {
        return Err(error("transpose binding count/storage alignment mismatch"));
    }
    let plan = schedule(source, launch, limits)?;
    for (index, binding) in bindings.iter().enumerate() {
        let (bytes, end) = gpu::checked_binding_extent(binding)?;
        if !binding.initialized
            || binding.element_count != u64::from(plan.logical_length)
            || binding.byte_offset != 0
            || binding.byte_length != bytes
            || end > binding.byte_length
            || binding.byte_length % 4 != 0
            || bytes > launch.max_storage_binding_bytes
            || binding.byte_length > launch.max_buffer_bytes
            || (index == 1 && binding.identity == bindings[0].identity)
        {
            return Err(error(
                "transpose binding alias/initialization/extent/alignment/limit mismatch",
            ));
        }
    }
    Ok(plan)
}

/// Immutable fixed-code package; only emit constructs it from source authority.
#[derive(Clone, Debug)]
pub struct TransposeArtifact {
    plan: TransposePlan,
    wgsl: &'static str,
    reflection: String,
    package: Vec<u8>,
    sha256: String,
}
impl TransposeArtifact {
    pub fn plan(&self) -> &TransposePlan {
        &self.plan
    }
    pub fn wgsl(&self) -> &str {
        self.wgsl
    }
    pub fn reflection(&self) -> &str {
        &self.reflection
    }
    pub fn package_bytes(&self) -> &[u8] {
        &self.package
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

fn reflection(plan: &TransposePlan) -> String {
    let [rows, columns] = plan.shape;
    let length = plan.logical_length;
    let [dx, dy, dz] = plan.dispatch;
    let bytes = u64::from(length) * 4;
    let physical_work = plan.physical_work;
    let private = plan.private_peak_bytes;
    let resources = plan.private_resources;
    let total = plan.total_physical_bytes;
    let buffer = bytes.max(16);
    let storage = bytes.max(4);
    let groups = dx.max(dy).max(1);
    format!(
        concat!(
            "{{\"profile\":\"{PROFILE}\",\"elementType\":\"f32\",",
            "\"shape\":[{rows},{columns}],\"outputShape\":[{columns},{rows}],",
            "\"logicalLength\":{length},\"entryPoint\":\"khan_transpose\",",
            "\"workgroupSize\":[8,8,1],\"dispatch\":[{dx},{dy},{dz}],\"sharedBytes\":544,",
            "\"bindings\":[{{\"binding\":0,\"role\":\"input\",\"access\":\"read\"}},",
            "{{\"binding\":1,\"role\":\"output\",\"access\":\"read_write\"}},",
            "{{\"binding\":2,\"role\":\"fault\",\"access\":\"read_write\"}},",
            "{{\"binding\":3,\"role\":\"params\",\"access\":\"uniform\"}}],",
            "\"uniformWords\":[{rows},{columns},0,0],",
            "\"fault\":{{\"kind\":\"collective-fault-min-site-0\",\"initialValue\":4294967295,",
            "\"sites\":[{{\"id\":0,\"phase\":\"transpose_input\",\"kind\":\"non-finite\"}}],",
            "\"keyCount\":{length},\"decoder\":\"key=logical-source-index\",",
            "\"completion\":\"queue-then-fault-readback\",\"failedOutputs\":\"all-invalid\"}},",
            "\"physicalWork\":{physical_work},\"privatePeakBytes\":{private},",
            "\"privateResources\":{resources},\"totalPhysicalBytes\":{total},",
            "\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":8,\"maxComputeWorkgroupSizeY\":8,",
            "\"maxComputeWorkgroupSizeZ\":1,\"maxComputeInvocationsPerWorkgroup\":64,",
            "\"maxComputeWorkgroupStorageSize\":544,\"maxStorageBuffersPerShaderStage\":3,",
            "\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,",
            "\"maxBindingsPerBindGroup\":4,\"maxBufferSize\":{buffer},",
            "\"maxStorageBufferBindingSize\":{storage},\"maxComputeWorkgroupsPerDimension\":{groups}}}}}"
        ),
        PROFILE = PROFILE,
        rows = rows,
        columns = columns,
        length = length,
        dx = dx,
        dy = dy,
        dz = dz,
        physical_work = physical_work,
        private = private,
        resources = resources,
        total = total,
        buffer = buffer,
        storage = storage,
        groups = groups
    )
}

/// Emit canonical UTF-8 JSON plus newline and the parent's exact raw shader literal.
/// Original source names/digest stay in the witness, not executable package identity.
pub fn emit(source: &CheckedSource, limits: &Limits) -> Result<TransposeArtifact, Diagnostic> {
    let bytes = u64::from(source.logical_length()) * 4;
    let bindings = [1, 2].map(|identity| BindingDescriptor {
        identity,
        element_count: u64::from(source.logical_length()),
        byte_length: bytes,
        byte_offset: 0,
        initialized: true,
    });
    let launch = LaunchLimits {
        max_total_bytes: MAX_PHYSICAL_BYTES,
        ..LaunchLimits::default()
    };
    let plan = plan(source, &bindings, &launch, limits)?;
    let (_, body) = SHADER_MODULE
        .split_once("export const TRANSPOSE_F32_W8 = String.raw`")
        .ok_or_else(|| error("fixed transpose shader declaration mismatch"))?;
    let wgsl = body
        .strip_suffix("`;\n")
        .ok_or_else(|| error("fixed transpose shader terminator mismatch"))?;
    let reflection = reflection(&plan);
    let package = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-transpose-package\",\"reflection\":{reflection},\"wgsl\":{}}}\n",
        gpu::json(wgsl)
    );
    if package.len()
        > limits
            .max_artifact_bytes
            .min(source.max_artifact_bytes)
            .min(MAX_ARTIFACT_BYTES)
    {
        return Err(error("transpose artifact byte budget exceeded"));
    }
    let package = package.into_bytes();
    let sha256 = crate::digest::sha256_hex(&package);
    Ok(TransposeArtifact {
        plan,
        wgsl,
        reflection,
        package,
        sha256,
    })
}

/// Execute existing transactional checked-host semantics, not a device fallback.
/// Host traversal's first nonfinite fault can differ from the device minimum key.
pub fn evaluate(
    source: &CheckedSource,
    buffers: &mut [gpu::StorageData],
) -> Result<host::Execution, host::ReferenceError> {
    host::evaluate(&source.semantics, buffers)
}
