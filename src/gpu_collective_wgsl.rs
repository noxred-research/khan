//! Experimental target component, not collective source admission or device qualification.
//! Only one checked u32 modulo-add workgroup reduction is admitted.
use crate::gpu::{
    Access, BinaryOp, CheckedKernel, GpuArtifact, GpuType, OperationKind, ParameterKind, Scalar,
};
use crate::gpu_collectives::{CheckedProgram, Guard, Operation, Reduction};
use crate::source::{Diagnostic, Span};
use std::fmt::Write;

pub const PROFILE: &str = "modulo-add-u32-w64-0";
const SHADER_MODULE: &str = include_str!("../web/shaders/collective-u32-w64.mjs");
const LIMITS_JSON: &str = "{\"maxComputeWorkgroupSizeX\":64,\"maxComputeInvocationsPerWorkgroup\":64,\"maxComputeWorkgroupStorageSize\":512,\"maxStorageBuffersPerShaderStage\":5,\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,\"maxBindingsPerBindGroup\":6}";

/// Target-specific admission caps; these never widen the fixed profile.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_logical_length: u32,
    pub max_workgroup_storage_bytes: u64,
    pub max_storage_binding_bytes: u64,
    pub max_artifact_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_logical_length: 64,
            max_workgroup_storage_bytes: 512,
            max_storage_binding_bytes: 256,
            max_artifact_bytes: 16_384,
        }
    }
}

/// Immutable package minted only after exact target-subset admission.
#[derive(Clone, Debug)]
pub struct CollectiveArtifact {
    wgsl: &'static str,
    reflection: String,
    package: Vec<u8>,
    sha256: String,
    logical_length: u32,
}
impl CollectiveArtifact {
    pub fn wgsl(&self) -> &str {
        self.wgsl
    }
    pub fn reflection(&self) -> &str {
        &self.reflection
    }
    pub fn package_bytes(&self) -> &[u8] {
        &self.package
    }
    /// Digest covers the entire UTF-8 JSON package, including its exact shader.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn logical_length(&self) -> u32 {
        self.logical_length
    }
}
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("E0511", message, Span::default())
}
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 128);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                write!(out, "\\u{:04x}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Consume the CPU witness only as a prerequisite; independently admit every target role.
/// Tensor IDs must be input=0, mask=1, aggregate=2, aggregate-validity=3.
pub fn emit(program: &CheckedProgram, limits: &Limits) -> Result<CollectiveArtifact, Diagnostic> {
    if program.tensors().len() != 4 || program.steps().len() != 1 {
        return Err(error(
            "collective target requires exactly four tensors and one step",
        ));
    }
    let step = &program.steps()[0];
    if !matches!(
        step.operation,
        Operation::WorkgroupReduce {
            input: 0,
            valid: 1,
            output: 2,
            output_valid: 3,
            width: 64,
            kind: Reduction::ModuloAdd,
        }
    ) || !matches!(step.guard, Guard::Uniform | Guard::Bounds)
        || step.tile.extents() != [64]
    {
        return Err(error(
            "unsupported collective target operation, roles, guard or tile",
        ));
    }
    let length = program.tensors()[0].shape.elements();
    if length > 64
        || length > u64::from(limits.max_logical_length)
        || limits.max_workgroup_storage_bytes < 512
        || length * 4 > limits.max_storage_binding_bytes
    {
        return Err(error(
            "collective target extent, scratch or storage limit exceeded",
        ));
    }
    for (index, tensor) in program.tensors().iter().enumerate() {
        if tensor.element != GpuType::U32
            || tensor.shape.rank() != 1
            || tensor.shape.elements() != length
            || tensor.strides != [1]
            || tensor.offset != 0
            || tensor.storage_elements != length
            || !tensor.initialized
            || tensor.access
                != if index < 2 {
                    Access::Read
                } else {
                    Access::InOut
                }
            || program.tensors()[..index]
                .iter()
                .any(|other| other.identity == tensor.identity)
        {
            return Err(error(
                "collective target requires disjoint initialized contiguous rank-one u32 roles",
            ));
        }
    }
    // The shared file is deliberately a single raw literal, with no interpolation or escapes.
    let wgsl = SHADER_MODULE
        .split_once("String.raw`")
        .and_then(|(_, body)| body.strip_suffix("`;\n"))
        .ok_or_else(|| error("fixed collective shader source wrapper mismatch"))?;
    let reflection = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-wgsl-collective\",\"profile\":\"{PROFILE}\",\"entryPoint\":\"khan_collective_u32_w64\",\"logicalLength\":{length},\"workgroupSize\":[64,1,1],\"passes\":1,\"scratchBytes\":512,\"bindings\":[\"input-u32-read\",\"mask-u32-read\",\"aggregate-u32-read-write\",\"aggregate-valid-u32-read-write\",\"private-uniform-16\",\"private-atomic-fault-4\"],\"requiredLimits\":{LIMITS_JSON},\"faultProtocol\":{{\"kind\":\"collective-fault-min-site-0\",\"binding\":5,\"initialValue\":4294967295,\"pass\":0,\"site\":0,\"class\":\"NonCanonicalMask\",\"key\":\"logical-index\",\"keyCount\":{length},\"completion\":\"queue-then-fault-readback\",\"failedOutputs\":\"all-invalid\"}},\"numericContract\":\"u32-modulo-2^32-fixed-adjacent-tree\",\"aliasPolicy\":\"all-bindings-disjoint\",\"zeroLength\":\"validate-no-dispatch-no-allocation\"}}"
    );
    let package = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-collective-package\",\"reflection\":{reflection},\"wgsl\":{}}}\n",
        json_string(wgsl)
    ).into_bytes();
    if package.len() > limits.max_artifact_bytes {
        return Err(error("collective package byte budget exceeded"));
    }
    let sha256 = crate::digest::sha256_hex(&package);
    Ok(CollectiveArtifact {
        wgsl,
        reflection,
        package,
        sha256,
        logical_length: length as u32,
    })
}

/// Whole-tensor u32 histogram (`tensor.histogram`): the Proposed WGSL target. Same count
/// semantics and minimum-failing-index fault rule as the NVPTX lowering (`docs/spec/gpu.md`).
pub const HISTOGRAM_PROFILE: &str = "histogram-u32-w64-0";
const HISTOGRAM_SHADER_MODULE: &str = include_str!("../web/shaders/histogram-u32-w64.mjs");
const HISTOGRAM_LIMITS_JSON: &str = "{\"maxComputeWorkgroupSizeX\":64,\"maxComputeInvocationsPerWorkgroup\":64,\"maxStorageBuffersPerShaderStage\":3,\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,\"maxBindingsPerBindGroup\":4}";
/// Logical lengths and bin counts match the native cap and keep every dispatch inside 65,535 workgroups.
pub const HISTOGRAM_MAX_EXTENT: u64 = 1_048_576;

/// Immutable histogram package minted only after exact target-subset admission.
#[derive(Clone, Debug)]
pub struct HistogramArtifact {
    wgsl: &'static str,
    reflection: String,
    package: Vec<u8>,
    sha256: String,
    length: u32,
    bins: u32,
}
impl HistogramArtifact {
    pub fn wgsl(&self) -> &str {
        self.wgsl
    }
    pub fn reflection(&self) -> &str {
        &self.reflection
    }
    /// Canonical UTF-8 JSON package: reflection plus the exact shader, one trailing newline.
    pub fn package_bytes(&self) -> &[u8] {
        &self.package
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn length(&self) -> u32 {
        self.length
    }
    pub fn bins(&self) -> u32 {
        self.bins
    }
}

/// Admit exactly the checked `Operation::Histogram { input: 0, output: 1 }` program over two
/// disjoint initialized contiguous rank-one u32 tensors (read indices, inout counts).
pub fn emit_histogram(
    program: &CheckedProgram,
    limits: &Limits,
) -> Result<HistogramArtifact, Diagnostic> {
    if program.tensors().len() != 2 || program.steps().len() != 1 {
        return Err(error(
            "histogram target requires exactly two tensors and one step",
        ));
    }
    let step = &program.steps()[0];
    if !matches!(
        step.operation,
        Operation::Histogram {
            input: 0,
            output: 1
        }
    ) || !matches!(step.guard, Guard::Uniform | Guard::Bounds)
    {
        return Err(error(
            "unsupported histogram target operation, roles or guard",
        ));
    }
    let [indices, counts] = [&program.tensors()[0], &program.tensors()[1]];
    for (tensor, access) in [(indices, Access::Read), (counts, Access::InOut)] {
        if tensor.element != GpuType::U32
            || tensor.shape.rank() != 1
            || tensor.strides != [1]
            || tensor.offset != 0
            || tensor.storage_elements != tensor.shape.elements()
            || !tensor.initialized
            || tensor.access != access
            || tensor.shape.elements() > HISTOGRAM_MAX_EXTENT
        {
            return Err(error(
                "histogram target requires disjoint initialized contiguous rank-one u32 roles within the extent cap",
            ));
        }
    }
    if indices.identity == counts.identity {
        return Err(error("histogram roles must be disjoint"));
    }
    let (length, bins) = (indices.shape.elements(), counts.shape.elements());
    let wgsl = HISTOGRAM_SHADER_MODULE
        .split_once("String.raw`")
        .and_then(|(_, body)| body.strip_suffix("`;\n"))
        .ok_or_else(|| error("fixed histogram shader source wrapper mismatch"))?;
    let reflection = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-wgsl-histogram\",\"profile\":\"{HISTOGRAM_PROFILE}\",\"entryPoint\":\"khan_histogram_u32_w64\",\"logicalLength\":{length},\"binCount\":{bins},\"workgroupSize\":[64,1,1],\"dispatch\":{{\"groupsX\":{}}},\"bindings\":[\"indices-u32-read\",\"counts-u32-atomic-read-write\",\"private-uniform-16\",\"private-atomic-fault-4\"],\"requiredLimits\":{HISTOGRAM_LIMITS_JSON},\"faultProtocol\":{{\"kind\":\"histogram-min-index-0\",\"binding\":3,\"initialValue\":4294967295,\"class\":\"BinOutOfRange\",\"key\":\"logical-index\",\"keyCount\":{length},\"completion\":\"queue-then-fault-readback\",\"failedOutputs\":\"all-invalid\"}},\"zeroFill\":\"device-clear-before-count\",\"numericContract\":\"u32-count-exact-below-2^32\",\"aliasPolicy\":\"all-bindings-disjoint\",\"zeroLength\":\"clear-only-when-bins-nonzero-else-no-dispatch\"}}",
        length.div_ceil(64)
    );
    let package = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-histogram-package\",\"reflection\":{reflection},\"wgsl\":{}}}\n",
        json_string(wgsl)
    )
    .into_bytes();
    if package.len() > limits.max_artifact_bytes {
        return Err(error("histogram package byte budget exceeded"));
    }
    let sha256 = crate::digest::sha256_hex(&package);
    Ok(HistogramArtifact {
        wgsl,
        reflection,
        package,
        sha256,
        length: length as u32,
        bins: bins as u32,
    })
}

/// ABI of an elementwise kernel that uses `gpu.atomic.add` (Proposed `elementwise-atomic-add-0`). It is distinct
/// from `elementwise-wgsl-0` so a consumer that does not know atomic bindings refuses the package instead of
/// applying the logical-length extent rule to a binding whose extent is independent of it.
pub const ATOMIC_KERNEL_ABI: &str = "elementwise-atomic-wgsl-0";

fn wgsl_literal(value: Scalar) -> String {
    match value {
        Scalar::F32(v) => format!("bitcast<f32>(0x{:08x}u)", v.to_bits()),
        Scalar::I32(v) => format!("bitcast<i32>(0x{:08x}u)", v as u32),
        Scalar::U32(v) => format!("{v}u"),
        Scalar::Bool(v) => v.to_string(),
    }
}

fn wgsl_operator(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add | BinaryOp::WrapAdd => "+",
        BinaryOp::Sub | BinaryOp::WrapSub => "-",
        BinaryOp::Mul | BinaryOp::WrapMul => "*",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
    }
}

/// Lower a checked kernel that uses `gpu.atomic.add` to WGSL: atomic bindings become `array<atomic<u32|i32>>`,
/// each atomic add is preceded by an `arrayLength` check that records the invocation index in the fault word
/// (`atomicMin`) and ends the invocation, and atomic bindings are exempt from the per-lane shortness guard.
/// Same Proposed semantics as the NVPTX lowering (`docs/spec/gpu.md`): relaxed modulo-2^32 add, no old value,
/// minimum failing invocation index, every output invalid after a fault.
pub fn emit_atomic_kernel(
    kernel: &CheckedKernel,
    source_name: &str,
) -> Result<GpuArtifact, Diagnostic> {
    let refuse = |message: &str| Diagnostic::new("E0503", message, Span::default());
    if source_name.len() > 65536 {
        return Err(Diagnostic::new(
            "E0502",
            "private source name budget exhausted",
            Span::default(),
        ));
    }
    let ir = kernel.ir();
    let atomic = kernel.atomic_bindings();
    if atomic.is_empty() {
        return Err(refuse("atomic WGSL lowering requires gpu.atomic.add"));
    }
    let scalars: Vec<_> = ir
        .parameters
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p.kind {
            ParameterKind::Scalar(t) => Some((i, p, t)),
            _ => None,
        })
        .collect();
    let storage: Vec<_> = ir
        .parameters
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p.kind {
            ParameterKind::Storage { element, access } => Some((i, p, element, access)),
            _ => None,
        })
        .collect();
    let slot = |parameter: usize| storage.iter().position(|(i, ..)| *i == parameter);
    let scalar_slot = |parameter: usize| scalars.iter().position(|(i, ..)| *i == parameter);
    for (index, _, element, access) in &storage {
        if atomic.contains(index)
            && (!matches!(element, GpuType::U32 | GpuType::I32) || *access != Access::InOut)
        {
            return Err(refuse(
                "atomic WGSL bindings must be inout u32 or i32 storage",
            ));
        }
    }
    let wire = |ty: GpuType| {
        if ty == GpuType::Bool {
            "u32"
        } else {
            ty.name()
        }
    };
    let entry = format!(
        "khan_kernel_{}",
        ir.name
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let workgroup = kernel.schedule().workgroup_size;
    let mut wgsl = String::from(
        "// Experimental Khan elementwise-atomic-wgsl-0; no browser qualification implied.\nstruct Params {\n  @align(16) length: u32,\n",
    );
    for (i, (_, _, ty)) in scalars.iter().enumerate() {
        wgsl.push_str(&format!("  p{i}: {},\n", wire(*ty)));
    }
    wgsl.push_str("}\n");
    for (i, (parameter, _, ty, access)) in storage.iter().enumerate() {
        let element = if atomic.contains(parameter) {
            format!("atomic<{}>", ty.name())
        } else {
            ty.name().to_owned()
        };
        wgsl.push_str(&format!(
            "@group(0) @binding({i}) var<storage, {}> b{i}: array<{element}>;\n",
            if *access == Access::Read {
                "read"
            } else {
                "read_write"
            },
        ));
    }
    let (uniform, fault) = (storage.len(), storage.len() + 1);
    wgsl.push_str(&format!(
        "@group(0) @binding({uniform}) var<uniform> params: Params;\n@group(0) @binding({fault}) var<storage, read_write> fault: atomic<u32>;\n@compute @workgroup_size({workgroup}, 1, 1)\nfn {entry}(@builtin(global_invocation_id) id: vec3<u32>) {{\n  let i = id.x;\n  if (i >= params.length) {{ return; }}\n"
    ));
    let guard = storage
        .iter()
        .enumerate()
        .filter(|(_, (parameter, ..))| !atomic.contains(parameter))
        .map(|(i, _)| format!("i >= arrayLength(&b{i})"))
        .collect::<Vec<_>>()
        .join(" || ");
    if !guard.is_empty() {
        wgsl.push_str(&format!(
            "  if ({guard}) {{\n    _ = atomicMin(&fault, i);\n    return;\n  }}\n"
        ));
    }
    let types = kernel.value_types();
    let mut map = Vec::new();
    let mut generated_line = wgsl.bytes().filter(|b| *b == b'\n').count() + 1;
    for (id, op) in ir.operations.iter().enumerate() {
        let expression = match &op.kind {
            OperationKind::Constant(v) => wgsl_literal(*v),
            OperationKind::Parameter(p) => {
                let n = scalar_slot(*p).ok_or_else(|| refuse("scalar parameter has no slot"))?;
                if types[id] == Some(GpuType::Bool) {
                    format!("params.p{n} != 0u")
                } else {
                    format!("params.p{n}")
                }
            }
            OperationKind::Index => "i".into(),
            OperationKind::Load { binding, index } => {
                let n = slot(*binding).ok_or_else(|| refuse("load of an unknown binding"))?;
                format!("b{n}[v{index}]")
            }
            OperationKind::Binary { op, left, right } => {
                format!("v{left} {} v{right}", wgsl_operator(*op))
            }
            OperationKind::Select {
                otherwise,
                selected,
                condition,
            } => format!("select(v{otherwise}, v{selected}, v{condition})"),
            OperationKind::Store {
                binding,
                index,
                value,
            } => {
                let n = slot(*binding).ok_or_else(|| refuse("store to an unknown binding"))?;
                format!("b{n}[v{index}] = v{value}")
            }
            OperationKind::AtomicAdd {
                binding,
                index,
                value,
            } => {
                let n = slot(*binding).ok_or_else(|| refuse("atomic add to an unknown binding"))?;
                format!(
                    "if (v{index} >= arrayLength(&b{n})) {{\n    _ = atomicMin(&fault, i);\n    return;\n  }}\n  _ = atomicAdd(&b{n}[v{index}], v{value})"
                )
            }
            OperationKind::Unsupported(_) => {
                return Err(refuse("verified target excludes unsupported instructions"));
            }
        };
        let statement = match types[id] {
            Some(ty) => format!("  let v{id}: {} = {expression};\n", ty.name()),
            None => format!("  {expression};\n"),
        };
        wgsl.push_str(&statement);
        map.push(format!(
            "{{\"generatedLine\":{generated_line},\"sourceStart\":{},\"sourceEnd\":{}}}",
            op.span.start, op.span.end
        ));
        generated_line += statement.bytes().filter(|b| *b == b'\n').count();
        if wgsl.len() > kernel.artifact_limit() {
            return Err(Diagnostic::new(
                "E0502",
                "WGSL artifact byte budget exhausted",
                op.span,
            ));
        }
    }
    wgsl.push_str("}\n");
    let mut bindings = Vec::new();
    for (i, (parameter, p, ty, access)) in storage.iter().enumerate() {
        bindings.push(format!(
            "{{\"group\":0,\"binding\":{i},\"name\":{},\"role\":\"storage\",\"access\":{},\"elementType\":{},\"elementBytes\":4,\"usage\":140,\"initialized\":true{}}}",
            json_string(&p.name),
            json_string(if *access == Access::Read { "read" } else { "read_write" }),
            json_string(ty.name()),
            if atomic.contains(parameter) { ",\"atomic\":true" } else { "" }
        ));
    }
    let parameter_bytes = kernel.parameter_bytes();
    bindings.push(format!("{{\"group\":0,\"binding\":{uniform},\"name\":\"params\",\"role\":\"uniform\",\"access\":\"read\",\"elementType\":\"Params\",\"elementBytes\":{parameter_bytes},\"usage\":72,\"initialized\":true}}"));
    bindings.push(format!("{{\"group\":0,\"binding\":{fault},\"name\":\"fault\",\"role\":\"fault\",\"access\":\"read_write\",\"elementType\":\"atomic<u32>\",\"elementBytes\":4,\"usage\":140,\"initialized\":true}}"));
    let fields = scalars
        .iter()
        .enumerate()
        .map(|(i, (_, p, t))| {
            format!(
                "{{\"name\":{},\"type\":{},\"wireType\":{},\"offset\":{}}}",
                json_string(&p.name),
                json_string(t.name()),
                json_string(wire(*t)),
                4 + i * 4
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let atomic_slots = atomic
        .iter()
        .filter_map(|parameter| slot(*parameter))
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let requires_float_domain = types.contains(&Some(GpuType::F32))
        || ir.parameters.iter().any(|p| {
            matches!(
                p.kind,
                ParameterKind::Scalar(GpuType::F32)
                    | ParameterKind::Storage {
                        element: GpuType::F32,
                        ..
                    }
            )
        });
    let base = format!(
        "\"schemaVersion\":1,\"kind\":\"khan-wgsl-kernel\",\"abiVersion\":\"{ATOMIC_KERNEL_ABI}\",\"packingSchema\":\"gpu-scalars-le-0\",\"entryPoint\":{},\"workgroupSize\":[{workgroup},1,1],\"dispatchContract\":{{\"dimensions\":1,\"workgroupsY\":1,\"workgroupsZ\":1,\"workgroupsX\":\"ceil(logicalLength/workgroupSizeX)\",\"mandatory\":true}},\"parameterBytes\":{parameter_bytes},\"parameters\":[{fields}],\"bindings\":[{}],\"requiredFeatures\":[],\"requiredLimits\":{{\"maxComputeWorkgroupSizeX\":{workgroup},\"maxComputeInvocationsPerWorkgroup\":{workgroup},\"maxStorageBuffersPerShaderStage\":{},\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":{parameter_bytes},\"maxBindingsPerBindGroup\":{}}},\"aliasPolicy\":\"disjoint-storage-bindings\",\"numericContract\":{{\"floatMode\":\"portable-finite-f32\",\"requiresFloatDomain\":{requires_float_domain},\"finiteDomain\":[\"inputs\",\"intermediates\",\"outputs\"],\"domainProof\":\"not-proved\",\"shaderFaultCoverage\":\"bounds-only\",\"comparison\":\"algorithm-declared-tolerance\",\"signedZero\":\"numeric-equivalence\",\"integerMode\":\"explicit-wrapping\"}},\"faultProtocol\":{{\"kind\":\"bounds-min-lane-v0\",\"binding\":{fault},\"initialValue\":4294967295,\"faultCode\":\"R005\",\"completion\":\"queue-and-fault-readback\",\"failedOutputs\":\"invalid\"}},\"zeroLength\":\"host-no-dispatch-no-allocation\",\"atomics\":{{\"bindings\":[{atomic_slots}],\"extent\":\"binding-independent-of-logical-length\",\"index\":\"checked-u32-per-operation\",\"faultKey\":\"invocation-index\",\"order\":\"relaxed\",\"resultValue\":\"none\"}}",
        json_string(&entry),
        bindings.join(","),
        storage.len() + 1,
        storage.len() + 2
    );
    let digest = crate::digest::sha256_hex(format!("{wgsl}\0{base}").as_bytes());
    let build_id = format!("private-sha256-{}", &digest[..16]);
    let reflection = format!("{{\"buildId\":{},{} }}\n", json_string(&build_id), base);
    // The semantic record sits inside the final WGSL bytes and therefore inside the externally pinned SHA-256.
    wgsl.push_str(&format!(
        "// khan.abi {{\"schemaVersion\":1,\"kind\":\"khan-wgsl-abi\",\"reflection\":{}}}\n",
        reflection.trim()
    ));
    let private_source_map = format!(
        "{{\"schemaVersion\":1,\"kind\":\"khan-private-wgsl-source-map\",\"visibility\":\"private\",\"buildId\":{},\"sourceName\":{},\"mappings\":[{}]}}\n",
        json_string(&build_id),
        json_string(source_name),
        map.join(",")
    );
    if [wgsl.len(), reflection.len(), private_source_map.len()]
        .iter()
        .any(|size| *size > kernel.artifact_limit())
    {
        return Err(Diagnostic::new(
            "E0502",
            "GPU artifact byte budget exhausted",
            Span::default(),
        ));
    }
    Ok(GpuArtifact {
        wgsl,
        reflection,
        private_source_map,
        build_id,
    })
}
