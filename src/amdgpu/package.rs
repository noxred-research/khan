//! Multi-target ahead-of-time AMDGPU packaging, device-descriptor selection and a
//! content-addressed code-object cache.
//!
//! * A [`ProgramPackage`] holds one sealed [`CompiledAmdProgram`] per reviewed target for the
//!   same checked source, plan and contract. Selection is by the exact `gcnArchName` a device
//!   reports; there is no fallback to another target, to a different gfx family member, or to
//!   run-time compilation. Optional run-time compilation is a separate deployment artifact that
//!   this crate does not implement; the manifest records that explicitly.
//! * [`ImageCache`] memoizes real `llc`/`ld.lld` results under a key that covers the exact IR,
//!   reflection, contract, target, compiler arguments and the digests of both tools, so a change
//!   of any of them is a miss.
//!
//! Nothing here queries or loads onto a device. A simulated [`DeviceDescriptor`] is only a
//! parsed name; selection success is never support or execution evidence.
use super::{
    AmdArchitecture, AmdArtifact, CompiledAmdArtifact, MAX_BYTES, corpus::CompiledAmdProgram,
    identity, shared_error, tool_error,
};
use crate::{Diagnostic, Span, digest::sha256_hex, gpu};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write, path::Path};

const MAX_PACKAGE_BYTES: usize = AmdArchitecture::ALL.len() * MAX_BYTES * 8;

fn selection_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("A010", message, Span::default())
}

/// A device feature the runtime reports as `name+` or `name-`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureMode {
    /// The name carried no setting for this feature.
    Unreported,
    Off,
    On,
}

/// The parsed `gcnArchName` of a (possibly simulated) device, for example
/// `gfx90a:sramecc+:xnack-`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub name: String,
    /// Base target without features, for example `gfx90a`.
    pub architecture: String,
    pub xnack: FeatureMode,
    pub sramecc: FeatureMode,
}
impl DeviceDescriptor {
    pub fn parse(name: &str) -> Result<Self, Diagnostic> {
        let mut parts = name.split(':');
        let base = parts.next().unwrap_or("");
        let valid_base = base.len() > 3
            && base.len() <= 12
            && base.starts_with("gfx")
            && base[3..]
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
        if !valid_base {
            return Err(selection_error(format!(
                "malformed AMD device target name {name:?}"
            )));
        }
        let (mut xnack, mut sramecc) = (FeatureMode::Unreported, FeatureMode::Unreported);
        for feature in parts {
            let (slot, mode) = match feature {
                "xnack+" => (&mut xnack, FeatureMode::On),
                "xnack-" => (&mut xnack, FeatureMode::Off),
                "sramecc+" => (&mut sramecc, FeatureMode::On),
                "sramecc-" => (&mut sramecc, FeatureMode::Off),
                _ => {
                    return Err(selection_error(format!(
                        "unsupported feature {feature:?} in AMD device target name {name:?}"
                    )));
                }
            };
            if *slot != FeatureMode::Unreported {
                return Err(selection_error(format!(
                    "repeated feature in AMD device target name {name:?}"
                )));
            }
            *slot = mode;
        }
        Ok(Self {
            name: name.to_owned(),
            architecture: base.to_owned(),
            xnack,
            sramecc,
        })
    }
}

impl AmdArchitecture {
    /// Whether an image sealed for this target loads on `device`. The base name must match
    /// exactly (a `gfx1100` image is not a `gfx1101` or `gfx1102` image). `Gfx900` images are
    /// built with XNACK pinned off and load only where the device reports `xnack-`;
    /// `Gfx90a`/`Gfx942` images carry the `any` setting for XNACK and SRAMECC and load whatever
    /// the device reports; targets without those features reject a device that reports one on.
    pub fn accepts_device(self, device: &DeviceDescriptor) -> Result<(), String> {
        if device.architecture != self.name() {
            return Err(format!(
                "image target {} differs from device target {}",
                self.name(),
                device.architecture
            ));
        }
        match self {
            Self::Gfx900 if device.xnack != FeatureMode::Off => {
                Err("gfx900 images are built with xnack- and need a device reporting xnack-".into())
            }
            Self::Gfx900 | Self::Gfx90a | Self::Gfx942 => Ok(()),
            Self::Gfx1030 | Self::Gfx1100 | Self::Gfx1201
                if device.xnack == FeatureMode::On || device.sramecc == FeatureMode::On =>
            {
                Err(format!(
                    "{} has no xnack or sramecc feature to enable",
                    self.name()
                ))
            }
            Self::Gfx1030 | Self::Gfx1100 | Self::Gfx1201 => Ok(()),
        }
    }
}

/// Sealed per-target images of one program. Construct with [`ProgramPackage::new`].
#[derive(Debug)]
pub struct ProgramPackage {
    variants: Vec<CompiledAmdProgram>,
}
impl ProgramPackage {
    pub fn new(mut variants: Vec<CompiledAmdProgram>) -> Result<Self, Diagnostic> {
        if variants.is_empty() || variants.len() > AmdArchitecture::ALL.len() {
            return Err(tool_error("AMDGPU package variant count budget"));
        }
        let mut bytes = 0usize;
        for (index, variant) in variants.iter().enumerate() {
            let program = variant.program();
            for image in variant.images() {
                bytes = bytes
                    .checked_add(image.code_object().len())
                    .ok_or_else(|| tool_error("AMDGPU package byte budget"))?;
            }
            if bytes > MAX_PACKAGE_BYTES {
                return Err(tool_error("AMDGPU package byte budget"));
            }
            if variants[..index]
                .iter()
                .any(|previous| previous.program().architecture() == program.architecture())
            {
                return Err(tool_error("duplicate AMDGPU package target"));
            }
            let first = variants[0].program();
            if first.family() != program.family()
                || first.source_sha256() != program.source_sha256()
                || first.passes() != program.passes()
                || first.resources() != program.resources()
                || first.fault() != program.fault()
                || first.kernels().len() != program.kernels().len()
                || first
                    .kernels()
                    .iter()
                    .zip(program.kernels())
                    .any(|(a, b)| !a.artifact.same_contract(&b.artifact))
            {
                return Err(tool_error(
                    "AMDGPU package variants differ in checked source, plan or contract",
                ));
            }
        }
        variants.sort_unstable_by_key(|v| v.program().architecture());
        Ok(Self { variants })
    }
    pub fn variants(&self) -> &[CompiledAmdProgram] {
        &self.variants
    }
    pub fn targets(&self) -> Vec<&'static str> {
        self.variants
            .iter()
            .map(|v| v.program().architecture().name())
            .collect()
    }
    /// Select the one variant whose target the device accepts. Every failure names the
    /// requested device and the packaged targets; there is no fallback of any kind.
    pub fn select(&self, device: &DeviceDescriptor) -> Result<&CompiledAmdProgram, Diagnostic> {
        let mut reasons = Vec::new();
        for variant in &self.variants {
            match variant.program().architecture().accepts_device(device) {
                Ok(()) => return Ok(variant),
                Err(reason) => reasons.push(reason),
            }
        }
        let available = self.targets().join(", ");
        let mut message = format!(
            "no compatible AMDGPU image; run-time compilation and cross-target fallback are forbidden; requested device {}; available images {available}",
            device.name
        );
        if let Some(reason) = reasons
            .iter()
            .find(|r| !r.contains("differs from device target"))
        {
            write!(message, "; {reason}").expect("string write");
        }
        Err(selection_error(message))
    }
    pub fn manifest(&self) -> Value {
        let first = self.variants[0].program();
        let images: Vec<Value> = self
            .variants
            .iter()
            .map(|variant| {
                json!({
                    "architecture": variant.program().architecture().name(),
                    "targetId": variant.program().architecture().target_id(),
                    "programSha256": variant.sha256(),
                    "kernels": variant.images().iter().map(|i| i.certificate()).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "schemaVersion": 1,
            "kind": "khan-native-amdgpu-program-package",
            "abiVersion": "collective-amdgpu-0",
            "family": first.family().as_str(),
            "sourceSha256": first.source_sha256(),
            "selection": "exact-device-name-no-fallback",
            "runtimeCompilation": {
                "enabled": false,
                "deployment": "separate-artifact-not-implemented",
                "fallbackFromAot": "forbidden",
            },
            "qualification": "not-qualified",
            "images": images,
        })
    }
}

/// Content-addressed cache key. Any change to the IR, reflection, contract, target,
/// compiler arguments, code-object version or either tool binary yields a different key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheKey(String);
impl CacheKey {
    pub fn new(artifact: &AmdArtifact, llc_sha256: &str, linker_sha256: &str) -> Self {
        let mut text = String::new();
        for part in [
            sha256_hex(artifact.llvm_ir().as_bytes()),
            sha256_hex(artifact.reflection().as_bytes()),
            sha256_hex(artifact.contract_identity.as_bytes()),
            artifact.architecture().target_id().to_owned(),
            artifact.llc_args().join(" "),
            llc_sha256.to_owned(),
            linker_sha256.to_owned(),
        ] {
            text.push_str(&part);
            text.push('\n');
        }
        Self(sha256_hex(text.as_bytes()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheOutcome {
    Hit,
    Miss,
}

/// A bounded in-memory cache of sealed code objects. It never evicts silently: a full cache
/// is an error.
#[derive(Debug)]
pub struct ImageCache {
    entries: BTreeMap<CacheKey, CompiledAmdArtifact>,
    capacity: usize,
    compilations: usize,
}
impl ImageCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            capacity,
            compilations: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Number of real `llc`/`ld.lld` compilations this cache performed.
    pub fn compilations(&self) -> usize {
        self.compilations
    }
    pub fn get_or_compile(
        &mut self,
        artifact: &AmdArtifact,
        llc: &Path,
        linker: &Path,
    ) -> Result<(&CompiledAmdArtifact, CacheOutcome), Diagnostic> {
        let work = gpu::NvptxWork::create().map_err(shared_error)?;
        let llc = gpu::nvptx_executable(llc).map_err(shared_error)?;
        let linker = gpu::nvptx_executable(linker).map_err(shared_error)?;
        let llc_identity = identity(&work, &llc, false);
        let linker_identity = identity(&work, &linker, true);
        let _ = std::fs::remove_dir_all(&work.0);
        let key = CacheKey::new(artifact, &llc_identity?.sha256, &linker_identity?.sha256);
        if self.entries.contains_key(&key) {
            let entry = &self.entries[&key];
            if sha256_hex(entry.code_object()) != entry.code_object_sha256() {
                return Err(tool_error("cached AMDGPU code object changed in memory"));
            }
            return Ok((entry, CacheOutcome::Hit));
        }
        if self.entries.len() >= self.capacity {
            return Err(Diagnostic::new(
                "A011",
                "AMDGPU image cache is full; entries are never evicted silently",
                Span::default(),
            ));
        }
        let compiled = artifact.compile_code_object(&llc, &linker)?;
        self.compilations += 1;
        let entry = self.entries.entry(key).or_insert(compiled);
        Ok((entry, CacheOutcome::Miss))
    }
}
