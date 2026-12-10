//! Read-only inspection of arbitrary AMDGPU HSA code objects, such as the output of `hipcc`.
//!
//! The sealed pipeline in the parent module checks the one code object that Khan's own `llc`
//! and `ld.lld` produced against the artifact that was lowered. This module answers a different
//! question: what does any real AMDGPU code object declare (ELF ABI and target, feature modes,
//! HSA metadata, kernel descriptors, argument layout, undefined symbols), and where does it
//! differ from a sealed Khan contract? It parses with the same bounds-checked ELF helpers and
//! metadata decoder. It mints nothing: a [`CodeObjectReport`] is never a sealed image, it cannot
//! be loaded by the HIP adapter and an empty [`Mismatch`] list is not an authenticity,
//! correctness or hardware claim.
use super::{
    AmdArchitecture, AmdArtifact, AmdParameterKind, MAX_BYTES, Section, read_metadata,
    read_sections, slice, tool_error, uint,
};
use crate::Diagnostic;
use serde_json::{Value, json};

const MAX_SYMBOLS: usize = 65_536;
const MAX_COMMENT_BYTES: u64 = 4096;
const MAX_KERNELS: usize = 256;
const MAX_ARGUMENTS: usize = 256;

/// One `EF_AMDGPU_FEATURE_*` setting of the ELF header (code object version 4 and later).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFeature {
    /// The target has no such feature (or the producer predates target-ID features).
    Unsupported,
    /// The object runs whether or not the device has the feature enabled.
    Any,
    Off,
    On,
}
impl ObjectFeature {
    pub fn name(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Any => "any",
            Self::Off => "off",
            Self::On => "on",
        }
    }
    /// Whether a device reporting `device` (`None`: its `gcnArchName` carries no setting) can
    /// run an object with this setting. `Any` runs everywhere; `Off` and `On` need the exact
    /// device setting; `Unsupported` runs only where the device reports no setting.
    fn accepts(self, device: super::package::FeatureMode) -> bool {
        use super::package::FeatureMode;
        matches!(
            (self, device),
            (Self::Any, _)
                | (Self::Unsupported, FeatureMode::Unreported)
                | (Self::Off, FeatureMode::Off)
                | (Self::On, FeatureMode::On)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgumentReport {
    pub offset: u64,
    pub size: u64,
    pub value_kind: String,
    pub address_space: Option<String>,
}
/// Fields of the 64-byte kernel descriptor (`<kernel>.kd`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DescriptorReport {
    pub group_segment_fixed_size: u64,
    pub private_segment_fixed_size: u64,
    pub kernarg_size: u64,
    /// Signed byte offset from the descriptor to the kernel entry.
    pub entry_offset: i64,
    pub compute_pgm_rsrc1: u64,
    pub compute_pgm_rsrc2: u64,
    pub compute_pgm_rsrc3: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelReport {
    pub name: String,
    pub symbol: String,
    pub kernarg_segment_size: u64,
    pub kernarg_segment_align: u64,
    pub group_segment_fixed_size: u64,
    pub private_segment_fixed_size: u64,
    pub wavefront_size: u64,
    pub max_flat_workgroup_size: u64,
    pub reqd_workgroup_size: Option<[u64; 3]>,
    pub sgpr_count: Option<u64>,
    pub vgpr_count: Option<u64>,
    pub agpr_count: Option<u64>,
    pub arguments: Vec<ArgumentReport>,
    /// Absent when the descriptor symbol is missing or out of its section.
    pub descriptor: Option<DescriptorReport>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeObjectReport {
    /// `e_ident[EI_ABIVERSION]`: 1 is code object v3, 2 is v4, 3 is v5 and 4 is v6.
    pub elf_abi_version: u8,
    pub code_object_version: u32,
    /// `ET_REL` (1) or `ET_DYN` (3).
    pub file_type: u16,
    pub machine_flags: u32,
    /// The reviewed target of `EF_AMDGPU_MACH`, or `None` for any other machine value.
    pub architecture: Option<AmdArchitecture>,
    pub xnack: ObjectFeature,
    pub sramecc: ObjectFeature,
    pub metadata_version: Vec<u64>,
    pub target_id: String,
    pub kernels: Vec<KernelReport>,
    /// Defined-nowhere names: a loadable, fully linked object has none.
    pub undefined_symbols: Vec<String>,
    /// NUL-separated producer strings of the `.comment` section.
    pub producers: Vec<String>,
}

/// One field where a code object differs from a sealed Khan contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub field: &'static str,
    pub expected: String,
    pub observed: String,
}

struct Symbol {
    name: String,
    info: u8,
    section: usize,
    value: u64,
    size: u64,
}
fn read_symbols(bytes: &[u8], sections: &[Section]) -> Result<Vec<Symbol>, Diagnostic> {
    let mut symbols = Vec::new();
    for section in sections.iter().filter(|s| s.kind == 2 || s.kind == 11) {
        if section.entry_size != 24 || section.size % 24 != 0 {
            return Err(tool_error("invalid ELF symbol table"));
        }
        let strings = sections
            .get(section.link)
            .ok_or_else(|| tool_error("ELF symbol string table missing"))?;
        if strings.kind != 3 {
            return Err(tool_error("ELF symbol names lack string table"));
        }
        let names = slice(bytes, strings.offset, strings.size)?;
        for row in slice(bytes, section.offset, section.size)?
            .as_chunks::<24>()
            .0
        {
            if symbols.len() >= MAX_SYMBOLS {
                return Err(tool_error("ELF symbol budget"));
            }
            let index = uint(row, 0, 4)? as usize;
            let tail = names
                .get(index..)
                .ok_or_else(|| tool_error("ELF symbol name offset"))?;
            let end = tail
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| tool_error("unterminated ELF symbol"))?;
            symbols.push(Symbol {
                name: std::str::from_utf8(&tail[..end])
                    .map_err(|_| tool_error("non-UTF8 ELF symbol"))?
                    .to_owned(),
                info: row[4],
                section: uint(row, 6, 2)? as usize,
                value: uint(row, 8, 8)?,
                size: uint(row, 16, 8)?,
            });
        }
    }
    Ok(symbols)
}
fn producers(bytes: &[u8], sections: &[Section]) -> Result<Vec<String>, Diagnostic> {
    let names_index = uint(bytes, 62, 2)? as usize;
    let Some(names) = sections.get(names_index).filter(|s| s.kind == 3) else {
        return Ok(Vec::new());
    };
    let names = slice(bytes, names.offset, names.size)?;
    for row in slice(bytes, uint(bytes, 40, 8)?, sections.len() as u64 * 64)?
        .as_chunks::<64>()
        .0
    {
        let at = uint(row, 0, 4)? as usize;
        let tail = names
            .get(at..)
            .ok_or_else(|| tool_error("ELF section name offset"))?;
        let end = tail
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| tool_error("unterminated ELF section name"))?;
        if &tail[..end] == b".comment" {
            let (offset, size) = (uint(row, 24, 8)?, uint(row, 32, 8)?);
            if size > MAX_COMMENT_BYTES {
                return Err(tool_error("ELF comment budget"));
            }
            return Ok(slice(bytes, offset, size)?
                .split(|b| *b == 0)
                .filter(|part| !part.is_empty())
                .map(|part| String::from_utf8_lossy(part).into_owned())
                .collect());
        }
    }
    Ok(Vec::new())
}
fn feature(flags: u32, mask: u32, any: u32, off: u32, on: u32) -> ObjectFeature {
    match flags & mask {
        0 => ObjectFeature::Unsupported,
        value if value == any => ObjectFeature::Any,
        value if value == off => ObjectFeature::Off,
        value if value == on => ObjectFeature::On,
        _ => unreachable!("masked feature field has four values"),
    }
}
fn number(map: &Value, key: &str) -> Option<u64> {
    map.get(key).and_then(Value::as_u64)
}
fn kernel_report(
    bytes: &[u8],
    sections: &[Section],
    symbols: &[Symbol],
    kernel: &Value,
) -> Result<KernelReport, Diagnostic> {
    let text = |key: &str| {
        kernel
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| tool_error(format!("HSA kernel metadata lacks {key}")))
    };
    let required = |key: &str| {
        number(kernel, key).ok_or_else(|| tool_error(format!("HSA kernel metadata lacks {key}")))
    };
    let symbol = text(".symbol")?;
    let mut arguments = Vec::new();
    for argument in kernel
        .get(".args")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if arguments.len() >= MAX_ARGUMENTS {
            return Err(tool_error("HSA kernel argument budget"));
        }
        arguments.push(ArgumentReport {
            offset: number(argument, ".offset")
                .ok_or_else(|| tool_error("HSA argument lacks .offset"))?,
            size: number(argument, ".size")
                .ok_or_else(|| tool_error("HSA argument lacks .size"))?,
            value_kind: argument
                .get(".value_kind")
                .and_then(Value::as_str)
                .ok_or_else(|| tool_error("HSA argument lacks .value_kind"))?
                .to_owned(),
            address_space: argument
                .get(".address_space")
                .and_then(Value::as_str)
                .map(str::to_owned),
        });
    }
    let reqd_workgroup_size = match kernel.get(".reqd_workgroup_size") {
        None => None,
        Some(Value::Array(sizes)) if sizes.len() == 3 => {
            let mut out = [0; 3];
            for (slot, size) in out.iter_mut().zip(sizes) {
                *slot = size
                    .as_u64()
                    .ok_or_else(|| tool_error("HSA required workgroup size"))?;
            }
            Some(out)
        }
        Some(_) => return Err(tool_error("HSA required workgroup size")),
    };
    // The descriptor is data in a loaded section: a symbol of object type, 64 bytes long.
    let mut descriptor = None;
    for entry in symbols
        .iter()
        .filter(|s| s.name == symbol && s.info & 15 == 1 && s.size == 64)
    {
        let section: &Section = sections
            .get(entry.section)
            .ok_or_else(|| tool_error("ELF kernel descriptor section"))?;
        let relative = entry
            .value
            .checked_sub(section.address)
            .ok_or_else(|| tool_error("ELF kernel descriptor address"))?;
        let data = slice(slice(bytes, section.offset, section.size)?, relative, 64)?;
        descriptor = Some(DescriptorReport {
            group_segment_fixed_size: uint(data, 0, 4)?,
            private_segment_fixed_size: uint(data, 4, 4)?,
            kernarg_size: uint(data, 8, 4)?,
            entry_offset: uint(data, 16, 8)? as i64,
            compute_pgm_rsrc1: uint(data, 48, 4)?,
            compute_pgm_rsrc2: uint(data, 52, 4)?,
            compute_pgm_rsrc3: uint(data, 44, 4)?,
        });
    }
    Ok(KernelReport {
        name: text(".name")?,
        symbol,
        kernarg_segment_size: required(".kernarg_segment_size")?,
        kernarg_segment_align: required(".kernarg_segment_align")?,
        group_segment_fixed_size: required(".group_segment_fixed_size")?,
        private_segment_fixed_size: required(".private_segment_fixed_size")?,
        wavefront_size: required(".wavefront_size")?,
        max_flat_workgroup_size: required(".max_flat_workgroup_size")?,
        reqd_workgroup_size,
        sgpr_count: number(kernel, ".sgpr_count"),
        vgpr_count: number(kernel, ".vgpr_count"),
        agpr_count: number(kernel, ".agpr_count"),
        arguments,
        descriptor,
    })
}

/// Inspect any AMDGPU HSA ELF code object (`ET_REL` or `ET_DYN`, code object v3 to v6) up to
/// the artifact byte budget. Malformed, truncated, oversized or non-AMDGPU input is an error;
/// an unreviewed `EF_AMDGPU_MACH` value is reported with `architecture: None`.
pub fn inspect(bytes: &[u8]) -> Result<CodeObjectReport, Diagnostic> {
    if bytes.len() > MAX_BYTES {
        return Err(tool_error("code object exceeds the artifact byte budget"));
    }
    let ident = slice(bytes, 0, 16)?;
    let abi = ident[8];
    if ident[..8] != [0x7f, b'E', b'L', b'F', 2, 1, 1, 64] || !(1..=4).contains(&abi) {
        return Err(tool_error(
            "not an AMDGPU HSA ELF64 little-endian code object",
        ));
    }
    let file_type = uint(bytes, 16, 2)? as u16;
    if !matches!(file_type, 1 | 3)
        || uint(bytes, 18, 2)? != 224
        || uint(bytes, 20, 4)? != 1
        || uint(bytes, 52, 2)? != 64
        || uint(bytes, 58, 2)? != 64
    {
        return Err(tool_error(
            "ELF is not an AMDGPU relocatable or shared object",
        ));
    }
    let machine_flags = uint(bytes, 48, 4)? as u32;
    let architecture = AmdArchitecture::ALL
        .into_iter()
        .find(|a| a.elf_machine() == machine_flags & 0xff);
    let sections = read_sections(bytes)?;
    let metadata =
        read_metadata(bytes, &sections)?.ok_or_else(|| tool_error("HSA metadata missing"))?;
    let metadata_version = metadata["amdhsa.version"]
        .as_array()
        .map(|parts| parts.iter().filter_map(Value::as_u64).collect::<Vec<_>>())
        .filter(|parts| parts.len() == 2)
        .ok_or_else(|| tool_error("HSA metadata version missing"))?;
    let target_id = AmdArchitecture::canonical_target_id(
        metadata["amdhsa.target"]
            .as_str()
            .ok_or_else(|| tool_error("HSA metadata target missing"))?,
    );
    let kernel_rows = metadata["amdhsa.kernels"]
        .as_array()
        .ok_or_else(|| tool_error("HSA kernels missing"))?;
    if kernel_rows.len() > MAX_KERNELS {
        return Err(tool_error("HSA kernel budget"));
    }
    let symbols = read_symbols(bytes, &sections)?;
    let mut kernels = Vec::with_capacity(kernel_rows.len());
    for row in kernel_rows {
        kernels.push(kernel_report(bytes, &sections, &symbols, row)?);
    }
    let mut undefined_symbols: Vec<String> = symbols
        .iter()
        .filter(|s| s.section == 0 && !s.name.is_empty())
        .map(|s| s.name.clone())
        .collect();
    undefined_symbols.sort();
    undefined_symbols.dedup();
    Ok(CodeObjectReport {
        elf_abi_version: abi,
        code_object_version: u32::from(abi) + 2,
        file_type,
        machine_flags,
        architecture,
        xnack: feature(machine_flags, 0x300, 0x100, 0x200, 0x300),
        sramecc: feature(machine_flags, 0xc00, 0x400, 0x800, 0xc00),
        metadata_version,
        target_id,
        kernels,
        undefined_symbols,
        producers: producers(bytes, &sections)?,
    })
}

impl CodeObjectReport {
    /// Whether a device reporting `device` can run this object under the AMDGPU target-ID
    /// rules: the base target must be the device's exactly (no family or generic fallback) and
    /// each feature setting must be `any`, or match the device's reported setting. A target
    /// outside the reviewed allowlist is refused.
    pub fn accepts_device(&self, device: &super::package::DeviceDescriptor) -> Result<(), String> {
        let Some(architecture) = self.architecture else {
            return Err(format!(
                "object machine {:#x} is not a reviewed AMDGPU target",
                self.machine_flags & 0xff
            ));
        };
        if device.architecture != architecture.name() {
            return Err(format!(
                "object target {} differs from device target {}",
                architecture.name(),
                device.architecture
            ));
        }
        if !self.xnack.accepts(device.xnack) {
            return Err(format!(
                "object xnack {} does not run on device {}",
                self.xnack.name(),
                device.name
            ));
        }
        if !self.sramecc.accepts(device.sramecc) {
            return Err(format!(
                "object sramecc {} does not run on device {}",
                self.sramecc.name(),
                device.name
            ));
        }
        Ok(())
    }

    /// Every field where this object differs from the sealed contract of `artifact`: the
    /// fields the sealed loader checks (ELF ABI and target, feature modes, metadata version
    /// and target, kernel name, descriptor, arguments, workgroup and wavefront size, group
    /// segment) plus undefined symbols. An empty list means the object declares exactly the
    /// contract; it proves nothing about the code.
    pub fn mismatches(&self, artifact: &AmdArtifact) -> Vec<Mismatch> {
        let mut found = Vec::new();
        let mut check = |field: &'static str, expected: String, observed: String| {
            if expected != observed {
                found.push(Mismatch {
                    field,
                    expected,
                    observed,
                });
            }
        };
        let architecture = artifact.architecture;
        check(
            "elfAbiVersion",
            "2".into(),
            self.elf_abi_version.to_string(),
        );
        check("fileType", "3".into(), self.file_type.to_string());
        check(
            "machine",
            format!("{:#x}", architecture.elf_machine()),
            format!("{:#x}", self.machine_flags & 0xff),
        );
        check(
            "featureFlags",
            format!("{:#x}", architecture.elf_feature_flags()),
            format!("{:#x}", self.machine_flags & 0xf00),
        );
        check(
            "metadataVersion",
            "[1, 1]".into(),
            format!("{:?}", self.metadata_version),
        );
        check(
            "targetId",
            architecture.target_id().into(),
            self.target_id.clone(),
        );
        check(
            "undefinedSymbols",
            "[]".into(),
            format!("{:?}", self.undefined_symbols),
        );
        check("kernelCount", "1".into(), self.kernels.len().to_string());
        let Some(kernel) = self.kernels.iter().find(|k| k.name == artifact.entry_point) else {
            check(
                "kernel.name",
                artifact.entry_point.clone(),
                format!(
                    "{:?}",
                    self.kernels.iter().map(|k| &k.name).collect::<Vec<_>>()
                ),
            );
            return found;
        };
        check(
            "kernel.symbol",
            format!("{}.kd", artifact.entry_point),
            kernel.symbol.clone(),
        );
        check(
            "kernel.kernargSegmentSize",
            artifact.parameter_bytes.to_string(),
            kernel.kernarg_segment_size.to_string(),
        );
        check(
            "kernel.kernargSegmentAlign",
            "8".into(),
            kernel.kernarg_segment_align.to_string(),
        );
        check(
            "kernel.reqdWorkgroupSize",
            format!("Some({:?})", [artifact.workgroup_size as u64, 1, 1]),
            format!("{:?}", kernel.reqd_workgroup_size),
        );
        check(
            "kernel.maxFlatWorkgroupSize",
            artifact.workgroup_size.to_string(),
            kernel.max_flat_workgroup_size.to_string(),
        );
        check(
            "kernel.wavefrontSize",
            architecture.wavefront_size().to_string(),
            kernel.wavefront_size.to_string(),
        );
        check(
            "kernel.groupSegmentFixedSize",
            artifact.lds_bytes.to_string(),
            kernel.group_segment_fixed_size.to_string(),
        );
        let expected_arguments: Vec<ArgumentReport> = artifact
            .parameters
            .iter()
            .map(|p| {
                let pointer = matches!(
                    p.kind,
                    AmdParameterKind::StoragePointer { .. } | AmdParameterKind::FaultPointer
                );
                ArgumentReport {
                    offset: p.offset as u64,
                    size: p.size as u64,
                    value_kind: if pointer { "global_buffer" } else { "by_value" }.into(),
                    address_space: pointer.then(|| "global".to_owned()),
                }
            })
            .collect();
        check(
            "kernel.arguments",
            format!("{expected_arguments:?}"),
            format!("{:?}", kernel.arguments),
        );
        let descriptor = kernel.descriptor.as_ref();
        check(
            "descriptor.groupSegmentFixedSize",
            artifact.lds_bytes.to_string(),
            descriptor.map_or("missing".into(), |d| d.group_segment_fixed_size.to_string()),
        );
        check(
            "descriptor.kernargSize",
            artifact.parameter_bytes.to_string(),
            descriptor.map_or("missing".into(), |d| d.kernarg_size.to_string()),
        );
        found
    }

    /// A stable JSON view for evidence receipts.
    pub fn to_json(&self) -> Value {
        let name = |feature: ObjectFeature| feature.name();
        json!({
            "elfAbiVersion": self.elf_abi_version,
            "codeObjectVersion": self.code_object_version,
            "fileType": self.file_type,
            "machineFlags": format!("{:#x}", self.machine_flags),
            "architecture": self.architecture.map(AmdArchitecture::name),
            "xnack": name(self.xnack),
            "sramecc": name(self.sramecc),
            "metadataVersion": self.metadata_version,
            "targetId": self.target_id,
            "undefinedSymbols": self.undefined_symbols,
            "producers": self.producers,
            "kernels": self.kernels.iter().map(|k| json!({
                "name": k.name,
                "symbol": k.symbol,
                "kernargSegmentSize": k.kernarg_segment_size,
                "kernargSegmentAlign": k.kernarg_segment_align,
                "groupSegmentFixedSize": k.group_segment_fixed_size,
                "privateSegmentFixedSize": k.private_segment_fixed_size,
                "wavefrontSize": k.wavefront_size,
                "maxFlatWorkgroupSize": k.max_flat_workgroup_size,
                "reqdWorkgroupSize": k.reqd_workgroup_size,
                "sgprCount": k.sgpr_count,
                "vgprCount": k.vgpr_count,
                "agprCount": k.agpr_count,
                "arguments": k.arguments.iter().map(|a| json!({
                    "offset": a.offset,
                    "size": a.size,
                    "valueKind": a.value_kind,
                    "addressSpace": a.address_space,
                })).collect::<Vec<_>>(),
                "descriptor": k.descriptor.as_ref().map(|d| json!({
                    "groupSegmentFixedSize": d.group_segment_fixed_size,
                    "privateSegmentFixedSize": d.private_segment_fixed_size,
                    "kernargSize": d.kernarg_size,
                    "entryOffset": d.entry_offset,
                    "computePgmRsrc1": format!("{:#x}", d.compute_pgm_rsrc1),
                    "computePgmRsrc2": format!("{:#x}", d.compute_pgm_rsrc2),
                    "computePgmRsrc3": format!("{:#x}", d.compute_pgm_rsrc3),
                })),
            })).collect::<Vec<_>>(),
        })
    }
}

impl Mismatch {
    pub fn to_json(&self) -> Value {
        json!({"field": self.field, "expected": self.expected, "observed": self.observed})
    }
}

/// Names that LLVM IR text declares or calls and that are not `llvm.*` intrinsics, sorted and
/// deduplicated. Only `declare` lines and lines containing a call are read, so a definition's own
/// name and global references in other instructions are not reported.
pub fn llvm_external_references(llvm_ir: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in llvm_ir.lines() {
        let line = line.trim_start();
        let reads = line.starts_with("declare ") || line.contains(" call ");
        let mut rest = line;
        while reads && let Some(at) = rest.find('@') {
            let tail = &rest[at + 1..];
            let end = tail
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '$')))
                .unwrap_or(tail.len());
            let name = &tail[..end];
            if !name.is_empty() && !name.starts_with("llvm.") {
                names.push(name.to_owned());
            }
            rest = &tail[end..];
        }
    }
    names.sort();
    names.dedup();
    names
}
