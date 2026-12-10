//! Sealed checked-host tensor target, not source-profile or device qualification.
//!
//! Private buffers are allocated together and retained for the entire job. Resource
//! lifetimes describe actual accesses, not permission to recycle those buffers.
use crate::gpu::{self, Access, BindingDescriptor, GpuType, LaunchLimits};
use crate::gpu_collectives::{CheckedProgram, Operation, Reduction, Scan};
use crate::source::{Diagnostic, Span};
use std::fmt::Write;

pub const PROFILE: &str = "tensor-modulo-add-u32-w64-dag-0";
pub const MAX_LOGICAL_LENGTH: u32 = 65_535 * 64;
const SHADER_MODULE: &str = include_str!("../web/shaders/collective-dag-u32-w64.mjs");
const REQUIRED_LIMITS: &str = "{\"maxComputeWorkgroupSizeX\":64,\"maxComputeInvocationsPerWorkgroup\":64,\"maxComputeWorkgroupStorageSize\":256,\"maxStorageBuffersPerShaderStage\":3,\"maxUniformBuffersPerShaderStage\":1,\"maxUniformBufferBindingSize\":16,\"maxBindingsPerBindGroup\":4}";
const FAULT_PROTOCOL: &str = "{\"kind\":\"collective-fault-min-site-0\",\"initialValue\":4294967295,\"sites\":[],\"keyCount\":0,\"completion\":\"queue-then-fault-readback\",\"failedOutputs\":\"all-invalid\"}";

/// Caller caps only narrow this fixed target; they never change package identity.
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_logical_length: u32,
    pub max_workgroup_storage_bytes: u64,
    pub max_storage_binding_bytes: u64,
    pub max_workgroups_per_dimension: u32,
    pub max_passes: usize,
    pub max_resources: usize,
    pub max_work: u64,
    pub max_scratch_bytes: u64,
    pub max_private_bytes: u64,
    pub max_total_bytes: u64,
    pub max_artifact_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_logical_length: MAX_LOGICAL_LENGTH,
            max_workgroup_storage_bytes: 256,
            max_storage_binding_bytes: 67_108_864,
            max_workgroups_per_dimension: 65_535,
            max_passes: 32,
            max_resources: 32,
            max_work: 67_108_864,
            max_scratch_bytes: 67_108_864,
            max_private_bytes: 134_217_728,
            max_total_bytes: 134_217_728,
            max_artifact_bytes: 65_536,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectiveOperation {
    Reduce,
    Scan,
}
impl CollectiveOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reduce => "reduce",
            Self::Scan => "scan",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceRole {
    Input,
    Output,
    Scratch,
}
impl ResourceRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Scratch => "scratch",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub id: u32,
    pub role: ResourceRole,
    pub elements: u32,
    pub first_pass: Option<u32>,
    pub last_pass: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassKind {
    Reduce,
    Scan,
    ScanTop,
    Offset,
    Fill,
}
impl PassKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reduce => "reduce",
            Self::Scan => "scan",
            Self::ScanTop => "scanTop",
            Self::Offset => "offset",
            Self::Fill => "fill",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceRange {
    pub resource: u32,
    pub start: u32,
    pub count: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    pub id: u32,
    pub kind: PassKind,
    pub input: Option<u32>,
    pub output: u32,
    pub totals: Option<u32>,
    pub length: u32,
    pub groups: u32,
    pub dependencies: Vec<u32>,
    pub reads: Vec<ResourceRange>,
    pub writes: Vec<ResourceRange>,
}
/// Immutable plan minted only from a checked host program and checked descriptors.
#[derive(Clone, Debug)]
pub struct CollectivePlan {
    operation: CollectiveOperation,
    logical_length: u32,
    output_length: u32,
    resources: Vec<Resource>,
    passes: Vec<Pass>,
    scratch_bytes: u64,
    private_bytes: u64,
    private_resources: u32,
    total_bytes: u64,
    work: u64,
}
impl CollectivePlan {
    pub fn operation(&self) -> CollectiveOperation {
        self.operation
    }
    pub fn logical_length(&self) -> u32 {
        self.logical_length
    }
    pub fn output_length(&self) -> u32 {
        self.output_length
    }
    pub fn resources(&self) -> &[Resource] {
        &self.resources
    }
    pub fn passes(&self) -> &[Pass] {
        &self.passes
    }
    pub fn scratch_bytes(&self) -> u64 {
        self.scratch_bytes
    }
    pub fn private_bytes(&self) -> u64 {
        self.private_bytes
    }
    pub fn private_resources(&self) -> u32 {
        self.private_resources
    }
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }
    /// Physical invocations, including neutral ragged lanes and empty-reduce fill.
    pub fn charged_work(&self) -> u64 {
        self.work
    }
    pub fn fault_key_count(&self) -> u32 {
        0
    }
    /// This integer profile has no data faults. Non-sentinel readback is invalid,
    /// never a fabricated logical-index, mask, or numeric fault.
    pub fn decode_fault(&self, key: u32) -> Result<(), Diagnostic> {
        if key == u32::MAX {
            Ok(())
        } else {
            Err(error(
                "unexpected fault key for sentinel-only collective protocol",
            ))
        }
    }
}
#[derive(Clone, Debug)]
pub struct CollectiveDagArtifact {
    plan: CollectivePlan,
    shaders: [&'static str; 5],
    reflection: String,
    package: Vec<u8>,
    sha256: String,
}
impl CollectiveDagArtifact {
    pub fn plan(&self) -> &CollectivePlan {
        &self.plan
    }
    /// Fixed shader order: reduce, scan, scanTop, offset, fill.
    pub fn shaders(&self) -> &[&'static str; 5] {
        &self.shaders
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
fn error(message: &str) -> Diagnostic {
    Diagnostic::new("E0512", message, Span::default())
}
fn add(a: u64, b: u64) -> Result<u64, Diagnostic> {
    a.checked_add(b)
        .ok_or_else(|| error("collective byte/work arithmetic overflow"))
}

fn admit(
    program: &CheckedProgram,
    limits: &Limits,
) -> Result<(CollectiveOperation, u32, u32), Diagnostic> {
    if program.tensors().len() != 2 || program.steps().len() != 1 {
        return Err(error(
            "collective DAG requires exactly two tensors and one step",
        ));
    }
    let operation = match program.steps()[0].operation {
        Operation::Reduce {
            input: 0,
            output: 1,
            axis: 0,
            kind: Reduction::ModuloAdd,
        } => CollectiveOperation::Reduce,
        Operation::ExclusiveScan {
            input: 0,
            output: 1,
            axis: 0,
            kind: Scan::ModuloAdd,
        } => CollectiveOperation::Scan,
        _ => {
            return Err(error(
                "unsupported collective DAG operation, axis, kind or roles",
            ));
        }
    };
    let length = program.tensors()[0].shape.elements();
    if length > u64::from(limits.max_logical_length.min(MAX_LOGICAL_LENGTH))
        || limits.max_workgroup_storage_bytes < 256
    {
        return Err(error(
            "collective DAG logical length/workgroup storage limit exceeded",
        ));
    }
    let length = length as u32;
    let output = if operation == CollectiveOperation::Reduce {
        1
    } else {
        length
    };
    for (index, tensor) in program.tensors().iter().enumerate() {
        let expected = if index == 0 { length } else { output };
        if tensor.element != GpuType::U32
            || tensor.shape.rank() != 1
            || tensor.shape.elements() != u64::from(expected)
            || tensor.strides != [1]
            || tensor.offset != 0
            || tensor.storage_elements != u64::from(expected)
            || !tensor.initialized
            || tensor.access
                != if index == 0 {
                    Access::Read
                } else {
                    Access::InOut
                }
            || (index == 1 && tensor.identity == program.tensors()[0].identity)
        {
            return Err(error(
                "collective DAG requires initialized disjoint contiguous rank-one u32 input/output",
            ));
        }
    }
    Ok((operation, length, output))
}

struct Builder<'a> {
    plan: CollectivePlan,
    latest: [Option<u32>; 32],
    limits: &'a Limits,
    launch: &'a LaunchLimits,
}
impl Builder<'_> {
    fn resource(&mut self, role: ResourceRole, elements: u32) -> Result<u32, Diagnostic> {
        if self.plan.resources.len() >= self.limits.max_resources.min(32) {
            return Err(error("collective DAG resource budget exceeded"));
        }
        let bytes = u64::from(elements) * 4;
        if bytes > self.limits.max_storage_binding_bytes.min(67_108_864)
            || bytes > self.launch.max_storage_binding_bytes
            || bytes > self.launch.max_buffer_bytes
        {
            return Err(error("collective DAG resource storage limit exceeded"));
        }
        if role == ResourceRole::Scratch {
            let scratch = add(self.plan.scratch_bytes, bytes)?;
            if scratch > self.limits.max_scratch_bytes.min(67_108_864) {
                return Err(error("collective DAG retained scratch budget exceeded"));
            }
            self.plan.scratch_bytes = scratch;
        }
        let id = self.plan.resources.len() as u32;
        self.plan.resources.push(Resource {
            id,
            role,
            elements,
            first_pass: None,
            last_pass: None,
        });
        Ok(id)
    }
    fn groups(&self, length: u32) -> Result<u32, Diagnostic> {
        gpu::checked_dispatch_groups(
            length,
            64,
            self.launch
                .max_workgroups_per_dimension
                .min(self.limits.max_workgroups_per_dimension)
                .min(65_535),
        )
    }
    fn range(&self, resource: u32) -> ResourceRange {
        ResourceRange {
            resource,
            start: 0,
            count: self.plan.resources[resource as usize].elements,
        }
    }
    fn pass(
        &mut self,
        kind: PassKind,
        input: Option<u32>,
        output: u32,
        totals: Option<u32>,
        length: u32,
    ) -> Result<(), Diagnostic> {
        if self.plan.passes.len() >= self.limits.max_passes.min(32) {
            return Err(error("collective DAG pass budget exceeded"));
        }
        let groups = self.groups(if kind == PassKind::Fill { 1 } else { length })?;
        let work = add(self.plan.work, u64::from(groups) * 64)?;
        if work > self.limits.max_work.min(67_108_864) {
            return Err(error("collective DAG physical work budget exceeded"));
        }
        let id = self.plan.passes.len() as u32;
        let mut reads = Vec::with_capacity(2);
        if let Some(input) = input {
            reads.push(self.range(input));
        }
        if kind == PassKind::Offset {
            reads.push(self.range(output));
        }
        let mut writes = Vec::with_capacity(2);
        writes.push(self.range(output));
        if let Some(totals) = totals {
            writes.push(self.range(totals));
        }
        let mut dependencies = Vec::with_capacity(3);
        for access in reads.iter().chain(&writes) {
            if let Some(writer) = self.latest[access.resource as usize] {
                dependencies.push(writer);
            }
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        // Every private read must have a producer. Public roles are initialized.
        for read in &reads {
            if self.plan.resources[read.resource as usize].role == ResourceRole::Scratch
                && self.latest[read.resource as usize].is_none()
            {
                return Err(error("collective DAG private read lacks initialization"));
            }
        }
        for access in reads.iter().chain(&writes) {
            let resource = &mut self.plan.resources[access.resource as usize];
            resource.first_pass.get_or_insert(id);
            resource.last_pass = Some(id);
        }
        for write in &writes {
            self.latest[write.resource as usize] = Some(id);
        }
        self.plan.work = work;
        self.plan.passes.push(Pass {
            id,
            kind,
            input,
            output,
            totals,
            length,
            groups,
            dependencies,
            reads,
            writes,
        });
        Ok(())
    }
    fn reduce(&mut self) -> Result<(), Diagnostic> {
        let mut length = self.plan.logical_length;
        if length == 0 {
            return self.pass(PassKind::Fill, None, 1, None, 0);
        }
        let mut input = 0;
        loop {
            let groups = self.groups(length)?;
            let output = if groups == 1 {
                1
            } else {
                self.resource(ResourceRole::Scratch, groups)?
            };
            self.pass(PassKind::Reduce, Some(input), output, None, length)?;
            if groups == 1 {
                return Ok(());
            }
            input = output;
            length = groups;
        }
    }
    fn scan(&mut self) -> Result<(), Diagnostic> {
        if self.plan.logical_length == 0 {
            return Ok(());
        }
        let mut length = self.plan.logical_length;
        let mut input = 0;
        let mut output = 1;
        // The admitted u32 length bounds recursion to at most four levels.
        let mut levels = [(0u32, 0u32, 0u32); 4];
        let mut level_count = 0;
        loop {
            let groups = self.groups(length)?;
            if groups == 1 {
                self.pass(PassKind::ScanTop, Some(input), output, None, length)?;
                break;
            }
            let totals = self.resource(ResourceRole::Scratch, groups)?;
            self.pass(PassKind::Scan, Some(input), output, Some(totals), length)?;
            let next_output = self.resource(ResourceRole::Scratch, groups)?;
            levels[level_count] = (output, next_output, length);
            level_count += 1;
            input = totals;
            output = next_output;
            length = groups;
        }
        for &(output, offsets, length) in levels[..level_count].iter().rev() {
            self.pass(PassKind::Offset, Some(offsets), output, None, length)?;
        }
        Ok(())
    }
}

pub(crate) fn plan(
    program: &CheckedProgram,
    bindings: &[BindingDescriptor],
    launch: &LaunchLimits,
    limits: &Limits,
) -> Result<CollectivePlan, Diagnostic> {
    let (operation, logical_length, output_length) = admit(program, limits)?;
    if bindings.len() != 2
        || launch.min_storage_offset_alignment == 0
        || !launch.min_storage_offset_alignment.is_power_of_two()
    {
        return Err(error(
            "collective DAG binding count/storage alignment mismatch",
        ));
    }
    let mut public_bytes = 0;
    for (index, binding) in bindings.iter().enumerate() {
        let expected = if index == 0 {
            logical_length
        } else {
            output_length
        };
        let (bytes, end) = gpu::checked_binding_extent(binding)?;
        if !binding.initialized
            || binding.element_count != u64::from(expected)
            || binding.byte_offset != 0
            || binding.byte_length != bytes
            || binding.byte_length % 4 != 0
            || end > binding.byte_length
            || bytes > launch.max_storage_binding_bytes
            || bytes > limits.max_storage_binding_bytes.min(67_108_864)
            || binding.byte_length > launch.max_buffer_bytes
            || (index == 1 && binding.identity == bindings[0].identity)
        {
            return Err(error(
                "collective DAG binding alias/initialization/extent/alignment/limit mismatch",
            ));
        }
        public_bytes = add(public_bytes, binding.byte_length)?;
    }
    let mut remaining = logical_length;
    let mut levels = 0;
    while remaining > 64 {
        remaining = remaining.div_ceil(64);
        levels += 1;
    }
    let (pass_count, resource_count) = match operation {
        CollectiveOperation::Reduce => (1 + levels, 2 + levels),
        CollectiveOperation::Scan if logical_length == 0 => (0, 2),
        CollectiveOperation::Scan => (1 + 2 * levels, 2 + 2 * levels),
    };
    if pass_count > limits.max_passes.min(32) || resource_count > limits.max_resources.min(32) {
        return Err(error(
            "collective DAG pass/resource metadata budget exceeded",
        ));
    }
    let mut builder = Builder {
        plan: CollectivePlan {
            operation,
            logical_length,
            output_length,
            resources: Vec::with_capacity(resource_count),
            passes: Vec::with_capacity(pass_count),
            scratch_bytes: 0,
            private_bytes: 0,
            private_resources: 0,
            total_bytes: 0,
            work: 0,
        },
        latest: [None; 32],
        limits,
        launch,
    };
    builder.resource(ResourceRole::Input, logical_length)?;
    builder.resource(ResourceRole::Output, output_length)?;
    match operation {
        CollectiveOperation::Reduce => builder.reduce()?,
        CollectiveOperation::Scan => builder.scan()?,
    }
    let plan = &mut builder.plan;
    if !plan.passes.is_empty() {
        let fill_only = plan.passes[0].kind == PassKind::Fill;
        let overhead = if fill_only { 8 } else { 24 };
        plan.private_bytes = add(
            add(plan.scratch_bytes, overhead)?,
            u64::from(output_length) * 4,
        )?;
        plan.private_resources = plan.resources.len() as u32 - 2 + if fill_only { 3 } else { 4 };
        // Fill has no uniform; other plans retain one shared 16-byte uniform.
        if launch.max_buffer_bytes < (if fill_only { 4 } else { 16 })
            || launch.max_buffer_bytes < u64::from(output_length) * 4
        {
            return Err(error("collective DAG private buffer limit exceeded"));
        }
    }
    plan.total_bytes = add(public_bytes, plan.private_bytes)?;
    if plan.private_bytes > limits.max_private_bytes.min(134_217_728)
        || plan.total_bytes > limits.max_total_bytes.min(134_217_728)
        || plan.total_bytes > launch.max_total_bytes
    {
        return Err(error(
            "collective DAG private/total live allocation budget exceeded",
        ));
    }
    Ok(builder.plan)
}

struct OptionalNumber(Option<u32>);
impl std::fmt::Display for OptionalNumber {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(value) => write!(formatter, "{value}"),
            None => formatter.write_str("null"),
        }
    }
}
fn optional(value: Option<u32>) -> OptionalNumber {
    OptionalNumber(value)
}
fn ranges(out: &mut String, values: &[ResourceRange]) {
    out.push('[');
    for (index, range) in values.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(
            out,
            "{{\"resource\":{},\"start\":{},\"count\":{}}}",
            range.resource, range.start, range.count
        )
        .unwrap();
    }
    out.push(']');
}
fn reflection(plan: &CollectivePlan) -> String {
    let mut out = format!(
        "{{\"schemaVersion\":2,\"kind\":\"khan-wgsl-collective-dag\",\"profile\":\"{PROFILE}\",\"operation\":\"{}\",\"logicalLength\":{},\"outputLength\":{},\"workgroupSize\":[64,1,1],\"resources\":[",
        plan.operation.as_str(),
        plan.logical_length,
        plan.output_length
    );
    for (index, resource) in plan.resources.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(
            out,
            "{{\"id\":{},\"role\":\"{}\",\"elements\":{},\"firstPass\":{},\"lastPass\":{}}}",
            resource.id,
            resource.role.as_str(),
            resource.elements,
            optional(resource.first_pass),
            optional(resource.last_pass)
        )
        .unwrap();
    }
    out.push_str("],\"passes\":[");
    for (index, pass) in plan.passes.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        write!(out, "{{\"id\":{},\"kind\":\"{}\",\"input\":{},\"output\":{},\"totals\":{},\"length\":{},\"groups\":{},\"dependencies\":[", pass.id, pass.kind.as_str(), optional(pass.input), pass.output, optional(pass.totals), pass.length, pass.groups).unwrap();
        for (index, dependency) in pass.dependencies.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            write!(out, "{dependency}").unwrap();
        }
        out.push_str("],\"reads\":");
        ranges(&mut out, &pass.reads);
        out.push_str(",\"writes\":");
        ranges(&mut out, &pass.writes);
        out.push('}');
    }
    write!(out, "],\"scratchBytes\":{},\"privateBytes\":{},\"privateResources\":{},\"requiredLimits\":{REQUIRED_LIMITS},\"faultProtocol\":{FAULT_PROTOCOL},\"numericContract\":\"u32-modulo-2^32-fixed-adjacent-tree\",\"aliasPolicy\":\"all-bindings-disjoint\",\"zeroLength\":\"reduce-device-fill;scan-validate-no-dispatch-no-allocation\"}}", plan.scratch_bytes, plan.private_bytes, plan.private_resources).unwrap();
    out
}
fn shaders() -> Result<[&'static str; 5], Diagnostic> {
    let mut rest = SHADER_MODULE;
    let mut result = [""; 5];
    let markers = [
        "const reduce = String.raw`",
        "const scan = String.raw`",
        "const scanTop = String.raw`",
        "const offset = String.raw`",
        "const fill = String.raw`",
    ];
    for (index, marker) in markers.into_iter().enumerate() {
        let (_, body) = rest
            .split_once(marker)
            .ok_or_else(|| error("fixed collective DAG shader wrapper mismatch"))?;
        let (shader, remaining) = body
            .split_once("`;\n")
            .ok_or_else(|| error("fixed collective DAG shader terminator mismatch"))?;
        result[index] = shader;
        rest = remaining;
    }
    Ok(result)
}

/// Emit exact canonical JSON (including trailing newline) and fixed actual WGSL.
pub fn emit(
    program: &CheckedProgram,
    limits: &Limits,
) -> Result<CollectiveDagArtifact, Diagnostic> {
    admit(program, limits)?;
    let binding =
        |tensor: &crate::gpu_collectives::TensorDesc| -> Result<BindingDescriptor, Diagnostic> {
            let byte_length = tensor
                .storage_elements
                .checked_mul(4)
                .ok_or_else(|| error("collective descriptor byte size overflow"))?;
            Ok(BindingDescriptor {
                identity: tensor.identity,
                element_count: tensor.storage_elements,
                byte_length,
                byte_offset: 0,
                initialized: tensor.initialized,
            })
        };
    let bindings = [
        binding(&program.tensors()[0])?,
        binding(&program.tensors()[1])?,
    ];
    let launch = LaunchLimits {
        max_total_bytes: 134_217_728,
        ..LaunchLimits::default()
    };
    let plan = gpu::plan_collective_dag(program, &bindings, &launch, limits)?;
    let shaders = shaders()?;
    let reflection = reflection(&plan);
    let mut package = format!(
        "{{\"schemaVersion\":2,\"kind\":\"khan-collective-dag-package\",\"reflection\":{reflection},\"wgsl\":{{"
    );
    for (index, name) in ["reduce", "scan", "scanTop", "offset", "fill"]
        .iter()
        .enumerate()
    {
        if index != 0 {
            package.push(',');
        }
        write!(package, "\"{name}\":{}", gpu::json(shaders[index])).unwrap();
    }
    package.push_str("}}\n");
    if package.len() > limits.max_artifact_bytes.min(65_536) {
        return Err(error("collective DAG artifact byte budget exceeded"));
    }
    let package = package.into_bytes();
    let sha256 = crate::digest::sha256_hex(&package);
    Ok(CollectiveDagArtifact {
        plan,
        shaders,
        reflection,
        package,
        sha256,
    })
}
